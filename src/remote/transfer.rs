//! File operations that touch a server. [`crate::ops`] hands over here when
//! either side of an operation is remote, and [`crate::ops::Journal`] undoes
//! them like any other.
//!
//! Servers have no trash, so deleting is for good, and no atomic copy, so
//! everything between two places is a download, an upload, or both through
//! a temporary file.

use std::fs::File;
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result, bail, ensure};

use super::address::is_remote;
use super::fs::{Kind, RemoteEntry, RemoteError, join, leaf, valid_name};
use super::session::{Lane, Session, exists, session_for};
use crate::listing::display_path;
use crate::ops::{AppliedOp, FileOp, OpCanceled, OpProgress, rename_target};

/// Whether `op` involves a server, and so belongs here.
pub fn handles(op: &FileOp) -> bool {
    is_remote(op.source()) || op.destination().is_some_and(|to| is_remote(&to))
}

/// Execute `op`. A canceled or failed copy removes what it had made, and a
/// move deletes its source only once everything has arrived. Blocking.
pub fn apply(op: &FileOp, progress: &OpProgress) -> Result<AppliedOp> {
    match op {
        FileOp::Move { from, to } => {
            free(to)?;
            move_tree(from, to, progress)?;
            Ok(AppliedOp::Moved {
                from: from.clone(),
                to: to.clone(),
            })
        }
        FileOp::Copy { from, to } => {
            free(to)?;
            copy_tree(from, to, false, progress)?;
            Ok(AppliedOp::Copied {
                from: from.clone(),
                to: to.clone(),
            })
        }
        FileOp::Rename { path, new_name } => {
            let to = rename_target(path, new_name)?;
            free(&to)?;
            move_tree(path, &to, progress)?;
            Ok(AppliedOp::Renamed {
                from: path.clone(),
                to,
            })
        }
        FileOp::Delete { .. } => bail!("Servers have no trash; delete it permanently instead"),
        FileOp::CreateFolder { path } => {
            Place::of(path)?.make_dir()?;
            Ok(AppliedOp::Created { path: path.clone() })
        }
    }
}

/// Reverse an operation [`apply`] did. `None` when no server was involved.
pub fn undo(applied: &AppliedOp) -> Option<Result<()>> {
    let back = |from: &Path, to: &Path| {
        (is_remote(from) || is_remote(to)).then(|| {
            free(from)?;
            move_tree(to, from, &OpProgress::default())
        })
    };
    match applied {
        AppliedOp::Moved { from, to } | AppliedOp::Renamed { from, to } => back(from, to),
        AppliedOp::Copied { to, .. } => is_remote(to).then(|| delete(to)),
        // Locally it would go to the trash with whatever was put in since.
        // Here there is none, so only an empty folder goes.
        AppliedOp::Created { path } => is_remote(path).then(|| {
            Place::of(path)?
                .remove(Kind::Dir)
                .context("Only an empty folder can be removed from a server by undo")
        }),
        AppliedOp::Deleted { .. } => None,
    }
}

/// Delete a server's file or folder for good. Links go themselves; what
/// they lead to stays.
pub fn delete(path: &Path) -> Result<()> {
    let place = Place::of(path)?;
    let kind = place.kind()?.0;
    remove_tree(&place, kind)
}

/// Download one file to `to`, which must not exist yet.
pub fn download(from: &Path, to: &Path, progress: &OpProgress) -> Result<()> {
    let copied = copy_file(
        &Place::of(from)?,
        &Place::Local(to.to_owned()),
        false,
        progress,
    );
    if copied.is_err() {
        let _ = std::fs::remove_file(to);
    }
    copied
}

/// Replace a file on a server with a local one: saving an edited copy back.
/// A connection lost halfway leaves the server's file cut short, so the
/// local copy must survive a failure.
pub fn upload_over(from: &Path, to: &Path, progress: &OpProgress) -> Result<()> {
    let Place::Server(session, path) = Place::of(to)? else {
        bail!("{} isn’t on a server", to.display());
    };
    upload(from, &session, &path, true, progress)
}

fn free(path: &Path) -> Result<()> {
    let taken = if is_remote(path) {
        exists(path)?
    } else {
        std::fs::symlink_metadata(path).is_ok()
    };
    ensure!(!taken, "{} already exists", display_path(path));
    Ok(())
}

fn move_tree(from: &Path, to: &Path, progress: &OpProgress) -> Result<()> {
    if let (Place::Server(a, from), Place::Server(b, to)) = (Place::of(from)?, Place::of(to)?)
        && a.server == b.server
    {
        return a.change(Lane::Transfer, |fs| fs.rename(&from, &to));
    }
    copy_tree(from, to, true, progress)?;
    let place = Place::of(from)?;
    let kind = place.kind()?.0;
    remove_tree(&place, kind)
        .with_context(|| format!("Copied, but couldn’t remove {}", display_path(from)))
}

/// Copy `from` to the free path `to`. With `complete`, for a move, anything
/// that would be left behind is an error before a byte is copied, and every
/// upload's size is checked: the source is about to be deleted.
fn copy_tree(from: &Path, to: &Path, complete: bool, progress: &OpProgress) -> Result<()> {
    ensure!(!to.starts_with(from), "A folder can’t go inside itself");
    let (from, to) = (Place::of(from)?, Place::of(to)?);
    let (kind, size) = from.kind()?;
    let passes = match (&from, &to) {
        // Down, then up.
        (Place::Server(..), Place::Server(..)) => 2,
        _ => 1,
    };
    if !kind.opens_as_dir() {
        progress.set_total(size * passes);
        let copied = copy_file(&from, &to, complete, progress);
        return match copied {
            // Someone else's, created since we looked.
            Err(err) if is_exists(&err) => Err(err),
            Err(err) => {
                let _ = to.remove(Kind::File);
                Err(err)
            }
            done => done,
        };
    }
    let steps = walk(&from, progress)?;
    let is_linked_dir = |step: &&Step| step.kind == (Kind::Link { to_dir: true });
    if complete && let Some(link) = steps.iter().find(is_linked_dir) {
        bail!(
            "“{}” is a link to another folder, which can’t be moved; copy instead",
            link.names.join("/")
        );
    }
    progress.set_total(steps.iter().map(|step| step.size).sum::<u64>() * passes);
    to.make_dir()?;
    let filled = steps.iter().try_for_each(|step| {
        let (from, to) = (from.below(&step.names), to.below(&step.names));
        match step.kind {
            Kind::Dir => to.make_dir(),
            // Following one could copy half the server, or never end.
            Kind::Link { to_dir: true } => Ok(()),
            Kind::File | Kind::Link { .. } => {
                copy_file(&from, &to, complete, progress).with_context(|| step.names.join("/"))
            }
        }
    });
    if filled.is_err()
        && let Err(err) = remove_tree(&to, Kind::Dir)
    {
        tracing::warn!("couldn't clean up a partial copy: {err:#}");
    }
    filled
}

fn is_exists(err: &anyhow::Error) -> bool {
    err.downcast_ref() == Some(&RemoteError::Exists)
}

/// One end of a copy.
#[derive(Clone)]
enum Place {
    Local(PathBuf),
    Server(Arc<Session>, String),
}

/// Something inside a folder being copied or deleted, by the names leading
/// to it.
struct Step {
    names: Vec<String>,
    kind: Kind,
    size: u64,
}

impl Place {
    fn of(path: &Path) -> Result<Self> {
        if !is_remote(path) {
            return Ok(Self::Local(path.to_owned()));
        }
        let (session, place) = session_for(path)?;
        Ok(Self::Server(session, place.path))
    }

    fn below(&self, names: &[String]) -> Self {
        match self {
            Self::Local(path) => Self::Local(
                names
                    .iter()
                    .fold(path.clone(), |path, name| path.join(name)),
            ),
            Self::Server(session, path) => Self::Server(
                session.clone(),
                names
                    .iter()
                    .fold(path.clone(), |path, name| join(&path, name)),
            ),
        }
    }

    fn kind(&self) -> Result<(Kind, u64)> {
        match self {
            Self::Local(path) => {
                let meta = std::fs::symlink_metadata(path)
                    .with_context(|| format!("inspecting {}", path.display()))?;
                Ok(local_kind(path, &meta))
            }
            Self::Server(session, path) => {
                let entry = session.look(Lane::Transfer, |fs| fs.stat(path))?;
                Ok((entry.kind, entry.size))
            }
        }
    }

    fn list(&self) -> Result<Vec<(String, Kind, u64)>> {
        match self {
            Self::Local(path) => std::fs::read_dir(path)
                .with_context(|| format!("reading {}", path.display()))?
                .map(|entry| {
                    let entry = entry?;
                    let meta = entry.metadata()?;
                    let (kind, size) = local_kind(&entry.path(), &meta);
                    let name = entry.file_name().into_string().map_err(|name| {
                        anyhow::anyhow!("{} can’t be sent to a server", name.display())
                    })?;
                    Ok((name, kind, size))
                })
                .collect(),
            Self::Server(session, path) => {
                let entries = session.look(Lane::Transfer, |fs| fs.list(path))?;
                let parts = |entry: RemoteEntry| (entry.name, entry.kind, entry.size);
                Ok(entries.into_iter().map(parts).collect())
            }
        }
    }

    fn make_dir(&self) -> Result<()> {
        match self {
            Self::Local(path) => {
                std::fs::create_dir(path).with_context(|| format!("creating {}", path.display()))
            }
            Self::Server(session, path) => {
                sendable(path)?;
                session.change(Lane::Transfer, |fs| fs.make_dir(path))
            }
        }
    }

    /// Remove one thing: a file, a link, or an empty folder.
    fn remove(&self, kind: Kind) -> Result<()> {
        match self {
            Self::Local(path) => match kind {
                Kind::Dir => std::fs::remove_dir(path),
                // On Windows a link to a folder goes as a folder does.
                _ => std::fs::remove_file(path).or_else(|err| {
                    let is_link = matches!(kind, Kind::Link { .. });
                    is_link
                        .then(|| std::fs::remove_dir(path))
                        .unwrap_or(Err(err))
                }),
            }
            .with_context(|| format!("deleting {}", path.display())),
            Self::Server(session, path) => session.change(Lane::Transfer, |fs| match kind {
                Kind::Dir => fs.remove_dir(path),
                _ => fs.remove_file(path),
            }),
        }
    }
}

fn local_kind(path: &Path, meta: &std::fs::Metadata) -> (Kind, u64) {
    if !meta.is_symlink() {
        let kind = if meta.is_dir() { Kind::Dir } else { Kind::File };
        return (kind, if meta.is_dir() { 0 } else { meta.len() });
    }
    let target = std::fs::metadata(path).ok();
    let to_dir = target.as_ref().is_some_and(|target| target.is_dir());
    let size = target.map_or(0, |target| target.len());
    (Kind::Link { to_dir }, if to_dir { 0 } else { size })
}

/// Refuse a new name that would read as a command or path on the server.
fn sendable(path: &str) -> Result<()> {
    ensure!(
        valid_name(leaf(path)),
        "{:?} can’t be used on a server",
        leaf(path)
    );
    Ok(())
}

/// Everything in `root`, each folder before what is in it. Links are listed,
/// never entered.
fn walk(root: &Place, progress: &OpProgress) -> Result<Vec<Step>> {
    let mut steps: Vec<Step> = Vec::new();
    let mut next = Some(Vec::new());
    let mut unread = 0;
    while let Some(dir) = next {
        if progress.canceled() {
            return Err(OpCanceled.into());
        }
        for (name, kind, size) in root.below(&dir).list()? {
            let names = dir.iter().cloned().chain([name]).collect();
            steps.push(Step { names, kind, size });
        }
        next = None;
        while let Some(step) = steps.get(unread) {
            unread += 1;
            if step.kind == Kind::Dir {
                next = Some(step.names.clone());
                break;
            }
        }
    }
    Ok(steps)
}

fn remove_tree(root: &Place, kind: Kind) -> Result<()> {
    if kind == Kind::Dir {
        // Not cancelable: half a deletion helps nobody.
        for step in walk(root, &OpProgress::default())?.iter().rev() {
            root.below(&step.names).remove(step.kind)?;
        }
    }
    root.remove(kind)
}

/// Copy one file's bytes to a new file.
fn copy_file(from: &Place, to: &Place, verify: bool, progress: &OpProgress) -> Result<()> {
    if progress.canceled() {
        return Err(OpCanceled.into());
    }
    match (from, to) {
        (Place::Server(session, path), Place::Local(to)) => {
            let mut file = File::create_new(to).map_err(|err| match err.kind() {
                std::io::ErrorKind::AlreadyExists => RemoteError::Exists.into(),
                _ => anyhow::Error::new(err).context(format!("creating {}", to.display())),
            })?;
            session.change(Lane::Transfer, |fs| {
                fs.read(path, &mut |chunk| {
                    if progress.canceled() {
                        return Err(OpCanceled.into());
                    }
                    file.write_all(chunk).context("writing the download")?;
                    progress.add_done(chunk.len() as u64);
                    Ok(())
                })
            })?;
            // Where a full disk can still show up.
            file.sync_all().context("writing the download")
        }
        (Place::Local(from), Place::Server(session, path)) => {
            sendable(path)?;
            upload(from, session, path, false, progress)?;
            let sent = std::fs::metadata(from)?.len();
            if verify {
                let arrived = session.look(Lane::Transfer, |fs| fs.stat(path))?.size;
                ensure!(arrived == sent, "The server kept {arrived} of {sent} bytes");
            }
            Ok(())
        }
        (Place::Server(..), Place::Server(..)) => {
            let dir = tempfile::tempdir().context("making room for the transfer")?;
            let between = Place::Local(dir.path().join("file"));
            copy_file(from, &between, false, progress)?;
            copy_file(&between, to, verify, progress)
        }
        (Place::Local(_), Place::Local(_)) => bail!("neither side is on a server"),
    }
}

fn upload(
    from: &Path,
    session: &Session,
    path: &str,
    replace: bool,
    progress: &OpProgress,
) -> Result<()> {
    let open = || File::open(from).with_context(|| format!("opening {}", from.display()));
    open()?; // An unreadable file mustn't cost a connection.
    session.change(Lane::Transfer, |fs| {
        let mut source = Counted {
            file: open()?,
            progress,
        };
        fs.write(path, &mut source, replace)
    })
}

/// A file that reports its reading as progress and fails once canceled.
struct Counted<'a> {
    file: File,
    progress: &'a OpProgress,
}

impl Read for Counted<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.progress.canceled() {
            return Err(std::io::Error::other(OpCanceled));
        }
        let len = self.file.read(buffer)?;
        self.progress.add_done(len as u64);
        Ok(len)
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::{FakeFs, Node};
    use super::*;
    use crate::ops;

    fn file(bytes: &[u8]) -> Node {
        Node::File(bytes.into())
    }

    fn copy(from: &Path, to: &Path) -> Result<AppliedOp> {
        ops::apply(&FileOp::Copy {
            from: from.into(),
            to: to.into(),
        })
    }

    fn shift(from: &Path, to: &Path) -> Result<AppliedOp> {
        ops::apply(&FileOp::Move {
            from: from.into(),
            to: to.into(),
        })
    }

    /// `/site` with a file, a nested one, an empty folder and links.
    fn site(host: &str) -> (FakeFs, PathBuf) {
        let fake = FakeFs::default();
        let root = fake.serve(host);
        for (path, node) in [
            ("/secret", Node::Dir),
            ("/secret/keep", file(b"keep")),
            ("/site", Node::Dir),
            ("/site/a.txt", file(b"aaa")),
            ("/site/css", Node::Dir),
            ("/site/css/b.css", file(b"bb")),
            ("/site/empty", Node::Dir),
            ("/site/a-link", Node::Link("/site/a.txt".into())),
        ] {
            fake.put(path, node);
        }
        (fake, root)
    }

    #[test]
    fn a_folder_goes_down_and_back_up_and_undo_removes_each_copy() {
        let (fake, root) = site("tree.test");
        fake.put("/site/out", Node::Link("/secret".into()));
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("site");
        let progress = OpProgress::default();
        let op = FileOp::Copy {
            from: root.join("site"),
            to: local.clone(),
        };
        let down = ops::apply_with_progress(&op, &progress).unwrap();
        assert_eq!(std::fs::read(local.join("css/b.css")).unwrap(), b"bb");
        assert_eq!(std::fs::read(local.join("a-link")).unwrap(), b"aaa");
        assert!(local.join("empty").is_dir());
        assert!(!local.join("out").exists(), "linked folders are skipped");

        let up = copy(&local, &root.join("copy")).unwrap();
        assert_eq!(fake.get("/copy/css/b.css"), Some(file(b"bb")));
        assert_eq!(fake.get("/copy/empty"), Some(Node::Dir));

        ops::undo(&up).unwrap();
        assert_eq!(fake.get("/copy"), None);
        assert_eq!(fake.get("/copy/css/b.css"), None);
        ops::undo(&down).unwrap();
        assert!(!local.exists());
        assert_eq!(fake.get("/site/a.txt"), Some(file(b"aaa")));
    }

    #[test]
    fn a_move_takes_the_source_only_when_everything_arrived() {
        let (fake, root) = site("move.test");
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("site");
        // A link that would be lost stops it before anything happens.
        fake.put("/site/out", Node::Link("/secret".into()));
        assert!(shift(&root.join("site"), &local).is_err());
        assert!(!local.exists());
        assert!(fake.get("/site/a.txt").is_some());
        fake.0.lock().unwrap().nodes.remove("/site/out");

        let moved = shift(&root.join("site"), &local).unwrap();
        assert_eq!(fake.get("/site"), None);
        assert_eq!(std::fs::read(local.join("a.txt")).unwrap(), b"aaa");
        ops::undo(&moved).unwrap();
        assert!(!local.exists());
        assert_eq!(fake.get("/site/css/b.css"), Some(file(b"bb")));
    }

    #[test]
    fn within_a_server_a_move_is_a_rename_and_between_servers_a_copy() {
        let (fake, root) = site("one.test");
        let (other, other_root) = site("two.test");
        let op = FileOp::Rename {
            path: root.join("site"),
            new_name: "www".into(),
        };
        let renamed = ops::apply(&op).unwrap();
        assert_eq!(fake.get("/www/css/b.css"), Some(file(b"bb")));
        ops::undo(&renamed).unwrap();
        assert_eq!(fake.get("/www"), None);
        copy(&root.join("site"), &root.join("site 2")).unwrap();
        assert_eq!(fake.get("/site 2/a.txt"), Some(file(b"aaa")));

        shift(&root.join("site"), &other_root.join("from-one")).unwrap();
        assert_eq!(fake.get("/site"), None);
        assert_eq!(other.get("/from-one/css/b.css"), Some(file(b"bb")));
    }

    #[test]
    fn nothing_is_replaced_and_free_names_are_found_on_the_server() {
        let (fake, root) = site("taken.test");
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("a.txt");
        std::fs::write(&local, b"mine").unwrap();
        let taken = root.join("site/a.txt");
        assert!(ops::is_taken(&taken));
        assert!(copy(&local, &taken).is_err());
        assert!(copy(&taken, &local).is_err());
        assert_eq!(fake.get("/site/a.txt"), Some(file(b"aaa")));
        assert_eq!(std::fs::read(&local).unwrap(), b"mine");
        assert_eq!(
            ops::next_free_name(&taken).unwrap(),
            root.join("site/a 2.txt")
        );
        assert!(copy(&root.join("site"), &root.join("site/inside")).is_err());
    }

    #[test]
    fn deleting_is_for_good_and_never_follows_a_link() {
        let (fake, root) = site("delete.test");
        fake.put("/site/out", Node::Link("/secret".into()));
        let site = root.join("site");
        assert!(ops::apply(&FileOp::Delete { path: site.clone() }).is_err());
        ops::delete_permanently(&site.join("out")).unwrap();
        assert_eq!(fake.get("/site/out"), None);
        fake.put("/site/out", Node::Link("/secret".into()));
        ops::delete_permanently(&site).unwrap();
        assert_eq!(fake.get("/site/css/b.css"), None);
        assert_eq!(fake.get("/secret/keep"), Some(file(b"keep")));
    }

    #[test]
    fn undoing_a_new_folder_spares_what_was_put_in_it() {
        let (fake, root) = site("mkdir.test");
        let made = ops::apply(&FileOp::CreateFolder {
            path: root.join("new"),
        })
        .unwrap();
        fake.put("/new/work", file(b"work"));
        assert!(ops::undo(&made).is_err());
        assert_eq!(fake.get("/new/work"), Some(file(b"work")));
        fake.0.lock().unwrap().nodes.remove("/new/work");
        ops::undo(&made).unwrap();
        assert_eq!(fake.get("/new"), None);
    }

    #[test]
    fn a_canceled_transfer_leaves_no_partial_file() {
        let (fake, root) = site("cancel.test");
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("x");
        std::fs::write(&local, b"xx").unwrap();
        let progress = OpProgress::default();
        progress.request_cancel();
        for (from, to) in [
            (local.clone(), root.join("x")),
            (root.join("site"), dir.path().join("site")),
        ] {
            let err = ops::apply_with_progress(&FileOp::Copy { from, to }, &progress).unwrap_err();
            assert!(err.is::<OpCanceled>(), "{err:#}");
        }
        assert_eq!(fake.get("/x"), None);
        assert!(!dir.path().join("site").exists());
        // Canceled while the bytes are moving.
        let progress = OpProgress::default();
        let mut source = Counted {
            file: File::open(&local).unwrap(),
            progress: &progress,
        };
        assert_eq!(source.read(&mut [0]).unwrap(), 1);
        progress.request_cancel();
        assert!(source.read(&mut [0]).is_err());
    }

    #[test]
    fn an_edited_copy_replaces_the_original() {
        let (fake, root) = site("edit.test");
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("a.txt");
        let progress = OpProgress::default();
        download(&root.join("site/a.txt"), &local, &progress).unwrap();
        std::fs::write(&local, b"edited").unwrap();
        upload_over(&local, &root.join("site/a.txt"), &progress).unwrap();
        assert_eq!(fake.get("/site/a.txt"), Some(file(b"edited")));
    }
}

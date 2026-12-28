//! Local copies of server files. Apps and previews need a real file, so
//! opening one downloads it to Filex's cache folder. An opened copy is
//! remembered while Filex runs, to offer saving edits back to the server;
//! preview copies are reused until the file changes.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result, ensure};

use super::fs::RemoteEntry;
use super::session::{Lane, session_for, stat};
use super::transfer;
use crate::ops::OpProgress;

/// Previews download the whole file, so big ones don't get any.
pub const PREVIEW_LIMIT: u64 = 24 * 1024 * 1024;

/// How long unused copies stay. Long, because one may hold an edit that
/// never made it to the server.
const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// What tells two versions of a file apart without reading them.
type Version = (u64, Option<SystemTime>);

fn local_version(path: &Path) -> Option<Version> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

fn version(entry: &RemoteEntry) -> Version {
    (entry.size, entry.modified)
}

/// A file opened from a server.
#[derive(Debug, Clone)]
pub struct OpenCopy {
    pub remote: PathBuf,
    pub local: PathBuf,
    /// The copy as downloaded, or as last saved back or left alone.
    seen: Option<Version>,
    /// The server's file when it was copied.
    server: Version,
}

impl OpenCopy {
    /// Download `remote` to a folder of its own. Blocking.
    pub fn download(remote: &Path, progress: &OpProgress) -> Result<Self> {
        Self::download_into(&folder("open")?, remote, progress)
    }

    pub fn download_into(base: &Path, remote: &Path, progress: &OpProgress) -> Result<Self> {
        let entry = stat(remote)?;
        progress.set_total(entry.size);
        // Never reused: an old copy could hold edits, and would pass for
        // the server's file.
        let dir = tempfile::Builder::new().prefix("").tempdir_in(base)?.keep();
        let local = dir.join(&entry.name);
        transfer::download(remote, &local, progress)?;
        mark_downloaded(&local);
        Ok(Self {
            remote: remote.to_owned(),
            seen: local_version(&local),
            local,
            server: version(&entry),
        })
    }

    /// Whether an app has saved over the copy since it was last settled.
    /// A missing file (an app midway through replacing it) isn't an edit.
    pub fn is_edited(&self) -> bool {
        local_version(&self.local).is_some_and(|now| Some(now) != self.seen)
    }

    /// Whether the server's file is no longer the one that was opened, so
    /// that saving back would undo someone's change. Blocking.
    pub fn server_changed(&self) -> bool {
        stat(&self.remote).map_or(true, |entry| version(&entry) != self.server)
    }

    /// Leave the copy as it is: don't offer this edit again.
    pub fn settle(&mut self) {
        self.seen = local_version(&self.local);
    }

    /// Replace the server's file with the edited copy. Blocking.
    pub fn save_back(&mut self, progress: &OpProgress) -> Result<()> {
        // Before the upload: an edit saved during it must be offered again.
        let sent = local_version(&self.local).context("The edited copy is gone")?;
        progress.set_total(sent.0);
        transfer::upload_over(&self.local, &self.remote, progress)?;
        self.seen = Some(sent);
        self.server = version(&stat(&self.remote)?);
        Ok(())
    }
}

/// A local copy of `remote` to look at, downloaded unless there is a current
/// one. Fails for files over [`PREVIEW_LIMIT`]. Blocking.
pub fn preview(remote: &Path) -> Result<PathBuf> {
    preview_into(&folder("preview")?, remote)
}

fn preview_into(base: &Path, remote: &Path) -> Result<PathBuf> {
    let (session, place) = session_for(remote)?;
    let entry = session.look(Lane::Preview, |fs| fs.stat(&place.path))?;
    let too_big = "This file is too big to preview from a server";
    ensure!(entry.size <= PREVIEW_LIMIT, too_big);
    let key = format!("{}\n{:?}", place.url(), version(&entry));
    let dir = base.join(super::trust::digest_name(key.as_bytes()));
    let local = dir.join(&entry.name);
    if local.exists() {
        return Ok(local);
    }
    std::fs::create_dir_all(&dir)?;
    // Under another name until complete, so nobody reads half a picture.
    let mut file = tempfile::NamedTempFile::new_in(&dir)?;
    let mut len = 0;
    session.change(Lane::Preview, |fs| {
        fs.read(&place.path, &mut |chunk| {
            // The size was the server's claim, or a link's own.
            len += chunk.len() as u64;
            ensure!(len <= PREVIEW_LIMIT, too_big);
            Ok(file.write_all(chunk)?)
        })
    })?;
    file.persist(&local).context("keeping the preview")?;
    Ok(local)
}

/// `name` in Filex's cache, readable by this user only.
fn folder(name: &str) -> Result<PathBuf> {
    let base = dirs::cache_dir().context("no cache folder")?;
    let dir = base.join("filex").join("remote").join(name);
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

/// Remove copies nobody has touched in a month. Blocking; run once per
/// start.
pub fn clean() {
    for name in ["open", "preview"] {
        if let Ok(dir) = folder(name) {
            clean_older(&dir, KEEP);
        }
    }
}

/// Each copy is a folder holding one file; the newer of the two dates it.
fn clean_older(base: &Path, age: Duration) {
    let modified = |path: &Path| path.metadata().ok()?.modified().ok();
    for dir in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let dir = dir.path();
        let files = std::fs::read_dir(&dir).into_iter().flatten().flatten();
        let newest = files
            .filter_map(|file| modified(&file.path()))
            .chain(modified(&dir))
            .max();
        let old = |time: SystemTime| time.elapsed().is_ok_and(|elapsed| elapsed > age);
        if newest.is_some_and(old)
            && let Err(err) = std::fs::remove_dir_all(&dir)
        {
            tracing::warn!("couldn't remove an old copy of a server file: {err}");
        }
    }
}

/// Mark a file as coming from elsewhere, as browsers do, so the system asks
/// before running a downloaded program. Assumes the quarantine attribute's
/// `flags;hex time;agent;id` text form. Best effort.
#[cfg(target_os = "macos")]
fn mark_downloaded(path: &Path) {
    use std::os::unix::ffi::OsStrExt as _;
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let value = format!("0081;{:x};Filex;", now.map_or(0, |now| now.as_secs()));
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return;
    };
    // SAFETY: both names are NUL-terminated and `value` outlives the call.
    unsafe {
        libc::setxattr(
            path.as_ptr(),
            c"com.apple.quarantine".as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            0,
        );
    }
}

/// The Mark of the Web: an alternate data stream naming the Internet zone.
/// Assumes NTFS; elsewhere the write fails and nothing is marked.
#[cfg(windows)]
fn mark_downloaded(path: &Path) {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

/// Linux desktops run nothing without its executable bit, which downloads
/// don't get.
#[cfg(not(any(windows, target_os = "macos")))]
fn mark_downloaded(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::super::fake::{FakeFs, Node};
    use super::*;

    fn note(host: &str) -> (FakeFs, PathBuf, tempfile::TempDir) {
        let fake = FakeFs::default();
        let root = fake.serve(host);
        fake.put("/note.txt", Node::File(b"one".into()));
        (fake, root.join("note.txt"), tempfile::tempdir().unwrap())
    }

    #[test]
    fn an_edit_is_noticed_once_and_saved_back() {
        let (fake, remote, dir) = note("copies.test");
        let progress = OpProgress::default();
        let mut copy = OpenCopy::download_into(dir.path(), &remote, &progress).unwrap();
        assert_eq!(std::fs::read(&copy.local).unwrap(), b"one");
        assert_eq!(copy.local.file_name().unwrap(), "note.txt");
        assert!(!copy.is_edited() && !copy.server_changed());

        std::fs::write(&copy.local, b"edited").unwrap();
        assert!(copy.is_edited());
        let mut left = copy.clone();
        left.settle();
        assert!(!left.is_edited(), "not asked about twice");

        copy.save_back(&progress).unwrap();
        assert_eq!(fake.get("/note.txt"), Some(Node::File(b"edited".into())));
        assert!(!copy.is_edited() && !copy.server_changed());

        fake.put("/note.txt", Node::File(b"someone else".into()));
        assert!(copy.server_changed());
        // Opening it again never lands on the edited copy.
        let again = OpenCopy::download_into(dir.path(), &remote, &progress).unwrap();
        assert_ne!(again.local, copy.local);
    }

    #[test]
    fn previews_are_reused_until_the_file_changes_and_skip_big_files() {
        let (fake, remote, dir) = note("previews.test");
        let first = preview_into(dir.path(), &remote).unwrap();
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        assert_eq!(preview_into(dir.path(), &remote).unwrap(), first);
        fake.put("/note.txt", Node::File(b"longer".into()));
        let second = preview_into(dir.path(), &remote).unwrap();
        assert_eq!(std::fs::read(&second).unwrap(), b"longer");
        fake.put("/big", Node::File(vec![0; PREVIEW_LIMIT as usize + 1]));
        assert!(preview_into(dir.path(), &remote.with_file_name("big")).is_err());
        // A small link to a big file is caught while reading.
        fake.put("/link", Node::Link("/big".into()));
        assert!(preview_into(dir.path(), &remote.with_file_name("link")).is_err());
    }

    #[test]
    fn only_old_copies_are_cleaned() {
        let (_fake, remote, dir) = note("clean.test");
        let copy = OpenCopy::download_into(dir.path(), &remote, &OpProgress::default()).unwrap();
        clean_older(dir.path(), Duration::from_secs(60));
        assert!(copy.local.exists());
        std::thread::sleep(Duration::from_millis(20));
        clean_older(dir.path(), Duration::from_millis(1));
        assert!(!copy.local.exists());
    }
}

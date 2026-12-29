//! "Just in": files that turned up on this computer lately and haven't been
//! put away yet, newest first, wherever they landed.
//!
//! The index knows which files changed lately; each one's creation time on
//! disk then says whether it is *new* or only edited. A file leaves the list
//! once it is filed (moved with Filex, or told to stay), or after [`DAYS`].

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use crate::daemon::ipc::{Client, Query};
use crate::listing::{Entry, FileKind};
use crate::ops::AppliedOp;
use crate::search::filter::{Bound, Filter};

/// The page's reserved spelling as a location, like
/// [`THIS_PC`](crate::drives::THIS_PC): `:` can't be in a Windows file name,
/// and it is relative, so no real folder is ever spelled this way.
const LOCATION: &str = "::{filex-just-in}";

/// What the page is called on screen.
pub const LABEL: &str = "Just in";

/// How long a file counts as new.
pub const DAYS: u64 = 7;
const WINDOW: Duration = Duration::from_secs(DAYS * 24 * 60 * 60);

/// The most files the page lists. Someone with more than this waiting won't
/// read to the end of it.
pub const CAP: usize = 200;

/// The page as a navigable path.
pub fn location() -> PathBuf {
    PathBuf::from(LOCATION)
}

/// Whether `path` is the page rather than a folder.
pub fn is_just_in(path: &Path) -> bool {
    path.as_os_str() == LOCATION
}

/// The folders things land in by default, where nothing is put away yet.
pub fn inboxes() -> Vec<PathBuf> {
    [dirs::download_dir(), dirs::desktop_dir(), dirs::home_dir()]
        .into_iter()
        .flatten()
        .collect()
}

/// The files that just came in. Blocks on the daemon and the disk.
pub fn find(client: &Client, filed: &Filed, cancel: &AtomicBool) -> Result<Vec<Entry>> {
    let since = SystemTime::now() - WINDOW;
    let mut arrivals = Arrivals::new(since, filed, inboxes());
    let seconds = since.duration_since(UNIX_EPOCH)?.as_secs() as i64;
    let query = Query {
        filters: vec![Filter::Modified(Bound::Ge(seconds))],
        limit: 1000,
        ..Default::default()
    };
    client.stream_matches(query, cancel, |batch| {
        for hit in batch.hits.into_iter().filter(|hit| !hit.is_dir) {
            arrivals.offer(&hit.path);
        }
        true
    })?;
    Ok(arrivals.finish())
}

/// The files already put away, with when. Remembered only as long as they
/// would still count as new, so the set stays small.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Filed(BTreeMap<PathBuf, SystemTime>);

impl Filed {
    /// Load from `file`; missing or corrupt reads as empty, which only means
    /// a few files show up again.
    pub fn load(file: &Path) -> Self {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|contents| serde_json::from_str(&contents).ok())
            .unwrap_or_default()
    }

    /// Write as JSON via a sibling temp file + rename.
    pub fn save(&self, file: &Path) -> Result<()> {
        let parent = file.parent().context("filed list has no parent dir")?;
        std::fs::create_dir_all(parent)?;
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string(self)?)?;
        std::fs::rename(&tmp, file).with_context(|| format!("replacing {}", file.display()))
    }

    /// Whether `path`, or a folder it is in, was put away.
    pub fn contains(&self, path: &Path) -> bool {
        path.ancestors().any(|path| self.0.contains_key(path))
    }

    /// `path` is where it belongs.
    pub fn add(&mut self, path: PathBuf, now: SystemTime) {
        self.0
            .retain(|_, at| now.duration_since(*at).is_ok_and(|age| age < WINDOW));
        self.0.insert(path, now);
    }

    /// Follow something Filex did. What the user moved, copied or made is
    /// where they want it; undoing that makes it new again.
    pub fn follow(&mut self, op: &AppliedOp, undo: bool, now: SystemTime) {
        let to = match op {
            AppliedOp::Moved { to, .. }
            | AppliedOp::Copied { to, .. }
            | AppliedOp::Created { path: to } => to,
            // A new name alone doesn't put a file away, nor bring it back.
            AppliedOp::Renamed { from, to } => {
                let (from, to) = if undo { (to, from) } else { (from, to) };
                if let Some(at) = self.0.remove(from) {
                    self.0.insert(to.clone(), at);
                }
                return;
            }
            AppliedOp::Deleted { .. } => return,
        };
        if undo {
            self.0.remove(to);
        } else {
            self.add(to.clone(), now);
        }
    }

    /// The folders files were last put in, latest first.
    pub fn folders(&self) -> Vec<PathBuf> {
        let mut latest: Vec<_> = self.0.iter().collect();
        latest.sort_by_key(|(_, at)| Reverse(**at));
        let mut folders: Vec<PathBuf> = Vec::new();
        for folder in latest.iter().filter_map(|(path, _)| path.parent()) {
            if !folders.iter().any(|known| known == folder) {
                folders.push(folder.to_path_buf());
            }
        }
        folders
    }
}

/// Picks the newest [`CAP`] arrivals out of a stream of candidates.
struct Arrivals<'a> {
    since: SystemTime,
    filed: &'a Filed,
    /// Folders things land in by default: any kind of file counts there.
    /// Elsewhere, only the kinds people keep.
    inboxes: Vec<PathBuf>,
    /// Oldest on top, so the one to drop is at hand.
    newest: BinaryHeap<Reverse<(SystemTime, PathBuf, u64)>>,
    /// Folders already asked about, and whether files in them are skipped.
    skipped: HashMap<PathBuf, bool>,
}

impl<'a> Arrivals<'a> {
    fn new(since: SystemTime, filed: &'a Filed, inboxes: Vec<PathBuf>) -> Self {
        Self {
            since,
            filed,
            inboxes,
            newest: BinaryHeap::new(),
            skipped: HashMap::new(),
        }
    }

    fn offer(&mut self, path: &Path) {
        // Cheapest checks first: most candidates are a program's own files.
        let Some(folder) = path.parent() else {
            return;
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let kind = FileKind::of(&name, false);
        if is_machine_file(path)
            || self.filed.contains(path)
            || matches!(kind, FileKind::Code | FileKind::Other)
                && !self.inboxes.iter().any(|inbox| inbox == folder)
            || self.skips(folder)
        {
            return;
        }
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        // Not every Linux filesystem records creation; there an edited file
        // counts as new.
        let Ok(arrived) = meta.created().or_else(|_| meta.modified()) else {
            return;
        };
        if !meta.is_file() || arrived < self.since {
            return;
        }
        self.newest
            .push(Reverse((arrived, path.to_path_buf(), meta.len())));
        if self.newest.len() > CAP {
            self.newest.pop();
        }
    }

    /// Whether nothing in `folder` is worth listing by itself: it is in a
    /// source checkout, where builds make files all day, or it came in as a
    /// whole (an unpacked archive, a package manager's download).
    fn skips(&mut self, folder: &Path) -> bool {
        if let Some(known) = self.skipped.get(folder) {
            return *known;
        }
        let found = folder.join(".git").exists()
            || std::fs::metadata(folder)
                .and_then(|meta| meta.created())
                .is_ok_and(|created| created >= self.since)
            || folder.parent().is_some_and(|parent| self.skips(parent));
        self.skipped.insert(folder.to_path_buf(), found);
        found
    }

    fn finish(self) -> Vec<Entry> {
        self.newest
            .into_sorted_vec()
            .into_iter()
            .map(|Reverse((arrived, path, size))| Entry {
                name: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                path,
                is_dir: false,
                size,
                modified: Some(arrived),
                is_hidden: false,
                badge: None,
            })
            .collect()
    }
}

/// Whether `path` is a program's own file rather than one the user got:
/// hidden, in an app bundle, or in the folders apps keep their data in.
fn is_machine_file(path: &Path) -> bool {
    // Go keeps its downloaded packages in plain sight.
    path.ancestors().any(|folder| folder.ends_with("go/pkg"))
        || path.components().any(|part| {
            matches!(part, Component::Normal(name) if {
                let name = name.to_string_lossy();
                name.starts_with('.')
                    || name.ends_with(".app")
                    || matches!(&*name, "Library" | "AppData" | "ProgramData")
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|entry| entry.name.as_str()).collect()
    }

    /// A folder that isn't in a program's own area: its name isn't hidden,
    /// unlike a temp folder's, and on Windows, where those are in `AppData`,
    /// it is in the home folder.
    fn scratch() -> (tempfile::TempDir, PathBuf) {
        let parent = if cfg!(windows) {
            dirs::home_dir().unwrap()
        } else {
            std::env::temp_dir()
        };
        let dir = tempfile::Builder::new()
            .prefix("in")
            .tempdir_in(parent)
            .unwrap();
        let path = dir.path().canonicalize().unwrap();
        (dir, path)
    }

    #[test]
    fn lists_what_the_user_got_and_not_what_programs_made() {
        let (_dir, root) = scratch();
        // The folders were there first; only the files are new.
        for folder in ["inbox", "work", "repo/.git", "repo/img", ".cache", "go/pkg"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        std::thread::sleep(Duration::from_millis(20));
        let since = SystemTime::now();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::create_dir(root.join("unpacked")).unwrap();
        let files = [
            "inbox/setup.weird",
            "work/report.pdf",
            "work/state.weird",
            "work/filed.pdf",
            "repo/img/build.png",
            ".cache/tile.png",
            "go/pkg/logo.png",
            "unpacked/photo.jpg",
        ];
        let mut filed = Filed::default();
        filed.add(root.join("work/filed.pdf"), SystemTime::now());
        let mut arrivals = Arrivals::new(since, &filed, vec![root.join("inbox")]);
        for file in files {
            std::fs::write(root.join(file), b"x").unwrap();
            std::thread::sleep(Duration::from_millis(5));
            arrivals.offer(&root.join(file));
        }
        arrivals.offer(&root.join("work/gone.pdf"));
        assert_eq!(names(&arrivals.finish()), ["report.pdf", "setup.weird"]);
    }

    #[test]
    fn an_old_file_edited_today_did_not_just_come_in() {
        let (_dir, root) = scratch();
        let file = root.join("notes.txt");
        std::fs::write(&file, b"x").unwrap();
        // Filesystems without creation times can't tell the two apart.
        if std::fs::metadata(&file).unwrap().created().is_err() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
        let since = SystemTime::now();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&file, b"edited").unwrap();
        let filed = Filed::default();
        let mut arrivals = Arrivals::new(since, &filed, vec![root]);
        arrivals.offer(&file);
        assert!(arrivals.finish().is_empty());
        assert!(!is_machine_file(&file), "its age kept it out");
    }

    #[test]
    fn filing_follows_moves_and_undo_and_forgets_old_ones() {
        let now = SystemTime::now();
        let moved = |to: &str| AppliedOp::Moved {
            from: "/in/a.pdf".into(),
            to: to.into(),
        };
        let mut filed = Filed::default();
        filed.follow(&moved("/docs/a.pdf"), false, now);
        assert!(filed.contains(Path::new("/docs/a.pdf")));
        assert!(!filed.contains(Path::new("/in/a.pdf")));
        filed.follow(&moved("/docs/a.pdf"), true, now);
        assert_eq!(filed, Filed::default());

        filed.follow(&moved("/docs/a.pdf"), false, now);
        filed.follow(&moved("/art"), false, now + Duration::from_secs(1));
        assert!(filed.contains(Path::new("/art/b.png")), "inside it too");
        assert_eq!(filed.folders(), [Path::new("/"), Path::new("/docs")]);
        filed.add("/later".into(), now + WINDOW + Duration::from_secs(5));
        assert!(!filed.contains(Path::new("/docs/a.pdf")));
    }

    #[test]
    fn filed_files_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("filed.json");
        let mut filed = Filed::default();
        filed.add("/docs/a.pdf".into(), SystemTime::now());
        filed.save(&file).unwrap();
        assert_eq!(Filed::load(&file), filed);
        assert_eq!(Filed::load(&dir.path().join("none")), Filed::default());
    }

    #[test]
    #[ignore = "measures the running daemon"]
    fn live() {
        let client = Client::try_connect().unwrap();
        let start = std::time::Instant::now();
        let found = find(&client, &Filed::default(), &AtomicBool::new(false)).unwrap();
        eprintln!("{} files in {:?}", found.len(), start.elapsed());
        let mut folders: HashMap<PathBuf, usize> = HashMap::new();
        for e in &found {
            let top: PathBuf = e.path.parent().unwrap().components().take(5).collect();
            *folders.entry(top).or_default() += 1;
        }
        eprintln!("{folders:#?}");
        let mut kinds: HashMap<String, usize> = HashMap::new();
        for e in &found {
            let kind = crate::listing::FileKind::of(&e.name, false);
            *kinds.entry(format!("{kind:?}")).or_default() += 1;
        }
        eprintln!("{kinds:?}");
    }
}

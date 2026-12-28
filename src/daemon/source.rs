//! Where the index learns what is on disk: the full enumeration behind a
//! build, and the live changes after it. The builder and the server only
//! know [`IndexSource`], so another source (the planned Windows MFT/USN
//! helper, `docs/design-updater.md`) can stand in for the directory walk and
//! `notify` without touching either.
//!
//! Every source must pass the contract tests below; add new ones to
//! `sources()`.
use super::watch::{Handler, RootWatches};
use crate::{
    catalog::segment::{Identity, Record, Root},
    ingest::{self, IndexFilter},
};
use anyhow::Result;
use std::{
    path::Path,
    sync::{Arc, RwLock, atomic::AtomicBool},
};

/// What one [`IndexSource::enumerate`] call covers.
pub(super) struct Scan<'a> {
    pub root: &'a Root,
    /// A directory inside the root whose record (this ID) the caller already
    /// holds: only what lies under it is enumerated. `None`: the whole root,
    /// its own record included.
    pub under: Option<(&'a Path, u64)>,
    /// The daemon's own data directory, never indexed.
    pub excluded: &'a Path,
    pub filter: &'a IndexFilter,
}

/// Picks an entry's ID from its path, its parent's ID (0 for a root) and
/// its native identity.
pub(super) type Allocate<'a> = &'a mut dyn FnMut(&Path, u64, &Identity) -> u64;
pub(super) type Emit<'a> = &'a mut dyn FnMut(Record) -> Result<()>;

pub(super) trait IndexSource: Send + Sync {
    /// Emits a record for everything `scan` covers that its filter keeps.
    /// A directory's ID is allocated before its children's. Symlinks are
    /// recorded, not followed. Returns how many entries couldn't be read;
    /// fails once `cancel` is set or `emit` does.
    fn enumerate(
        &self,
        scan: Scan<'_>,
        allocate: Allocate<'_>,
        emit: Emit<'_>,
        cancel: &AtomicBool,
    ) -> Result<usize>;

    /// Live changes for the roots added to the result, sent to `handler` as
    /// absolute paths until it is dropped. Lost events must surface as a
    /// rescan event or an error, never silently. Filtered areas may still
    /// be reported; the handler drops them.
    fn watch(
        &self,
        handler: Handler,
        filter: Arc<RwLock<IndexFilter>>,
    ) -> Result<Box<dyn WatchedRoots>>;
}

pub(super) trait WatchedRoots: Send + Sync {
    fn add_root(&self, root: &Path) -> Result<()>;
    fn remove_root(&self, root: &Path);
    /// The filter changed, or watches may have died: bring them back in
    /// line, off the calling thread.
    fn resync(&self);
}

/// The per-user source every platform ships: a parallel directory walk, and
/// `notify` watches. Needs no elevation, so it sees what the user can read.
pub(super) struct LocalSource;

impl IndexSource for LocalSource {
    fn enumerate(
        &self,
        scan: Scan<'_>,
        allocate: Allocate<'_>,
        emit: Emit<'_>,
        cancel: &AtomicBool,
    ) -> Result<usize> {
        let Scan {
            root,
            under,
            excluded,
            filter,
        } = scan;
        match under {
            None => ingest::walk(root, excluded, filter, allocate, emit, cancel),
            Some((dir, id)) => {
                ingest::walk_under(root, dir, id, excluded, filter, allocate, emit, cancel)
            }
        }
    }

    fn watch(
        &self,
        handler: Handler,
        filter: Arc<RwLock<IndexFilter>>,
    ) -> Result<Box<dyn WatchedRoots>> {
        Ok(Box::new(RootWatches::new(handler, filter)?))
    }
}

impl WatchedRoots for RootWatches {
    fn add_root(&self, root: &Path) -> Result<()> {
        Ok(self.add_root(root)?)
    }
    fn remove_root(&self, root: &Path) {
        self.remove_root(root);
    }
    fn resync(&self) {
        self.resync();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::BTreeMap,
        fs,
        path::PathBuf,
        sync::{Mutex, atomic::Ordering, mpsc},
        time::{Duration, Instant},
    };

    /// Every implementation this platform can run, held to one contract.
    fn sources() -> Vec<(&'static str, Box<dyn IndexSource>)> {
        vec![("local", Box::new(LocalSource))]
    }

    fn filter() -> IndexFilter {
        IndexFilter::from_settings(&crate::settings::Settings {
            exclude_dev_folders: true,
            excluded_folder_names: vec!["skipme".into()],
            ..Default::default()
        })
    }

    /// `docs/old/notes.txt`, an excluded folder, and a data directory.
    fn tree() -> (tempfile::TempDir, Root) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        for sub in ["docs/old", "docs/skipme", "data"] {
            fs::create_dir_all(path.join(sub)).unwrap();
        }
        for file in ["top.txt", "docs/old/notes.txt", "docs/skipme/x", "data/wal"] {
            fs::write(path.join(file), b"some notes").unwrap();
        }
        let root = Root {
            id: 3,
            path,
            device: 0,
        };
        (dir, root)
    }

    /// Runs a scan; the emitted records by path relative to the root.
    fn scan(
        source: &dyn IndexSource,
        root: &Root,
        under: Option<(&Path, u64)>,
        cancel: &AtomicBool,
    ) -> Result<BTreeMap<String, Record>> {
        let mut paths = BTreeMap::<u64, PathBuf>::new();
        let mut known: Vec<u64> = [0].into_iter().chain(under.map(|(_, id)| id)).collect();
        let mut records = Vec::new();
        let mut next = 100;
        let skipped = source.enumerate(
            Scan {
                root,
                under,
                excluded: &root.path.join("data"),
                filter: &filter(),
            },
            &mut |path, parent, _| {
                assert!(known.contains(&parent), "{path:?} came before its parent");
                next += 1;
                known.push(next);
                paths.insert(next, path.to_path_buf());
                next
            },
            &mut |record| {
                records.push(record);
                Ok(())
            },
            cancel,
        )?;
        assert_eq!(skipped, 0);
        Ok(records
            .into_iter()
            .map(|record| {
                let path = &paths[&record.id];
                // What a source reports must match a fresh look at the path.
                let fresh = ingest::inspect(path, record.id, record.parent, root.id).unwrap();
                assert_eq!(record, fresh, "{path:?}");
                let relative = path.strip_prefix(&root.path).unwrap();
                (relative.to_string_lossy().replace('\\', "/"), record)
            })
            .collect())
    }

    #[test]
    fn enumerates_what_the_filter_keeps_under_its_parents() {
        for (name, source) in sources() {
            let (_dir, root) = tree();
            let live = AtomicBool::new(false);
            let found = scan(&*source, &root, None, &live).unwrap();
            let paths: Vec<_> = found.keys().map(String::as_str).collect();
            assert_eq!(
                paths,
                ["", "docs", "docs/old", "docs/old/notes.txt", "top.txt"],
                "{name}"
            );
            assert_eq!(found[""].parent, 0, "{name}");
            assert_eq!(found["docs/old"].parent, found["docs"].id, "{name}");

            // Under a directory: only its contents, hung off the given ID.
            let docs = root.path.join("docs");
            let found = scan(&*source, &root, Some((&docs, 7)), &live).unwrap();
            let paths: Vec<_> = found.keys().map(String::as_str).collect();
            assert_eq!(paths, ["docs/old", "docs/old/notes.txt"], "{name}");
            assert_eq!(found["docs/old"].parent, 7, "{name}");
        }
    }

    #[test]
    fn a_cancelled_enumeration_fails() {
        for (name, source) in sources() {
            let (_dir, root) = tree();
            let cancel = AtomicBool::new(false);
            cancel.store(true, Ordering::Relaxed);
            assert!(scan(&*source, &root, None, &cancel).is_err(), "{name}");
        }
    }

    #[test]
    fn a_missing_root_fails_rather_than_looking_empty() {
        for (name, source) in sources() {
            let (dir, root) = tree();
            drop(dir);
            let live = AtomicBool::new(false);
            assert!(scan(&*source, &root, None, &live).is_err(), "{name}");
        }
    }

    #[test]
    fn reports_changes_under_a_root_until_it_is_removed() {
        for (name, source) in sources() {
            let (_dir, root) = tree();
            let (tx, rx) = mpsc::channel();
            let tx = Mutex::new(tx);
            let handler: Handler = Arc::new(move |event: notify::Result<notify::Event>| {
                for path in event.map(|e| e.paths).unwrap_or_default() {
                    let _ = tx.lock().unwrap().send(path);
                }
            });
            let watched = source
                .watch(handler, Arc::new(RwLock::new(filter())))
                .unwrap();
            assert!(
                watched.add_root(&root.path.join("missing")).is_err(),
                "{name}: an unwatchable root must say so"
            );
            watched.add_root(&root.path).unwrap();
            let wait_for = |path: &Path| {
                let deadline = Instant::now() + Duration::from_secs(10);
                while Instant::now() < deadline {
                    if rx.recv_timeout(Duration::from_millis(100)).as_deref() == Ok(path) {
                        return;
                    }
                }
                panic!("{name}: no event for {path:?}");
            };
            let deep = root.path.join("docs/old");
            fs::write(deep.join("new.txt"), b"x").unwrap();
            wait_for(&deep.join("new.txt"));
            fs::rename(deep.join("new.txt"), deep.join("moved.txt")).unwrap();
            wait_for(&deep.join("moved.txt"));
            fs::remove_file(deep.join("moved.txt")).unwrap();
            wait_for(&deep.join("moved.txt"));

            watched.resync();
            watched.remove_root(&root.path);
            let late = deep.join("late.txt");
            std::thread::sleep(Duration::from_millis(300));
            fs::write(&late, b"x").unwrap();
            std::thread::sleep(Duration::from_millis(500));
            assert!(rx.try_iter().all(|path| path != late), "{name}");
        }
    }
}

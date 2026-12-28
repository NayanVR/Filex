//! Repairs a watcher overflow without walking a whole root (FIL-88).
//!
//! macOS drops events in any large burst, however fast the callback, and
//! names only the watched root. Walking it re-reads every file. This stats
//! just the directories the view holds, and re-lists only those whose
//! modification time moved.
//!
//! Assumes creating, deleting or renaming an entry updates its directory's
//! modification time. POSIX requires it; exFAT and some network filesystems
//! don't. It also can't see a file rewritten in place, whose size and time
//! then stay stale. Both are why a whole walk still follows, less often
//! ([`super::writer`]'s `FULL_WALK_GAP`).
use super::view::View;
use crate::{
    catalog::{
        path_codec::{os_name, raw_name},
        segment::Record,
    },
    ingest::{self, IndexFilter},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

/// Threads reading directory times: past this a local disk gains little.
const MAX_THREADS: usize = 4;

/// Changed paths (`true`: gone), as the writer takes an event batch.
pub(super) type Found = BTreeMap<PathBuf, bool>;

/// What differs between `view` and the filesystem in the directories of
/// `roots` changed since the view recorded them. Modification times are
/// kept in whole seconds, so a directory modified at or after `since` (Unix
/// seconds, when it could last have been read) is always listed again.
/// `None` once `stop` is set or more than `limit` paths differ.
pub(super) fn sweep(
    view: &View,
    filter: &IndexFilter,
    roots: &BTreeSet<u32>,
    since: i64,
    limit: usize,
    stop: &AtomicBool,
) -> Option<Found> {
    let dirs: Vec<u64> = view.directory_ids().collect();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(MAX_THREADS));
    let moved = |id: u64| {
        let dir = view.record(id).filter(|dir| roots.contains(&dir.root))?;
        let path = view.path(id)?;
        // One that is gone shows up in its parent's listing.
        let now = ingest::inspect(&path, id, dir.parent, dir.root).ok()?;
        let moved = now.mtime != dir.mtime || now.mtime.is_none_or(|t| t >= since);
        (now.is_dir() && moved).then_some((dir, path))
    };
    let changed: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = (dirs.chunks(dirs.len().div_ceil(threads).max(1)))
            .map(|ids| {
                let live = move || !stop.load(Ordering::Relaxed);
                scope.spawn(move || {
                    let ids = ids.iter().take_while(|_| live());
                    ids.filter_map(|&id| moved(id)).collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap_or_default())
            .collect()
    });

    let mut found = Found::new();
    for (dir, path) in changed {
        if stop.load(Ordering::Relaxed) || found.len() > limit {
            return None;
        }
        // Unreadable now: leave its records to the whole walk.
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        let root = view.roots.iter().find(|r| r.id == dir.root)?;
        let mut held: HashMap<Vec<u8>, Record> = (view.children(dir.id))
            .map(|r| (r.name.clone(), r))
            .collect();
        for entry in entries.flatten() {
            let entry_path = entry.path();
            let old = held.remove(&raw_name(&entry.file_name()));
            if filter.excludes(&root.path, &entry_path) {
                continue;
            }
            // Same name, maybe another file: editors save by renaming over.
            let same = old.is_some_and(|old| {
                ingest::inspect(&entry_path, old.id, old.parent, old.root)
                    .is_ok_and(|now| now == old)
            });
            if !same {
                found.insert(entry_path, false);
            }
        }
        found.extend(
            held.into_keys()
                .map(|name| (path.join(os_name(&name)), true)),
        );
        // Its own record, for the new modification time.
        found.insert(path, false);
    }
    (!stop.load(Ordering::Relaxed) && found.len() <= limit).then_some(found)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{
        catalog::segment::{Root, Segment},
        settings::Settings,
    };
    use std::{fs, path::Path, sync::Arc};

    const LATER: i64 = i64::MAX;

    /// A view holding `names` under `root` as the filesystem has them now.
    fn view_of(root: &Path, names: &[&str]) -> View {
        let roots = vec![Root {
            id: 1,
            path: root.into(),
            device: 0,
        }];
        let mut ids = HashMap::from([(root.to_path_buf(), 1)]);
        let mut records = vec![ingest::inspect(root, 1, 0, 1).unwrap()];
        for (id, name) in (2..).zip(names) {
            let path = root.join(name);
            let parent = ids[path.parent().unwrap()];
            records.push(ingest::inspect(&path, id, parent, 1).unwrap());
            ids.insert(path, id);
        }
        View {
            base: Arc::new(Segment::build(records, roots.clone(), 0).unwrap()),
            parts: vec![],
            deltas: vec![],
            layers: vec![],
            roots,
            epoch: 0,
        }
    }

    fn age(path: &Path) {
        let file = fs::File::open(path).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000))
            .unwrap();
    }

    fn tree() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::create_dir(root.join("quiet")).unwrap();
        for file in ["a/one", "a/two", "a/b/three", "quiet/four"] {
            fs::write(root.join(file), b"x").unwrap();
        }
        for dir in ["a/b", "a", "quiet", ""] {
            age(&root.join(dir));
        }
        (dir, root)
    }
    const NAMES: [&str; 7] = [
        "a",
        "quiet",
        "a/b",
        "a/one",
        "a/two",
        "a/b/three",
        "quiet/four",
    ];

    fn run(view: &View, since: i64, limit: usize) -> Option<Found> {
        let filter = IndexFilter::from_settings(&Settings {
            excluded_folder_names: vec!["skipme".into()],
            ..Default::default()
        });
        sweep(
            view,
            &filter,
            &[1].into(),
            since,
            limit,
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn only_changed_directories_are_listed_again() {
        let (_dir, root) = tree();
        let view = view_of(&root, &NAMES);
        assert_eq!(
            run(&view, LATER, 100),
            Some(Found::new()),
            "nothing changed"
        );

        fs::remove_file(root.join("a/one")).unwrap();
        fs::write(root.join("a/new"), b"x").unwrap();
        fs::create_dir(root.join("a/skipme")).unwrap();
        // Saved the way editors do: a new file renamed over the old one.
        fs::write(root.join("a/tmp"), b"longer").unwrap();
        fs::rename(root.join("a/tmp"), root.join("a/two")).unwrap();
        let expected: Found = [
            ("a", false),
            ("a/new", false),
            ("a/one", true),
            ("a/two", false),
        ]
        .map(|(path, gone)| (root.join(path), gone))
        .into();
        assert_eq!(run(&view, LATER, 100), Some(expected));
        assert_eq!(run(&view, LATER, 3), None, "too many: walk instead");

        // Changes already in an overlay aren't found again.
        let mut view = view;
        let mut layer = super::super::view::Overlay::default();
        let a = ingest::inspect(&root.join("a"), 2, 1, 1).unwrap();
        let new = ingest::inspect(&root.join("a/new"), 9, 2, 1).unwrap();
        let two = ingest::inspect(&root.join("a/two"), 6, 2, 1).unwrap();
        for (id, record) in [(2, Some(a)), (9, Some(new)), (5, None), (6, Some(two))] {
            layer.put(id, record);
        }
        view.layers.push(Arc::new(layer));
        assert_eq!(run(&view, LATER, 100), Some(Found::new()));
        fs::remove_file(root.join("a/new")).unwrap();
        age(&root.join("a"));
        let found = run(&view, LATER, 100).unwrap();
        assert_eq!(found.get(&root.join("a/new")), Some(&true));
    }

    /// Times are whole seconds, so a second change within the second the
    /// view last read a directory leaves its time equal.
    #[test]
    fn a_directory_changed_in_the_second_it_was_read_is_listed() {
        let (_dir, root) = tree();
        let view = view_of(&root, &NAMES);
        fs::write(root.join("quiet/five"), b"x").unwrap();
        age(&root.join("quiet"));
        assert_eq!(run(&view, 1001, 100), Some(Found::new()));
        assert!(
            run(&view, 1000, 100)
                .unwrap()
                .contains_key(&root.join("quiet/five"))
        );
    }

    #[test]
    fn a_removed_directory_is_one_deletion() {
        let (_dir, root) = tree();
        let view = view_of(&root, &NAMES);
        fs::remove_dir_all(root.join("a")).unwrap();
        let found = run(&view, LATER, 100).unwrap();
        assert_eq!(found.get(&root.join("a")), Some(&true));
        assert!(
            found.keys().all(|p| p == &root || p == &root.join("a")),
            "{found:?}"
        );
    }
}

//! Query epochs share immutable base mappings, a few small immutable delta
//! segments flushed from earlier overlays, and small in-memory overlay layers.
//! An ID is served from the newest level that holds it: overlays, then deltas
//! newest first, then the base. A large base is split into several segments
//! holding disjoint IDs (FIL-84); together they are one level.
use crate::catalog::segment::{Identity, Record, Root, Segment, os_name, raw_name};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
};
#[derive(Clone, Default)]
pub struct Overlay {
    pub records: BTreeMap<u64, Option<Record>>,
    children: HashMap<(u64, Vec<u8>), u64>,
}

#[cfg(test)]
mod record_tests {
    use super::*;
    use crate::catalog::segment::{Identity, Root};

    #[test]
    fn appended_records_keep_base_paths_but_tombstones_hide_descendants() {
        let record = |id, parent, directory| Record {
            id,
            parent,
            root: 1,
            name: format!("entry-{id}").into_bytes(),
            flags: if directory { Record::DIRECTORY } else { 0 },
            identity: Identity::default(),
            size: Some(id),
            mtime: None,
        };
        let roots = vec![Root {
            id: 1,
            path: "/fixture".into(),
            device: 0,
        }];
        let base = Arc::new(
            Segment::build(
                [record(1, 0, true), record(2, 1, true), record(3, 2, false)],
                roots.clone(),
                0,
            )
            .unwrap(),
        );
        let mut changes = Overlay::default();
        changes.put(4, Some(record(4, 2, false)));
        changes.put(5, Some(record(5, 999, false)));
        let mut view = View {
            roots,
            base,
            parts: vec![],
            deltas: vec![],
            layers: vec![Arc::new(changes.clone())],
            epoch: 1,
        };
        assert_eq!(
            view.records().map(|r| r.id).collect::<Vec<_>>(),
            [1, 2, 3, 4]
        );
        assert!(
            view.records_projected(false, false)
                .all(|r| r.id == 4 || r.size.is_none())
        );
        changes.put(2, None);
        view.layers = vec![Arc::new(changes)];
        assert_eq!(view.records().map(|r| r.id).collect::<Vec<_>>(), [1]);
        view.roots.clear();
        assert_eq!(view.records().count(), 0);
    }
}
impl Overlay {
    pub fn put(&mut self, id: u64, record: Option<Record>) {
        if let Some(Some(old)) = self.records.get(&id) {
            self.children.remove(&(old.parent, old.name.clone()));
        }
        if let Some(r) = &record {
            self.children.insert((r.parent, r.name.clone()), id);
        }
        self.records.insert(id, record);
    }
    pub fn bytes(&self) -> usize {
        self.records
            .values()
            .map(|r| r.as_ref().map_or(32, |r| 128 + r.name.len() * 2))
            .sum()
    }
}
#[derive(Clone)]
pub struct View {
    /// All of the base, or its first segment: every directory, and files up
    /// to the builder's limit.
    pub base: Arc<Segment>,
    /// The rest of a split base: files only, no ID in two segments.
    pub parts: Vec<Arc<Segment>>,
    /// Oldest first. Each holds the changes flushed after the previous level.
    pub deltas: Vec<Arc<Segment>>,
    pub layers: Vec<Arc<Overlay>>,
    pub roots: Vec<Root>,
    pub epoch: u64,
}
impl View {
    /// The segments that make up the base level.
    pub fn base_segments(&self) -> impl DoubleEndedIterator<Item = &Segment> {
        std::iter::once(&*self.base).chain(self.parts.iter().map(|p| &**p))
    }
    /// The base segments, then deltas oldest to newest.
    pub fn segments(&self) -> impl DoubleEndedIterator<Item = &Segment> {
        self.base_segments().chain(self.deltas.iter().map(|d| &**d))
    }
    /// Records in the base level.
    pub fn base_len(&self) -> usize {
        self.base_segments().map(Segment::len).sum()
    }
    /// The base segment holding `id`, and its slot there.
    pub(super) fn base_slot(&self, id: u64) -> Option<(&Segment, usize)> {
        self.base_segments().find_map(|s| Some((s, s.slot(id)?)))
    }
    /// The newest delta holding `id`: its slot, or `None` for a tombstone.
    fn delta_entry(&self, id: u64) -> Option<(&Segment, Option<usize>)> {
        self.deltas
            .iter()
            .rev()
            .find_map(|delta| match delta.slot(id) {
                Some(slot) => Some((&**delta, Some(slot))),
                None => holds_tombstone(delta, id).then_some((&**delta, None)),
            })
    }
    /// Whether a level newer than `segment` holds `id`, so `segment`'s copy
    /// is stale. `segment` must be one of `self.segments()`.
    pub fn shadowed(&self, id: u64, segment: &Segment) -> bool {
        self.layers.iter().any(|l| l.records.contains_key(&id))
            || self
                .deltas
                .iter()
                .rev()
                .take_while(|delta| !std::ptr::eq(&***delta, segment))
                .any(|delta| delta.slot(id).is_some() || holds_tombstone(delta, id))
    }
    pub fn record(&self, id: u64) -> Option<Record> {
        self.record_projected(id, true, true)
    }
    pub fn record_projected(&self, id: u64, size: bool, mtime: bool) -> Option<Record> {
        for layer in self.layers.iter().rev() {
            if let Some(r) = layer.records.get(&id) {
                return r.clone();
            }
        }
        if let Some((delta, slot)) = self.delta_entry(id) {
            return slot.map(|slot| delta.record_projected(slot, size, mtime));
        }
        self.base_slot(id)
            .map(|(base, slot)| base.record_projected(slot, size, mtime))
    }
    pub fn child(&self, parent: u64, name: &[u8]) -> Option<u64> {
        for layer in self.layers.iter().rev() {
            if let Some(&id) = layer.children.get(&(parent, name.to_vec()))
                && self
                    .record(id)
                    .is_some_and(|r| r.parent == parent && r.name == name)
            {
                return Some(id);
            }
        }
        for segment in self.segments().rev() {
            let Some(slot) = segment.child(parent, name) else {
                continue;
            };
            let id = segment.id(slot);
            // The lookup already matched this level's parent and name; only
            // a newer level can have changed them.
            if !self.shadowed(id, segment)
                || self
                    .record(id)
                    .is_some_and(|r| r.parent == parent && r.name == name)
            {
                return Some(id);
            }
        }
        None
    }
    pub fn root_record(&self, root: u32) -> Option<u64> {
        for layer in self.layers.iter().rev() {
            for r in layer.records.values().flatten() {
                if r.parent == 0 && r.root == root {
                    return Some(r.id);
                }
            }
        }
        self.segments().rev().find_map(|s| s.root_file(root))
    }
    pub fn resolve(&self, path: &Path) -> Option<u64> {
        let root = self
            .roots
            .iter()
            .filter(|r| path.starts_with(&r.path))
            .max_by_key(|r| r.path.components().count())?;
        let mut id = self.root_record(root.id)?;
        for part in path.strip_prefix(&root.path).ok()?.components() {
            match part {
                std::path::Component::Normal(n) => id = self.child(id, &raw_name(n))?,
                std::path::Component::CurDir => {}
                _ => return None,
            }
        }
        Some(id)
    }
    pub fn path(&self, id: u64) -> Option<PathBuf> {
        let mut id = id;
        let mut parts = Vec::<Vec<u8>>::new();
        for _ in 0..4096 {
            let changed = self.layers.iter().rev().find_map(|l| l.records.get(&id));
            let (parent, root, name) = if let Some(record) = changed {
                let r = record.as_ref()?;
                (
                    r.parent,
                    r.root,
                    std::borrow::Cow::Borrowed(r.name.as_slice()),
                )
            } else if let Some((delta, slot)) = self.delta_entry(id) {
                delta.path_part(slot?)
            } else {
                let (base, slot) = self.base_slot(id)?;
                base.path_part(slot)
            };
            if parent == 0 {
                let mut path = self.roots.iter().find(|r| r.id == root)?.path.clone();
                for part in parts.into_iter().rev() {
                    path.push(os_name(&part));
                }
                return Some(path);
            }
            parts.push(name.into_owned());
            id = parent;
        }
        None
    }
    pub fn find_native(&self, root: u32, identity: Identity) -> Option<u64> {
        if identity.key == 0 {
            return None;
        }
        for layer in self.layers.iter().rev() {
            for r in layer.records.values().flatten() {
                if r.root == root && r.identity == identity {
                    return Some(r.id);
                }
            }
        }
        self.segments()
            .rev()
            .find_map(|s| s.find_native(root, identity))
    }
    /// Enumerate a small scope by child ranges, bounded before fallback to text.
    pub fn scoped_ids(
        &self,
        path: &Path,
        limit: usize,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Vec<u64> {
        let Some(root) = self.resolve(path) else {
            return Vec::new();
        };
        let mut changes = HashMap::<u64, Option<Record>>::new();
        for layer in &self.layers {
            changes.extend(layer.records.iter().map(|(&id, r)| (id, r.clone())));
        }
        let mut children = HashMap::<u64, Vec<u64>>::new();
        for (&id, r) in &changes {
            if let Some(r) = r {
                children.entry(r.parent).or_default().push(id);
            }
        }
        let mut pending = vec![root];
        let mut result = Vec::new();
        while let Some(parent) = pending.pop() {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            let ids = self
                .segments()
                .flat_map(|s| s.child_ids(parent).filter(|id| !self.shadowed(*id, s)))
                .chain(children.get(&parent).into_iter().flatten().copied());
            for id in ids {
                result.push(id);
                if result.len() >= limit {
                    return result;
                }
                if self
                    .record_projected(id, false, false)
                    .is_some_and(|r| r.is_dir())
                {
                    pending.push(id);
                }
            }
        }
        result
    }
    /// Entries per root across the base and its deltas, excluding root
    /// records. Overlays are not counted; they flush within minutes. Costs
    /// one lookup per delta entry and deleted descendant, so call it per
    /// publication, not per query.
    pub fn root_counts(&self) -> std::collections::BTreeMap<u32, u64> {
        // The newest base-or-delta (parent, root) of `id`; `None` if deleted.
        let current = |id| match self.delta_entry(id) {
            Some((delta, slot)) => slot.map(|s| (delta.parent(s), delta.root(s))),
            None => self.base_slot(id).map(|(b, s)| (b.parent(s), b.root(s))),
        };
        let mut counts: std::collections::BTreeMap<u32, i64> = self
            .roots
            .iter()
            .map(|r| {
                let count: u64 = self.base_segments().map(|b| b.root_count(r.id)).sum();
                (r.id, count as i64)
            })
            .collect();
        let mut changed = std::collections::BTreeSet::new();
        for delta in &self.deltas {
            changed.extend((0..delta.len()).map(|slot| delta.id(slot)));
            changed.extend(delta.tombstones.iter().flatten().copied());
        }
        let mut deleted = Vec::new();
        for id in changed {
            if let Some((base, slot)) = self.base_slot(id)
                && base.parent(slot) != 0
            {
                *counts.entry(base.root(slot)).or_default() -= 1;
            }
            match current(id) {
                Some((parent, root)) if parent != 0 => *counts.entry(root).or_default() += 1,
                Some(_) => {}
                None => deleted.push(id),
            }
        }
        // Deleting a directory tombstones only the directory; its
        // descendants stay in older levels, hidden. Uncount them.
        let mut seen = std::collections::HashSet::new();
        while let Some(directory) = deleted.pop() {
            let children: Vec<u64> = self
                .segments()
                .flat_map(|s| s.child_ids(directory))
                .collect();
            for child in children {
                if seen.insert(child)
                    && let Some((parent, root)) = current(child)
                    && parent == directory
                {
                    *counts.entry(root).or_default() -= 1;
                    deleted.push(child);
                }
            }
        }
        counts
            .into_iter()
            .map(|(root, n)| (root, n.max(0) as u64))
            .collect()
    }
    /// Every directory the view holds, hidden ones (under a deleted parent)
    /// included. Reads no names, unlike [`View::records`].
    pub(super) fn directory_ids(&self) -> impl Iterator<Item = u64> + '_ {
        let newest = self.layers.iter().rev().enumerate();
        let layered = newest.flat_map(move |(newer, layer)| {
            (layer.records.iter())
                .filter(|(_, r)| r.as_ref().is_some_and(Record::is_dir))
                .map(|(&id, _)| id)
                .filter(move |id| {
                    let mut above = self.layers.iter().rev().take(newer);
                    !above.any(|l| l.records.contains_key(id))
                })
        });
        (self.segments())
            .flat_map(move |s| {
                (0..s.len())
                    .filter(|&slot| s.is_dir(slot))
                    .map(|slot| s.id(slot))
                    .filter(move |&id| !self.shadowed(id, s))
            })
            .chain(layered)
    }
    /// The records directly in the directory `parent`.
    pub(super) fn children(&self, parent: u64) -> impl Iterator<Item = Record> + '_ {
        let mut ids: Vec<u64> = (self.segments())
            .flat_map(|s| s.child_ids(parent))
            .chain((self.layers.iter()).flat_map(|l| {
                (l.records.iter())
                    .filter(move |(_, r)| r.as_ref().is_some_and(|r| r.parent == parent))
                    .map(|(&id, _)| id)
            }))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        // A level's copy is stale when a newer one moved or deleted it.
        (ids.into_iter())
            .filter_map(|id| self.record(id))
            .filter(move |r| r.parent == parent)
    }
    pub fn records(&self) -> impl Iterator<Item = Record> + '_ {
        self.records_projected(true, true)
    }
    pub fn records_projected(&self, size: bool, mtime: bool) -> impl Iterator<Item = Record> + '_ {
        let mut changed = std::collections::BTreeSet::new();
        for layer in &self.layers {
            changed.extend(layer.records.keys().copied());
        }
        for delta in &self.deltas {
            changed.extend((0..delta.len()).map(|slot| delta.id(slot)));
            changed.extend(delta.tombstones.iter().flatten().copied());
        }
        // Validated base records retain valid paths when overlays only append
        // new IDs and roots are unchanged. Avoid millions of redundant parent
        // walks and ID lookups during compaction and exhaustive streaming.
        let base_unchanged =
            self.roots == self.base.roots && changed.iter().all(|id| self.base_slot(*id).is_none());
        let mut extra = changed.into_iter().peekable();
        // Each base segment is in ID order; merge them into one.
        let mut next: Vec<_> = (self.base_segments())
            .map(|s| (s, 0..s.len()))
            .map(|(s, mut slots)| (slots.next().map(|slot| (s.id(slot), slot)), s, slots))
            .collect();
        std::iter::from_fn(move || {
            loop {
                let first = (next.iter().enumerate())
                    .filter_map(|(i, (at, ..))| at.map(|(id, slot)| (id, slot, i)))
                    .min();
                let base = first.map(|(id, ..)| id);
                let id = match (base, extra.peek().copied()) {
                    (Some(a), Some(b)) if a == b => {
                        extra.next();
                        a
                    }
                    (Some(a), Some(b)) if b < a => {
                        extra.next();
                        b
                    }
                    (Some(a), _) => a,
                    (None, Some(b)) => {
                        extra.next();
                        b
                    }
                    (None, None) => return None,
                };
                if let Some((_, slot, i)) = first.filter(|(at, ..)| *at == id) {
                    let (at, segment, slots) = &mut next[i];
                    *at = slots.next().map(|slot| (segment.id(slot), slot));
                    if base_unchanged {
                        return Some(segment.record_projected(slot, size, mtime));
                    }
                }
                if let Some(record) = self.record_projected(id, size, mtime)
                    && self.path(id).is_some()
                {
                    return Some(record);
                }
            }
        })
    }
}

fn holds_tombstone(delta: &Segment, id: u64) -> bool {
    delta
        .tombstones
        .as_ref()
        .is_some_and(|t| t.binary_search(&id).is_ok())
}

//! Immutable catalog with block-packed columns and compact ranked name search.
pub use super::path_codec::{os_name, raw_name};

mod persist;
mod spellings;

use super::{
    columns::{Column, ColumnImage},
    postings::{Postings, PostingsImage},
    storage::{Reader, Writer},
};
use crate::search::filter::{Filter, ItemMeta};
use crate::search::literal::{LiteralImage, LiteralIndex};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use spellings::{Spellings, SpellingsImage};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

// Metadata presence bits are persisted alongside the public file-kind bits.
const HAS_SIZE: u8 = 4;
const HAS_MTIME: u8 = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Identity {
    pub device: u64,
    pub key: u64,
    /// Creation time in milliseconds (on its platform's epoch), or 0 when
    /// the filesystem reports none. It only tells apart files that reuse a
    /// key, so millisecond precision suffices; nanoseconds cost about
    /// 17 more bits per entry in a segment.
    pub birth: u64,
}
impl Identity {
    /// A Windows creation FILETIME (100 ns intervals) in milliseconds.
    pub fn birth_from_filetime(filetime: u64) -> u64 {
        filetime / 10_000
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// Monotonic identity within the database; never reused after deletion.
    pub id: u64,
    /// Zero identifies the root record; all other values refer to a directory.
    pub parent: u64,
    pub root: u32,
    pub name: Vec<u8>,
    pub flags: u8,
    pub identity: Identity,
    pub size: Option<u64>,
    pub mtime: Option<i64>,
}
impl Record {
    pub const DIRECTORY: u8 = 1;
    pub const SYMLINK: u8 = 2;

    pub fn is_dir(&self) -> bool {
        self.flags & Self::DIRECTORY != 0
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Root {
    pub id: u32,
    #[serde(with = "crate::catalog::path_codec")]
    pub path: PathBuf,
    pub device: u64,
}

pub struct Segment {
    root_counts: BTreeMap<u32, u64>,
    root_files: Vec<(u32, u64)>,
    pub search: LiteralIndex,
    pub roots: Vec<Root>,
    pub sequence: u64,
    /// `Some` marks a delta segment: records changed since the base, whose
    /// parents may live in older levels, plus these sorted deleted IDs.
    pub tombstones: Option<Vec<u64>>,
    ids: Column<u64>,
    parents: Column<u64>,
    root_ids: Column<u32>,
    /// Each slot's folded dictionary name, or an ID past the dictionary for
    /// a name with no searchable form (see `spellings`).
    names: Column<u32>,
    /// Each slot's spelling of its name: 0 is the folded text itself.
    variants: Column<u32>,
    spellings: Spellings,
    devices: Column<u64>,
    native_order: Column<u32>,
    flags: Column<u32>,
    keys: Column<u64>,
    births: Column<u64>,
    sizes: Column<u64>,
    mtimes: Column<i64>,
    children: Column<u32>,
    meta_keys: Vec<String>,
    meta_postings: Postings,
}
impl Segment {
    pub fn build(
        records: impl IntoIterator<Item = Record>,
        roots: Vec<Root>,
        sequence: u64,
    ) -> Result<Self> {
        let (
            mut ids,
            mut parents,
            mut root_ids,
            mut names,
            mut flags,
            mut keys,
            mut births,
            mut sizes,
            mut mtimes,
        ) = (
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );
        let mut devices = Vec::new();
        let mut dictionary = HashMap::<Vec<u8>, u32>::new();
        let mut raw = Vec::new();
        let mut raw_offsets = vec![0u32];
        for record in records {
            ensure!(
                record.id > ids.last().copied().unwrap_or(0),
                "catalog IDs must increase"
            );
            let raw_id = if let Some(&id) = dictionary.get(&record.name) {
                id
            } else {
                let id = raw_offsets.len() as u32 - 1;
                raw.extend_from_slice(&record.name);
                ensure!(
                    raw.len() < u32::MAX as usize,
                    "raw names exceed segment size"
                );
                raw_offsets.push(raw.len() as u32);
                dictionary.insert(record.name.clone(), id);
                id
            };
            ids.push(record.id);
            parents.push(record.parent);
            root_ids.push(record.root);
            names.push(raw_id);
            flags.push(
                record.flags
                    | if record.size.is_some() { HAS_SIZE } else { 0 }
                    | if record.mtime.is_some() { HAS_MTIME } else { 0 },
            );
            devices.push(record.identity.device);
            keys.push(record.identity.key);
            births.push(record.identity.birth);
            sizes.push(record.size.unwrap_or(0));
            mtimes.push(record.mtime.unwrap_or(0));
        }
        drop(dictionary);
        ids.shrink_to_fit();
        parents.shrink_to_fit();
        root_ids.shrink_to_fit();
        names.shrink_to_fit();
        flags.shrink_to_fit();
        keys.shrink_to_fit();
        births.shrink_to_fit();
        sizes.shrink_to_fit();
        mtimes.shrink_to_fit();
        devices.shrink_to_fit();
        raw.shrink_to_fit();
        raw_offsets.shrink_to_fit();
        ensure!(ids.len() < u32::MAX as usize, "too many catalog files");
        super::storage::release_builder_memory();
        let raw_name =
            |n: u32| &raw[raw_offsets[n as usize] as usize..raw_offsets[n as usize + 1] as usize];
        // Three independent passes over the finished columns: metadata
        // postings, the two sort orders, and the name search index (the
        // longest) on this thread.
        let (meta, (children, native_order), search) = std::thread::scope(|scope| {
            let meta = scope.spawn(|| {
                metadata_postings((0..ids.len()).filter(|&i| parents[i] != 0).map(|i| {
                    (
                        i as u32,
                        os_name(raw_name(names[i])),
                        flags[i] & Record::DIRECTORY != 0,
                        (flags[i] & HAS_SIZE != 0).then_some(sizes[i]),
                        (flags[i] & HAS_MTIME != 0).then_some(mtimes[i]),
                        root_ids[i],
                    )
                }))
            });
            let orders = scope.spawn(|| {
                let mut children: Vec<u32> = (0..ids.len() as u32).collect();
                children.sort_unstable_by(|&a, &b| {
                    parents[a as usize]
                        .cmp(&parents[b as usize])
                        .then_with(|| raw_name(names[a as usize]).cmp(raw_name(names[b as usize])))
                });
                let mut native_order: Vec<u32> = (0..ids.len() as u32).collect();
                native_order.sort_unstable_by_key(|&i| {
                    (
                        root_ids[i as usize],
                        devices[i as usize],
                        keys[i as usize],
                        births[i as usize],
                    )
                });
                (children, native_order)
            });
            let search = LiteralIndex::build(names.iter().zip(&parents).map(|(&n, &parent)| {
                if parent == 0 {
                    ""
                } else {
                    std::str::from_utf8(raw_name(n)).unwrap_or("")
                }
            }));
            let join = |what| move |_| anyhow::anyhow!("{what} build panicked");
            anyhow::Ok((
                meta.join().map_err(join("metadata"))?,
                orders.join().map_err(join("sort order"))?,
                search,
            ))
        })?;
        let (meta_keys, meta_postings) = meta?;
        let search = search?;
        let (names, variants, spellings) = spell(&search, ids.len(), |i| raw_name(names[i]))?;
        drop(raw);
        drop(raw_offsets);
        let root_files = parents
            .iter()
            .enumerate()
            .filter(|(_, p)| **p == 0)
            .map(|(i, _)| (root_ids[i], ids[i]))
            .collect();
        let mut root_counts = BTreeMap::new();
        for (&r, &p) in root_ids.iter().zip(&parents) {
            if p != 0 {
                *root_counts.entry(r).or_insert(0) += 1;
            }
        }
        let ids = Column::indexed(ids);
        let parents: Column<_> = parents.into();
        let root_ids: Column<_> = root_ids.into();
        let devices: Column<_> = devices.into();
        let native_order: Column<_> = native_order.into();
        let keys: Column<_> = keys.into();
        let births: Column<_> = births.into();
        let sizes: Column<_> = sizes.into();
        let mtimes: Column<_> = mtimes.into();
        let children: Column<_> = children.into();
        super::storage::release_builder_memory();
        Ok(Self {
            root_counts,
            root_files,
            devices,
            native_order,
            search,
            roots,
            sequence,
            tombstones: None,
            ids,
            parents,
            root_ids,
            names,
            variants,
            spellings,
            flags: flags.into_iter().map(u32::from).collect::<Vec<_>>().into(),
            keys,
            births,
            sizes,
            mtimes,
            children,
            meta_keys,
            meta_postings,
        })
    }
    pub fn root_count(&self, root: u32) -> u64 {
        self.root_counts.get(&root).copied().unwrap_or(0)
    }
    pub fn len(&self) -> usize {
        self.ids.len()
    }
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
    pub fn slot(&self, id: u64) -> Option<usize> {
        self.ids.binary_search(&id).ok()
    }
    pub fn id(&self, slot: usize) -> u64 {
        self.ids.get(slot)
    }
    pub fn raw_name(&self, slot: usize) -> Cow<'_, [u8]> {
        let name = self.names.get(slot);
        let variant = self.variants.get(slot);
        let folded = (name < self.search.name_count() as u32).then(|| self.search.name_bytes(name));
        if variant == 0 {
            return folded.expect("validated folded spelling");
        }
        self.spellings.spelling(name, variant, folded.as_deref())
    }
    fn flag(&self, slot: usize) -> u8 {
        self.flags.get(slot) as u8
    }
    pub fn record(&self, slot: usize) -> Record {
        self.record_projected(slot, true, true)
    }
    pub fn record_projected(&self, slot: usize, size: bool, mtime: bool) -> Record {
        let root = self.root_ids.get(slot);
        Record {
            id: self.ids.get(slot),
            parent: self.parents.get(slot),
            root,
            name: self.raw_name(slot).into_owned(),
            flags: self.flag(slot) & (Record::DIRECTORY | Record::SYMLINK),
            identity: Identity {
                device: self.devices.get(slot),
                key: self.keys.get(slot),
                birth: self.births.get(slot),
            },
            size: (size && self.flag(slot) & HAS_SIZE != 0).then(|| self.sizes.get(slot)),
            mtime: (mtime && self.flag(slot) & HAS_MTIME != 0).then(|| self.mtimes.get(slot)),
        }
    }
    pub fn find_native(&self, root: u32, key: Identity) -> Option<u64> {
        if key.key == 0 {
            return None;
        }
        self.native_order
            .binary_search_by_key(&(root, key.device, key.key, key.birth), |i| {
                (
                    self.root_ids.get(i as usize),
                    self.devices.get(i as usize),
                    self.keys.get(i as usize),
                    self.births.get(i as usize),
                )
            })
            .ok()
            .map(|i| self.ids.get(self.native_order.get(i) as usize))
    }
    pub fn root_file(&self, root: u32) -> Option<u64> {
        self.root_files
            .iter()
            .find(|(r, _)| *r == root)
            .map(|(_, id)| *id)
    }
    pub fn size(&self, slot: usize) -> Option<u64> {
        (self.flag(slot) & HAS_SIZE != 0).then(|| self.sizes.get(slot))
    }
    pub fn mtime(&self, slot: usize) -> Option<i64> {
        (self.flag(slot) & HAS_MTIME != 0).then(|| self.mtimes.get(slot))
    }
    pub fn is_dir(&self, slot: usize) -> bool {
        self.flag(slot) & Record::DIRECTORY != 0
    }
    pub fn path_part(&self, slot: usize) -> (u64, u32, Cow<'_, [u8]>) {
        (
            self.parents.get(slot),
            self.root_ids.get(slot),
            self.raw_name(slot),
        )
    }
    pub fn parent(&self, slot: usize) -> u64 {
        self.parents.get(slot)
    }
    pub fn root(&self, slot: usize) -> u32 {
        self.root_ids.get(slot)
    }
    pub fn child_ids(&self, parent: u64) -> impl Iterator<Item = u64> + '_ {
        let lo = self
            .children
            .partition_point(|i| self.parents.get(i as usize) < parent);
        let hi = self
            .children
            .partition_point(|i| self.parents.get(i as usize) <= parent);
        (lo..hi).map(|i| self.ids.get(self.children.get(i) as usize))
    }
    pub fn child(&self, parent: u64, name: &[u8]) -> Option<usize> {
        self.children
            .binary_search_by(|i| {
                self.parents
                    .get(i as usize)
                    .cmp(&parent)
                    .then_with(|| self.raw_name(i as usize).as_ref().cmp(name))
            })
            .ok()
            .map(|i| self.children.get(i) as usize)
    }
    pub fn matches(&self, slot: usize, filters: &[Filter]) -> bool {
        if filters.is_empty() {
            return true;
        }
        let native = os_name(&self.raw_name(slot));
        let name = native.to_string_lossy();
        filters.iter().all(|f| {
            f.matches(&ItemMeta {
                name: &name,
                is_dir: self.flag(slot) & Record::DIRECTORY != 0,
                size: if matches!(f, Filter::Size(_)) && self.flag(slot) & HAS_SIZE != 0 {
                    Some(self.sizes.get(slot))
                } else {
                    None
                },
                mtime: if matches!(f, Filter::Modified(_)) && self.flag(slot) & HAS_MTIME != 0 {
                    Some(self.mtimes.get(slot))
                } else {
                    None
                },
            })
        })
    }
    /// Compressed coarse index candidates; exact metadata predicates verify edges.
    pub fn filter_candidates(&self, filters: &[Filter], limit: usize) -> Option<Vec<u32>> {
        let mut best: Option<(usize, Vec<usize>)> = None;
        for filter in filters {
            if matches!(filter, Filter::Tag(_)) {
                continue;
            }
            let keys: Vec<_> = self
                .meta_keys
                .iter()
                .enumerate()
                .filter_map(|(i, k)| coarse_matches(k, filter).then_some(i))
                .collect();
            let bound = keys
                .iter()
                .map(|&i| self.meta_postings.cardinality_bound(i))
                .sum::<usize>();
            if best.as_ref().is_none_or(|(n, _)| bound < *n) {
                best = Some((bound, keys));
            }
        }
        best.filter(|(bound, _)| *bound < limit).map(|(_, keys)| {
            keys.into_iter()
                .flat_map(|i| self.meta_postings.get(i as u32))
                .collect()
        })
    }

    /// Complete coarse candidates, intersected across metadata predicates.
    /// Unlike interactive retrieval, this never discards a large posting list.
    pub(crate) fn exhaustive_candidates(
        &self,
        filters: &[Filter],
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Option<crate::search::candidates::Candidates>> {
        use crate::search::candidates::Candidates;
        use std::sync::atomic::Ordering;
        let mut lists = Vec::new();
        for filter in filters {
            ensure!(!cancel.load(Ordering::Relaxed), "stream cancelled");
            // Historical extension keys use Unicode lowercasing, while exact
            // predicates use ASCII lowercasing. Verify non-ASCII extensions
            // directly so old on-disk keys cannot exclude a valid match.
            if matches!(filter, Filter::Tag(_))
                || matches!(filter, Filter::Ext(ext) if !ext.is_ascii())
            {
                continue;
            }
            let mut keys = Vec::new();
            for (i, key) in self.meta_keys.iter().enumerate() {
                if i % 4096 == 0 {
                    ensure!(!cancel.load(Ordering::Relaxed), "stream cancelled");
                }
                if coarse_matches(key, filter) {
                    keys.push(i);
                }
            }
            let bound: usize = keys
                .iter()
                .map(|&i| self.meta_postings.cardinality_bound(i))
                .sum();
            lists.push((bound, keys));
        }
        lists.sort_unstable_by_key(|(bound, _)| *bound);
        let mut result: Option<Candidates> = None;
        for (_, keys) in lists {
            let mut next = Candidates::empty(self.len());
            for key in keys {
                for (i, slot) in self.meta_postings.get(key as u32).enumerate() {
                    if i % 4096 == 0 {
                        ensure!(!cancel.load(Ordering::Relaxed), "stream cancelled");
                    }
                    next.insert(slot as usize);
                }
            }
            if let Some(current) = &mut result {
                current.intersect(&next);
            } else {
                result = Some(next);
            }
            if result.as_ref().is_some_and(|set| set.count() == 0) {
                break;
            }
        }
        Ok(result)
    }

    /// Reject numeric bucket-edge false positives without decoding a filename.
    pub(crate) fn matches_numeric(&self, slot: usize, filters: &[Filter]) -> bool {
        filters.iter().all(|filter| match filter {
            Filter::Size(bound) => self.size(slot).is_some_and(|n| bound.matches(n)),
            Filter::Modified(bound) => self.mtime(slot).is_some_and(|n| bound.matches(n)),
            _ => true,
        })
    }

    #[cfg(feature = "index-v2-lab")]
    pub fn metadata_postings_equal(&self, other: &Self) -> bool {
        self.meta_keys == other.meta_keys
            && (0..self.meta_keys.len()).all(|id| {
                self.meta_postings
                    .get(id as u32)
                    .eq(other.meta_postings.get(id as u32))
            })
    }
}
/// Each slot's name ID and spelling variant, and the spellings to store:
/// the folded dictionary text needs no copy, so only spellings that differ
/// from it (and names with no folded form) are kept. Variant numbers follow
/// byte order within a name, so a rebuild is deterministic.
fn spell<'a>(
    search: &LiteralIndex,
    len: usize,
    raw: impl Fn(usize) -> &'a [u8],
) -> Result<(Column<u32>, Column<u32>, Spellings)> {
    let count = u32::try_from(search.name_count())?;
    let mut names = vec![u32::MAX; len];
    for name in 0..count {
        for slot in search.files(name) {
            names[slot as usize] = name;
        }
    }
    let mut variants: HashMap<(u32, &[u8]), u32> = HashMap::new();
    let mut opaque: HashMap<&[u8], u32> = HashMap::new();
    for (slot, name) in names.iter_mut().enumerate() {
        let bytes = raw(slot);
        if *name == u32::MAX {
            let next = count
                .checked_add(u32::try_from(opaque.len())?)
                .filter(|&id| id < u32::MAX)
                .ok_or_else(|| anyhow::anyhow!("too many unsearchable names"))?;
            *name = *opaque.entry(bytes).or_insert(next);
        } else if bytes != search.name_bytes(*name).as_ref() {
            variants.insert((*name, bytes), 0);
        }
    }
    let mut keys: Vec<(u32, &[u8])> = variants.keys().copied().collect();
    keys.sort_unstable();
    let mut entries = Vec::with_capacity(keys.len() + opaque.len());
    let mut previous = None;
    let mut k = 0;
    for (name, bytes) in keys {
        k = if previous == Some(name) { k + 1 } else { 1 };
        previous = Some(name);
        variants.insert((name, bytes), k);
        entries.push((
            name,
            spellings::encode(bytes, Some(search.name_bytes(name).as_ref())),
        ));
    }
    let mut opaque: Vec<(u32, &[u8])> = opaque.into_iter().map(|(b, id)| (id, b)).collect();
    opaque.sort_unstable();
    entries.extend(
        opaque
            .into_iter()
            .map(|(id, bytes)| (id, spellings::encode(bytes, None))),
    );
    let slot_variants: Vec<u32> = names
        .iter()
        .enumerate()
        .map(|(slot, &name)| {
            if name >= count {
                1
            } else {
                variants.get(&(name, raw(slot))).copied().unwrap_or(0)
            }
        })
        .collect();
    Ok((
        names.into(),
        slot_variants.into(),
        Spellings::build(entries)?,
    ))
}
/// Coarse filter postings (`meta_keys` per entry, ordinals ascending) and
/// their sorted keys.
fn metadata_postings(
    entries: impl Iterator<Item = (u32, std::ffi::OsString, bool, Option<u64>, Option<i64>, u32)>,
) -> Result<(Vec<String>, Postings)> {
    let mut metadata = HashMap::<String, Vec<u32>>::new();
    for (ordinal, name, dir, size, mtime, root) in entries {
        for key in meta_keys(&name.to_string_lossy(), dir, size, mtime, root) {
            // Few distinct keys, probed once per entry each: look up before
            // allocating an owned key.
            match metadata.get_mut(key.as_str()) {
                Some(list) => list.push(ordinal),
                None => {
                    metadata.insert(key, vec![ordinal]);
                }
            }
        }
    }
    let mut metadata: Vec<_> = metadata.into_iter().collect();
    metadata.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
    let (keys, lists): (Vec<_>, Vec<_>) = metadata.into_iter().unzip();
    Ok((keys, Postings::build_runs(lists)?))
}
fn meta_keys(
    name: &str,
    dir: bool,
    size: Option<u64>,
    mtime: Option<i64>,
    root: u32,
) -> Vec<String> {
    let mut keys = vec![
        format!("r:{root}"),
        format!("k:{:?}", crate::listing::FileKind::of(name, dir)),
    ];
    if let Some(ext) = Path::new(name).extension() {
        keys.push(format!("e:{}", ext.to_string_lossy().to_lowercase()));
    }
    if let Some(n) = size {
        keys.push(format!(
            "s:{}",
            if n == 0 { 0 } else { 64 - n.leading_zeros() }
        ));
    }
    if let Some(n) = mtime {
        keys.push(format!("m:{}", n.div_euclid(86400)));
    }
    keys
}
fn coarse_matches(key: &str, filter: &Filter) -> bool {
    match filter {
        Filter::Ext(ext) => key.strip_prefix("e:") == Some(ext.as_str()),
        Filter::Kind(kind) => key == format!("k:{kind:?}"),
        Filter::Size(bound) => key
            .strip_prefix("s:")
            .and_then(|n| n.parse::<u32>().ok())
            .is_some_and(|b| {
                let lo = if b == 0 { 0 } else { 1u64 << (b - 1) };
                let hi = if b >= 64 { u64::MAX } else { (1u64 << b) - 1 };
                overlaps(*bound, lo, hi)
            }),
        Filter::Modified(bound) => key
            .strip_prefix("m:")
            .and_then(|n| n.parse::<i64>().ok())
            .is_some_and(|day| {
                overlaps(
                    *bound,
                    day.saturating_mul(86400),
                    day.saturating_mul(86400).saturating_add(86399),
                )
            }),
        Filter::Tag(_) => false,
    }
}
fn overlaps<T: PartialOrd + Copy>(bound: crate::search::filter::Bound<T>, lo: T, hi: T) -> bool {
    use crate::search::filter::Bound::*;
    match bound {
        Lt(n) => lo < n,
        Le(n) => lo <= n,
        Gt(n) => hi > n,
        Ge(n) => hi >= n,
        Eq(n) => lo <= n && hi >= n,
        Range(a, b) => hi >= a && lo <= b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spelled_names_roundtrip_native_bytes() {
        let records: Vec<_> = (1..=5000)
            .map(|id| {
                let mut name =
                    format!("shared-École-Straße-東京-XMLHttpRequest-{id:06}.txt").into_bytes();
                if id % 7 == 0 {
                    name.push(255);
                }
                Record {
                    id,
                    parent: if id == 1 { 0 } else { 1 },
                    root: 1,
                    name,
                    flags: u8::from(id == 1),
                    identity: Identity::default(),
                    size: Some(id),
                    mtime: Some(-1),
                }
            })
            .collect();
        let segment = Segment::build(
            records.clone(),
            vec![Root {
                id: 1,
                path: "/fixture".into(),
                device: 0,
            }],
            0,
        )
        .unwrap();
        // Every name here is capitalized, invalid UTF-8 or the root: each
        // stores one spelling beside its folded dictionary entry.
        assert_eq!(segment.spellings.names().len(), 5000);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("compressed");
        segment.save(&path).unwrap();
        let mapped = unsafe { Segment::open(&path).unwrap() };
        for (slot, record) in records.iter().enumerate() {
            assert_eq!(&mapped.record(slot), record);
            assert_eq!(mapped.child(record.parent, &record.name), Some(slot));
        }
        for query in ["é", "STRASSE", "東京", "http", "txt", "000007", "missing"] {
            assert_eq!(
                mapped.search.search(query, 202),
                segment.search.oracle(query, 202)
            );
        }
    }

    /// Postings, boundaries and spellings are derived again at load. The
    /// derived index must equal the built one, including boundaries that
    /// only one spelling of a folded name contributes (`fooBar` makes `bar`
    /// a boundary match of `foobar`).
    #[test]
    fn loaded_index_matches_the_build_across_spellings() {
        let names: [&[u8]; 14] = [
            b"foobar.txt",
            b"fooBar.txt",
            b"FOOBAR.TXT",
            b"readme.md",
            b"README.md",
            "École".as_bytes(),
            "E\u{301}cole".as_bytes(),
            "Straße".as_bytes(),
            b"STRASSE",
            b"bad\xffname",
            b"bad\xffname",
            b"lower-only",
            b"lower-only",
            b"x",
        ];
        let records: Vec<_> = std::iter::once(Record {
            id: 1,
            parent: 0,
            root: 1,
            name: b"/fixture".to_vec(),
            flags: Record::DIRECTORY,
            identity: Identity::default(),
            size: None,
            mtime: None,
        })
        .chain(names.iter().enumerate().map(|(i, name)| Record {
            id: i as u64 + 2,
            parent: 1,
            root: 1,
            name: name.to_vec(),
            flags: 0,
            identity: Identity {
                device: 1,
                key: 100 + i as u64,
                birth: 1,
            },
            size: Some(i as u64),
            mtime: Some(i as i64),
        }))
        .collect();
        let built = Segment::build(
            records.clone(),
            vec![Root {
                id: 1,
                path: "/fixture".into(),
                device: 1,
            }],
            3,
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("segment.fx2");
        built.save(&path).unwrap();
        let loaded = unsafe { Segment::open(&path) }.unwrap();
        for (slot, record) in records.iter().enumerate() {
            assert_eq!(loaded.record(slot), *record);
            let child = loaded.child(record.parent, &record.name).unwrap();
            assert_eq!(loaded.raw_name(child), record.name.as_slice());
        }
        assert_eq!(loaded.search.name_count(), built.search.name_count());
        for name in 0..built.search.name_count() as u32 {
            assert_eq!(loaded.search.name(name), built.search.name(name));
            assert!(loaded.search.files(name).eq(built.search.files(name)));
        }
        for query in [
            "bar", "foo", "foobar", "me", "read", "ecole", "école", "strasse", "ss", "name", "x",
            "o", "only", "lower", "-", ".",
        ] {
            assert_eq!(
                loaded.search.search(query, 100),
                built.search.oracle(query, 100)
            );
            assert_eq!(
                loaded.search.search(query, 100),
                built.search.search(query, 100)
            );
        }
        // `bar` is a boundary match only because of the `fooBar` spelling.
        let bar = loaded.search.search("bar", 100);
        assert!(
            bar.iter()
                .any(|(tier, _)| *tier == crate::search::literal::Tier::Boundary)
        );
        // Lowercase names need no stored spelling.
        let lower = records
            .iter()
            .position(|r| r.name == b"lower-only")
            .unwrap();
        assert_eq!(loaded.variants.get(lower), 0);
    }

    fn fixture() -> Segment {
        let records = (1..=3).map(|id| Record {
            id,
            parent: if id == 1 { 0 } else { 1 },
            root: 1,
            name: format!("file-{id}").into_bytes(),
            flags: u8::from(id == 1),
            identity: Identity {
                key: id,
                ..Default::default()
            },
            size: None,
            mtime: None,
        });
        Segment::build(
            records,
            vec![Root {
                id: 1,
                path: "/fixture".into(),
                device: 0,
            }],
            0,
        )
        .unwrap()
    }

    fn rejected_after_save(segment: Segment) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("invalid.fx2");
        segment.save(&path).unwrap();
        drop(segment);
        // A valid checksum cannot compensate for invalid lookup structures.
        assert!(unsafe { Segment::open(&path) }.is_err());
    }

    #[test]
    fn rejects_duplicate_and_unsorted_lookup_ordinals() {
        let mut segment = fixture();
        segment.children = vec![0, 0, 2].into();
        rejected_after_save(segment);
        let mut segment = fixture();
        segment.children = vec![0, 2, 1].into();
        rejected_after_save(segment);
        let mut segment = fixture();
        segment.native_order = vec![0, 2, 1].into();
        rejected_after_save(segment);
    }

    #[test]
    fn rejects_incomplete_root_lookup() {
        let mut segment = fixture();
        segment.root_files.clear();
        rejected_after_save(segment);
    }

    #[test]
    fn roundtrip_preserves_large_ids_native_identity_and_signed_dates() {
        let records: Vec<_> = (0..520u64)
            .map(|i| Record {
                id: (1 << 40) + i * 3,
                parent: if i == 0 { 0 } else { 1 << 40 },
                root: 1,
                name: format!("File-{i}-Straße.txt").into_bytes(),
                flags: u8::from(i == 0),
                identity: Identity {
                    device: 99,
                    key: u64::MAX - i,
                    birth: (1 << 63) + i,
                },
                size: Some(u64::MAX - i),
                mtime: Some(i64::MIN + i as i64),
            })
            .collect();
        let segment = Segment::build(
            records.clone(),
            vec![Root {
                id: 1,
                path: "/fixture".into(),
                device: 99,
            }],
            7,
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("segment.fx2");
        segment.save(&path).unwrap();
        assert_eq!(&std::fs::read(&path).unwrap()[..8], b"FXSEG005");
        let reopened = unsafe { Segment::open(&path) }.unwrap();
        for (slot, record) in records.iter().enumerate() {
            assert_eq!(&reopened.record(slot), record);
            assert_eq!(reopened.find_native(1, record.identity), Some(record.id));
        }
        for query in ["f", "strasse", "txt", "-51", "missing"] {
            assert_eq!(
                segment.search.search(query, 202),
                reopened.search.search(query, 202)
            );
        }
    }
}

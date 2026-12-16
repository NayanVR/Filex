//! Ranked unique-name search. Compact gram blocks select candidates; text
//! verification preserves exact structural tiers.
use super::blocks::BlockIndex;
use super::wavelet::{RankBits, WaveletMatrix};
use crate::catalog::columns::Column;
use crate::catalog::pool::BytePool;
use crate::catalog::storage::{Packed, Reader, Writer};
use crate::catalog::{
    normalize::{boundaries, nfc_fold},
    postings::Postings,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::{cmp::Ordering, collections::HashMap, ops::Range};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Tier {
    Exact,
    Prefix,
    Boundary,
    Substring,
    Fuzzy,
}

/// Name rank is (folded byte length, folded lexical order). Occurrence-level
/// priors belong to the catalog/posting merge, not this names-only laboratory.
pub struct LiteralIndex {
    postings: Postings,
    text: BytePool,
    offsets: Column<u32>,
    substrings: BlockIndex,
    starts: BlockIndex,
    sorted: Packed<u32>,
    fuzzy: super::fuzzy::FuzzyIndex,
    prefix_docs: WaveletMatrix,
    // Original-name boundaries survive normalization and deduplication.
    boundaries: RankBits,
}

/// Inputs smaller than this fold on one thread: spawning costs more than
/// it saves on a delta-sized segment.
const PARALLEL_FOLD_MIN: usize = 64 * 1024;
const MAX_FOLD_THREADS: usize = 4;

/// Each distinct folded name in `names` (ordinals from `first`) with the
/// folded byte positions of its original spellings' boundaries, unique in
/// first-seen order, and its ascending file ordinals.
type Folded = HashMap<String, (Vec<usize>, Vec<u32>)>;
fn fold_names(names: &[&str], first: usize) -> Result<Folded> {
    let mut dictionary = Folded::new();
    for (i, name) in names.iter().enumerate() {
        let file = first + i;
        ensure!(
            !name.contains('\0'),
            "NUL is reserved as the name separator"
        );
        let folded = nfc_fold(name);
        if folded.is_empty() {
            continue;
        }
        ensure!(file < u32::MAX as usize, "file count exceeds ordinal range");
        let (positions, postings) = dictionary.entry(folded).or_default();
        postings.push(file as u32);
        folded_boundaries(name, positions);
    }
    Ok(dictionary)
}

/// Adds the folded-text byte positions of `name`'s boundaries to
/// `positions`, skipping ones already present. `name` is an original
/// spelling; its boundaries (camel case included) are mapped through
/// folding, which can change byte lengths.
pub(crate) fn folded_boundaries(name: &str, positions: &mut Vec<usize>) {
    // ASCII folding keeps byte offsets, so only a prefix reaching past
    // the first non-ASCII byte pays for folding.
    let ascii = name
        .bytes()
        .position(|b| !b.is_ascii())
        .unwrap_or(name.len());
    for boundary in boundaries(name) {
        let position = if boundary <= ascii {
            boundary
        } else {
            nfc_fold(&name[..boundary]).len()
        };
        if !positions.contains(&position) {
            positions.push(position);
        }
    }
}

/// Unique folded names in rank order — (byte length, bytes) — as
/// NUL-terminated text with `len + 1` offsets, and `sorted`: the rank IDs
/// in plain lexicographic order.
pub(crate) struct Dictionary {
    pub text: Vec<u8>,
    pub offsets: Vec<u32>,
    pub sorted: Vec<u32>,
}
impl Dictionary {
    pub fn len(&self) -> usize {
        self.offsets.len() - 1
    }
    pub fn name(&self, id: u32) -> &str {
        std::str::from_utf8(name(&self.text, &self.offsets, id)).expect("validated UTF-8")
    }
    /// Rank order from the lexicographic order the dictionary is stored
    /// in: a stable sort by byte length.
    fn from_lexicographic(names: crate::catalog::strings::Strings) -> Result<Self> {
        let count = names.len();
        ensure!(count < u32::MAX as usize, "too many names");
        let mut text = Vec::with_capacity(names.text.len() + count);
        let mut offsets = Vec::with_capacity(count + 1);
        let longest = (0..count).map(|i| names.get(i).len()).max().unwrap_or(0);
        let mut starts = vec![0u32; longest + 2];
        for i in 0..count {
            let name = names.get(i);
            ensure!(
                !name.is_empty() && !name.contains(&0) && std::str::from_utf8(name).is_ok(),
                "invalid dictionary name"
            );
            starts[name.len() + 1] += 1;
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut order = vec![0u32; count];
        let mut sorted = vec![0u32; count];
        for (lexical, slot) in sorted.iter_mut().enumerate() {
            let rank = &mut starts[names.get(lexical).len()];
            order[*rank as usize] = lexical as u32;
            *slot = *rank;
            *rank += 1;
        }
        for lexical in order {
            offsets.push(text.len() as u32);
            text.extend_from_slice(names.get(lexical as usize));
            text.push(0);
        }
        offsets.push(text.len() as u32);
        Ok(Self {
            text,
            offsets,
            sorted,
        })
    }
}

impl LiteralIndex {
    /// Only the fuzzy postings stay mapped; everything else is derived at
    /// load and owned.
    pub(crate) fn remap(&mut self, reader: &Reader) -> Result<()> {
        self.fuzzy.remap(reader)
    }

    pub fn build<'a>(names: impl IntoIterator<Item = &'a str>) -> Result<Self> {
        let names: Vec<&str> = names.into_iter().collect();
        let threads = if names.len() < PARALLEL_FOLD_MIN {
            1
        } else {
            std::thread::available_parallelism().map_or(1, |n| n.get().min(MAX_FOLD_THREADS))
        };
        Self::build_folding_on(&names, threads)
    }

    /// Folding is the costliest per-name step, so large inputs fold in
    /// contiguous ordinal chunks on `threads` threads. Merging the chunks in
    /// order keeps every posting list ascending, as one pass would, so the
    /// index is the same for any thread count.
    fn build_folding_on(names: &[&str], threads: usize) -> Result<Self> {
        let chunk = names.len().div_ceil(threads).max(1);
        let parts = std::thread::scope(|scope| {
            let handles: Vec<_> = names
                .chunks(chunk)
                .enumerate()
                .map(|(k, part)| scope.spawn(move || fold_names(part, k * chunk)))
                .collect();
            handles
                .into_iter()
                .map(|h| {
                    h.join()
                        .map_err(|_| anyhow::anyhow!("name folding panicked"))?
                })
                .collect::<Result<Vec<_>>>()
        })?;
        let mut parts = parts.into_iter();
        let mut dictionary = parts.next().unwrap_or_default();
        for part in parts {
            for (folded, (positions, files)) in part {
                match dictionary.entry(folded) {
                    std::collections::hash_map::Entry::Occupied(entry) => {
                        let (known, list) = entry.into_mut();
                        for position in positions {
                            if !known.contains(&position) {
                                known.push(position);
                            }
                        }
                        list.extend(files);
                    }
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert((positions, files));
                    }
                }
            }
        }
        let mut names: Vec<_> = dictionary.into_iter().collect();
        names.sort_unstable_by(|(a, _), (b, _)| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
        for (_, (positions, _)) in &mut names {
            positions.sort_unstable();
        }
        let lists: Vec<Vec<u32>> = names
            .iter_mut()
            .map(|(_, (_, list))| std::mem::take(list))
            .collect();
        // Positions are already unique (deduplicated on insert) and sorted.
        let names: Vec<(String, Vec<usize>)> = names
            .into_iter()
            .map(|(name, (positions, _))| (name, positions))
            .collect();
        // The fuzzy dictionary reads only the sorted names, so it builds on
        // its own thread while this one lays out the text and its indexes.
        std::thread::scope(|scope| {
            let fuzzy = scope.spawn(|| {
                super::fuzzy::FuzzyIndex::build(names.iter().enumerate().map(
                    |(id, (name, positions))| (id as u32, name.as_str(), positions.as_slice()),
                ))
            });
            Self::build_text(&names, lists, fuzzy)
        })
    }

    /// Everything but the fuzzy dictionary, which `fuzzy` is building, from
    /// names sorted by (length, bytes) with their unique, sorted boundary
    /// positions.
    fn build_text(
        names: &[(String, Vec<usize>)],
        lists: Vec<Vec<u32>>,
        fuzzy: std::thread::ScopedJoinHandle<'_, Result<super::fuzzy::FuzzyIndex>>,
    ) -> Result<Self> {
        let bytes = names
            .iter()
            .try_fold(0usize, |sum, (name, _)| sum.checked_add(name.len() + 1))
            .ok_or_else(|| anyhow::anyhow!("name text size overflow"))?;
        ensure!(
            bytes <= u32::MAX as usize,
            "name text exceeds packed offset range"
        );
        let mut text = Vec::with_capacity(bytes);
        let mut offsets = Vec::with_capacity(names.len() + 1);
        let mut boundary_positions = Vec::new();
        let postings = Postings::build(lists)?;
        for (name, positions) in names {
            offsets.push(text.len() as u32);
            boundary_positions.extend(
                positions
                    .iter()
                    .filter(|p| **p < name.len())
                    .map(|p| (text.len() + p) as u32),
            );
            text.extend_from_slice(name.as_bytes());
            text.push(0);
        }
        offsets.push(text.len() as u32);
        let mut sorted: Vec<_> = (0..offsets.len() as u32 - 1).collect();
        sorted.sort_unstable_by(|&a, &b| name(&text, &offsets, a).cmp(name(&text, &offsets, b)));
        let fuzzy = fuzzy
            .join()
            .map_err(|_| anyhow::anyhow!("fuzzy index build panicked"))??;
        Self::from_parts(
            Dictionary {
                text,
                offsets,
                sorted,
            },
            |_| Ok((postings, boundary_positions)),
            fuzzy,
        )
    }

    /// The derived search structures over `dictionary`. `parts` supplies
    /// the name postings and the absolute text positions of original-name
    /// boundaries (ascending, unique); it runs while the signatures that
    /// need only the dictionary are built on other threads. The build and
    /// the loader both come here, so an index derived at load is the one
    /// the builder would have kept.
    pub(crate) fn from_parts(
        dictionary: Dictionary,
        parts: impl FnOnce(&Dictionary) -> Result<(Postings, Vec<u32>)>,
        fuzzy: super::fuzzy::FuzzyIndex,
    ) -> Result<Self> {
        let count = dictionary.len();
        ensure!(
            dictionary.sorted.len() == count,
            "dictionary dimensions differ"
        );
        fuzzy.validate(count)?;
        let (text, offsets) = (&dictionary.text, &dictionary.offsets);
        let names = || {
            (0..count as u32).map(|id| std::str::from_utf8(name(text, offsets, id)).unwrap_or(""))
        };
        let (postings, boundaries, substrings, starts, prefix_docs) =
            std::thread::scope(|scope| {
                let panicked = |_| anyhow::anyhow!("signature build panicked");
                let substrings = scope.spawn(|| BlockIndex::build(names(), 64, 4096));
                let prefix_docs = scope.spawn(|| WaveletMatrix::new(dictionary.sorted.clone()));
                let (postings, boundary_positions) = parts(&dictionary)?;
                ensure!(postings.len() == count, "dictionary dimensions differ");
                let mut marked = boundary_positions.iter().copied().peekable();
                let boundaries =
                    RankBits::new((0..text.len() as u32).map(|p| marked.next_if_eq(&p).is_some()));
                ensure!(marked.next().is_none(), "unordered boundary positions");
                drop(boundary_positions);
                let starts = BlockIndex::build_starts(names(), 64, 1024, |id, p| {
                    let offset = offsets[id] as usize + p;
                    boundaries.rank1(offset + 1) != boundaries.rank1(offset)
                });
                anyhow::Ok((
                    postings,
                    boundaries,
                    substrings.join().map_err(panicked)?,
                    starts,
                    prefix_docs.join().map_err(panicked)?,
                ))
            })?;
        let Dictionary {
            text,
            offsets,
            sorted,
        } = dictionary;
        Ok(Self {
            postings,
            text: BytePool::plain(text),
            offsets: offsets.into(),
            substrings,
            starts,
            fuzzy,
            sorted: sorted.into(),
            prefix_docs,
            boundaries,
        })
    }
    fn name_range(&self, id: u32) -> Range<usize> {
        self.offsets.get(id as usize) as usize..self.offsets.get(id as usize + 1) as usize - 1
    }
    pub fn name(&self, id: u32) -> Cow<'_, str> {
        match self.text.read(self.name_range(id)) {
            Cow::Borrowed(bytes) => {
                Cow::Borrowed(std::str::from_utf8(bytes).expect("validated UTF-8"))
            }
            Cow::Owned(bytes) => Cow::Owned(String::from_utf8(bytes).expect("validated UTF-8")),
        }
    }
    /// A name's folded bytes, borrowed from the decoded dictionary.
    pub fn name_bytes(&self, id: u32) -> Cow<'_, [u8]> {
        self.text.read(self.name_range(id))
    }
    /// A copy of the dictionary this index was derived from.
    #[cfg(test)]
    pub(crate) fn dictionary(&self) -> Dictionary {
        Dictionary {
            text: self.text.as_slice().to_vec(),
            offsets: self.offsets.iter().collect(),
            sorted: self.sorted.to_vec(),
        }
    }
    pub fn files(&self, name: u32) -> impl Iterator<Item = u32> + '_ {
        self.postings.get(name)
    }
    pub fn search_files(&self, query: &str, limit: usize) -> Vec<(Tier, u32, u32)> {
        self.search(query, limit)
            .into_iter()
            .flat_map(|(tier, name)| self.files(name).map(move |file| (tier, name, file)))
            .take(limit)
            .collect()
    }
    pub fn name_count(&self) -> usize {
        self.offsets.len() - 1
    }
    /// Substring-only rank oracle comparison, independent of match tiers.
    pub fn substring(&self, query: &str, limit: usize) -> Vec<u32> {
        let query = nfc_fold(query);
        if query.is_empty() || query.contains('\0') || limit == 0 {
            return Vec::new();
        }
        let mut found = Vec::new();
        self.substrings.visit(query.as_bytes(), |id| {
            if self.name(id as u32).contains(&query) {
                found.push(id as u32);
            }
            found.len() < limit
        });
        found
    }
    /// Enumerate complete literal postings with cancellation, without rank or
    /// result limits. Coarse signatures are always verified against name bytes.
    pub(crate) fn exhaustive_candidates(
        &self,
        query: &str,
        files: usize,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> anyhow::Result<super::candidates::Candidates> {
        use std::sync::atomic::Ordering;
        let query = nfc_fold(query);
        let mut found = super::candidates::Candidates::empty(files);
        anyhow::ensure!(!cancel.load(Ordering::Relaxed), "stream cancelled");
        if query.is_empty() || query.contains('\0') {
            return Ok(found);
        }
        let finder = memchr::memmem::Finder::new(query.as_bytes());
        let mut cursor = self.text.cursor();
        let mut visit = |id: usize| {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            if finder
                .find(cursor.read(self.name_range(id as u32)))
                .is_some()
            {
                for (n, slot) in self.files(id as u32).enumerate() {
                    if n % 4096 == 0 && cancel.load(Ordering::Relaxed) {
                        return false;
                    }
                    found.insert(slot as usize);
                }
            }
            true
        };
        self.substrings.visit(query.as_bytes(), &mut visit);
        anyhow::ensure!(!cancel.load(Ordering::Relaxed), "stream cancelled");
        Ok(found)
    }

    /// Planning estimate only: signatures can overestimate matching names.
    pub fn estimate(&self, folded: &[u8]) -> usize {
        self.substrings.estimate(folded)
    }
    #[cfg(feature = "index-v2-lab")]
    pub fn boundary_blocks(&self, group: usize, buckets: usize) -> BlockIndex {
        BlockIndex::build_starts(
            (0..self.name_count() as u32).map(|id| self.name(id)),
            group,
            buckets,
            |id, p| {
                let offset = self.offsets.get(id) as usize + p;
                self.boundaries.rank1(offset + 1) != self.boundaries.rank1(offset)
            },
        )
    }
    pub fn search(&self, query: &str, limit: usize) -> Vec<(Tier, u32)> {
        self.search_blocks(&self.substrings, &self.starts, query, limit)
    }
    /// Exact tier/rank retrieval through a conservative block accelerator.
    /// Takes the blocks explicitly so the lab can try other block sizes.
    pub fn search_blocks(
        &self,
        blocks: &BlockIndex,
        starts: &BlockIndex,
        query: &str,
        limit: usize,
    ) -> Vec<(Tier, u32)> {
        let query = nfc_fold(query);
        if query.is_empty() || query.contains('\0') || limit == 0 {
            return Vec::new();
        }
        let needle = query.as_bytes();
        let mut cursor = self.text.cursor();
        let lower = self
            .sorted
            .partition_point(|&id| cursor.read(self.name_range(id)) < needle);
        let upper = self.sorted.partition_point(|&id| {
            prefix_cmp(cursor.read(self.name_range(id)), needle) != Ordering::Greater
        });
        let mut found = Vec::with_capacity(limit.min(self.name_count()));
        if let Some(&id) = self.sorted.get(lower)
            && cursor.read(self.name_range(id)) == needle
        {
            found.push((Tier::Exact, id));
        }
        self.merge(
            &mut found,
            Tier::Prefix,
            self.prefix_docs.top_k(lower..upper, limit),
            limit,
        );
        if found.len() == limit {
            return found;
        }
        let finder = memchr::memmem::Finder::new(needle);
        starts.visit_intersection(blocks, needle, |id| {
            let text = cursor.read(self.name_range(id as u32));
            if text.starts_with(needle) {
                return true;
            }
            let mut from = 0;
            while let Some(p) = finder.find(&text[from..]) {
                let at = from + p;
                let offset = self.offsets.get(id) as usize + at;
                if self.boundaries.rank1(offset + 1) != self.boundaries.rank1(offset) {
                    found.push((Tier::Boundary, id as u32));
                    return found.len() < limit;
                }
                from = at + 1;
            }
            true
        });
        if found.len() == limit {
            return found;
        }
        let seen: std::collections::HashSet<_> = found.iter().map(|(_, id)| *id).collect();
        blocks.visit(needle, |id| {
            if !seen.contains(&(id as u32))
                && finder
                    .find(cursor.read(self.name_range(id as u32)))
                    .is_some()
            {
                found.push((Tier::Substring, id as u32));
            }
            found.len() < limit
        });
        found
    }
    fn merge(&self, found: &mut Vec<(Tier, u32)>, tier: Tier, ids: Vec<u32>, limit: usize) {
        // Each retrieval tier already contains distinct IDs. Avoid quadratic
        // duplicate checks when pagination requests thousands of names.
        let seen: std::collections::HashSet<_> = found.iter().map(|(_, id)| *id).collect();
        for id in ids {
            if found.len() == limit {
                break;
            }
            if !seen.contains(&id) {
                found.push((tier, id));
            }
        }
    }
    /// Exhaustive, test-only oracle; never called by interactive retrieval.
    #[cfg(any(test, feature = "index-v2-lab"))]
    pub fn oracle(&self, query: &str, limit: usize) -> Vec<(Tier, u32)> {
        let query = nfc_fold(query);
        if query.is_empty() || query.contains('\0') {
            return Vec::new();
        }
        let mut matches = Vec::new();
        for id in 0..self.name_count() as u32 {
            let name = self.name(id);
            let tier = if name == query {
                Some(Tier::Exact)
            } else if name.starts_with(&query) {
                Some(Tier::Prefix)
            } else if name.contains(&query) {
                let boundary = name.char_indices().any(|(p, _)| {
                    let offset = self.offsets.get(id as usize) as usize + p;
                    name[p..].starts_with(&query)
                        && self.boundaries.rank1(offset + 1) != self.boundaries.rank1(offset)
                });
                Some(if boundary {
                    Tier::Boundary
                } else {
                    Tier::Substring
                })
            } else {
                None
            };
            if let Some(tier) = tier {
                matches.push((tier, id));
            }
        }
        matches.sort_unstable();
        matches.truncate(limit);
        matches
    }
    pub fn breakdown(&self) -> Vec<(&'static str, usize)> {
        vec![
            ("fuzzy", self.fuzzy.bytes()),
            ("postings", self.postings.bytes()),
            ("text", self.text.bytes()),
            ("offsets", self.offsets.bytes()),
            ("sorted", self.sorted.capacity() * 4),
            ("prefix_docs", self.prefix_docs.bytes()),
            ("boundaries", self.boundaries.bytes()),
            ("substrings", self.substrings.bytes()),
            ("starts", self.starts.bytes()),
        ]
    }
    pub fn bytes(&self) -> usize {
        self.fuzzy.bytes()
            + self.postings.bytes()
            + self.text.bytes()
            + self.offsets.bytes()
            + self.sorted.capacity() * 4
            + self.prefix_docs.bytes()
            + self.boundaries.bytes()
            + self.substrings.bytes()
            + self.starts.bytes()
    }
}
fn name<'a>(text: &'a [u8], offsets: &[u32], id: u32) -> &'a [u8] {
    &text[offsets[id as usize] as usize..offsets[id as usize + 1] as usize - 1]
}
fn prefix_cmp(text: &[u8], query: &[u8]) -> Ordering {
    let shared = text.len().min(query.len());
    text[..shared].cmp(&query[..shared]).then_with(|| {
        if text.len() < query.len() {
            Ordering::Less
        } else {
            Ordering::Equal
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parallel fold must build the same index as one thread: chunks
    /// split repeated names (and their spellings) across threads, and the
    /// merge has to keep postings ascending and boundaries complete.
    #[test]
    fn folding_on_several_threads_matches_one() {
        let spellings = [
            "XMLHttpRequest.rs",
            "xmlhttprequest.RS",
            "Straße",
            "STRASSE",
        ];
        let names: Vec<String> = (0..9_000)
            .map(|i| match i % 4 {
                0 => spellings[i % spellings.len()].to_owned(),
                1 => format!("Résumé {i}.pdf"),
                2 => format!("projectNotes-{}.md", i % 500),
                _ => format!("IMG_{i:05}.JPG"),
            })
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let one = LiteralIndex::build_folding_on(&names, 1).unwrap();
        let four = LiteralIndex::build_folding_on(&names, 4).unwrap();
        assert_eq!(one.name_count(), four.name_count());
        for id in 0..one.name_count() as u32 {
            assert_eq!(one.name(id), four.name(id));
            assert_eq!(
                one.files(id).collect::<Vec<_>>(),
                four.files(id).collect::<Vec<_>>()
            );
        }
        for query in [
            "xmlhttp",
            "hr",
            "strasse",
            "résumé 4",
            "notes",
            "img_0",
            "projct",
            "pn",
        ] {
            assert_eq!(
                one.search_files(query, 500),
                four.search_files(query, 500),
                "{query}"
            );
        }
    }
    #[test]
    fn blocks_match_the_oracle_across_groups() {
        let mut names: Vec<_> = (0..1400)
            .map(|i| format!("project{i}-XMLHttpRequest.rs"))
            .collect();
        names.extend(
            [
                "Straße",
                "STRASSE",
                "E\u{301}cole",
                "École",
                "東京",
                "banana",
                "XMLHTTP",
                "xmlhttp",
            ]
            .map(str::to_owned),
        );
        let index = LiteralIndex::build(names.iter().map(String::as_str)).unwrap();
        for query in [
            "p",
            "r",
            "14",
            "http",
            "request",
            "XML",
            "strasse",
            "é",
            "東京",
            "ana",
            ".rs",
            "",
            "\0",
            "projct",
            "not-present",
        ] {
            for limit in [0, 1, 3, 100, 202, 1000, usize::MAX] {
                assert_eq!(index.search(query, limit), index.oracle(query, limit));
                let mut all: Vec<_> = index
                    .oracle(query, usize::MAX)
                    .into_iter()
                    .map(|(_, id)| id)
                    .collect();
                all.sort_unstable();
                all.truncate(limit);
                assert_eq!(index.substring(query, limit), all);
            }
        }
    }
    #[test]
    fn literal_tiers_rank_recall_and_unicode() {
        let names = [
            "report",
            "Report",
            "report.pdf",
            "my-report.txt",
            "xreport",
            "XMLHttpRequest.rs",
            "École",
            "E\u{301}cole",
            "Straße",
            "strasse.txt",
            "東京.txt",
            "banana",
            "foo",
            "bar",
        ];
        let index = LiteralIndex::build(names).unwrap();
        assert_eq!(index.name_count(), names.len() - 2);
        for name in names {
            let folded = nfc_fold(name);
            let ends: Vec<_> = folded
                .char_indices()
                .map(|(p, _)| p)
                .chain(std::iter::once(folded.len()))
                .collect();
            for (i, &left) in ends.iter().enumerate() {
                for &right in &ends[i + 1..] {
                    for limit in [0, 1, 3, 100, usize::MAX] {
                        assert_eq!(
                            index.search(&folded[left..right], limit),
                            index.oracle(&folded[left..right], limit)
                        );
                    }
                }
            }
        }
        assert!(index.search("o\0b", 10).is_empty());
        assert!(index.search("foobar", 10).is_empty());
        assert!(index.search("", 10).is_empty());
        assert!(LiteralIndex::build(["\0"]).is_err());
        assert!(LiteralIndex::build([]).unwrap().search("a", 100).is_empty());
    }
    #[test]
    fn checked_in_relevance_order() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/index-v2/workload.json"))
                .unwrap();
        for case in fixture["relevance"].as_array().unwrap() {
            let names: Vec<_> = case["names"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n.as_str().unwrap())
                .collect();
            let index = LiteralIndex::build(names).unwrap();
            let actual: Vec<_> = index
                .search(case["query"].as_str().unwrap(), 100)
                .into_iter()
                .map(|(_, id)| index.name(id).into_owned())
                .collect();
            let expected: Vec<_> = case["expected"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| nfc_fold(n.as_str().unwrap()))
                .collect();
            assert_eq!(actual, expected);
        }
    }
}

/// Only the dictionary and the bounded fuzzy candidates are persisted:
/// postings, signatures, rank structures and boundaries are derived again
/// at load from the dictionary and the catalog's name column.
#[derive(Serialize, Deserialize)]
pub struct LiteralImage {
    fuzzy: super::fuzzy::FuzzyImage,
    dictionary: crate::catalog::strings::StringsImage,
}
impl LiteralIndex {
    pub fn save(&self, writer: &mut Writer) -> Result<LiteralImage> {
        let mut cursor = self.text.cursor();
        let names: Vec<Vec<u8>> = self
            .sorted
            .iter()
            .map(|&id| cursor.read(self.name_range(id)).to_vec())
            .collect();
        Ok(LiteralImage {
            fuzzy: self.fuzzy.save(writer)?,
            dictionary: crate::catalog::strings::save(
                writer,
                names.iter().map(Vec::as_slice),
                true,
            )?,
        })
    }
    /// The persisted dictionary in rank order; the catalog derives postings
    /// and boundaries from it before [`Self::from_parts`].
    pub(crate) fn load_dictionary(reader: &Reader, image: &LiteralImage) -> Result<Dictionary> {
        Dictionary::from_lexicographic(crate::catalog::strings::load(reader, image.dictionary)?)
    }
    pub(crate) fn load_fuzzy(
        reader: &Reader,
        image: LiteralImage,
    ) -> Result<super::fuzzy::FuzzyIndex> {
        super::fuzzy::FuzzyIndex::load(reader, image.fuzzy)
    }
}

impl LiteralIndex {
    pub fn fuzzy_names(&self, query: &str) -> Vec<u32> {
        let query = nfc_fold(query);
        self.fuzzy
            .candidates(&query)
            .into_iter()
            .filter(|&(id, acronym)| {
                acronym
                    || self
                        .name(id)
                        .split(|c: char| !c.is_alphanumeric())
                        .any(|word| super::fuzzy::one_edit(word, &query))
            })
            .map(|(id, _)| id)
            .collect()
    }
}

//! Byte-string lists stored as one deflate stream and decoded whole at load.
//!
//! Sorted lists (the search dictionary, fuzzy keys) are front-coded first:
//! each entry stores the prefix it shares with its predecessor, so a sorted
//! filename dictionary compresses about 40% better than its plain bytes.
//! Unsorted record lists use the same container without front coding.
//! Readers check every length, the decoded size and strict ordering before
//! any entry is exposed.
use super::storage::{Packed, Reader, Span, Writer};
use anyhow::{Result, ensure};
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, hash_map::Entry},
    hash::BuildHasher as _,
    io::{Read, Write},
};

/// Decoded entries: concatenated bytes and `len + 1` offsets into them.
#[derive(Default)]
pub struct Strings {
    pub text: Vec<u8>,
    pub offsets: Vec<u32>,
}

impl Strings {
    pub fn len(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, i: usize) -> &[u8] {
        &self.text[self.offsets[i] as usize..self.offsets[i + 1] as usize]
    }
    /// Position of `key` in a sorted list.
    pub fn binary_search(&self, key: &[u8]) -> Result<usize, usize> {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            match self.get(mid).cmp(key) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Ok(mid),
            }
        }
        Err(lo)
    }
    pub fn bytes(&self) -> usize {
        self.text.capacity() + self.offsets.capacity() * 4
    }
}

/// Distinct strings numbered in first-seen order, their bytes in one arena:
/// a build sees millions of names, and a heap string plus map entry for each
/// was most of its memory (FIL-84).
pub struct Interner {
    pub strings: Strings,
    hasher: std::hash::RandomState,
    /// Newest ID for each hash; `next` chains the older ones sharing it.
    heads: HashMap<u64, u32>,
    next: Vec<u32>,
}

impl Default for Interner {
    fn default() -> Self {
        Self {
            strings: Strings {
                text: Vec::new(),
                offsets: vec![0],
            },
            hasher: Default::default(),
            heads: HashMap::new(),
            next: Vec::new(),
        }
    }
}

impl Interner {
    /// The ID of `bytes`, and whether it is new.
    pub fn intern(&mut self, bytes: &[u8]) -> Result<(u32, bool)> {
        let id = u32::try_from(self.next.len())?;
        let hash = self.hasher.hash_one(bytes);
        let older = match self.heads.entry(hash) {
            Entry::Occupied(mut head) => {
                let newest = *head.get();
                let mut known = newest;
                while known != u32::MAX {
                    if self.strings.get(known as usize) == bytes {
                        return Ok((known, false));
                    }
                    known = self.next[known as usize];
                }
                head.insert(id);
                newest
            }
            Entry::Vacant(head) => {
                head.insert(id);
                u32::MAX
            }
        };
        let end = self.strings.text.len() + bytes.len();
        ensure!(end < u32::MAX as usize, "names exceed segment size");
        self.strings.text.extend_from_slice(bytes);
        self.strings.offsets.push(end as u32);
        self.next.push(older);
        Ok((id, true))
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct StringsImage {
    data: Span,
    count: u64,
    /// Encoded (front-coded) length before deflate.
    encoded_len: u64,
    /// Total entry bytes after decoding.
    text_len: u64,
    sorted: bool,
}

/// Encode `strings`; with `sorted`, they must be strictly increasing.
pub fn save<'a>(
    writer: &mut Writer,
    strings: impl IntoIterator<Item = &'a [u8]>,
    sorted: bool,
) -> Result<StringsImage> {
    let mut encoded = Vec::new();
    let mut previous: &[u8] = &[];
    let (mut count, mut text_len) = (0u64, 0u64);
    for (i, s) in strings.into_iter().enumerate() {
        let shared = if sorted {
            ensure!(i == 0 || previous < s, "sorted strings must increase");
            previous.iter().zip(s).take_while(|(a, b)| a == b).count()
        } else {
            0
        };
        if sorted {
            put(&mut encoded, shared as u64);
        }
        put(&mut encoded, (s.len() - shared) as u64);
        encoded.extend_from_slice(&s[shared..]);
        previous = s;
        count += 1;
        text_len += s.len() as u64;
    }
    ensure!(text_len < u32::MAX as u64, "string list too large");
    let mut deflate = DeflateEncoder::new(Vec::new(), Compression::new(9));
    deflate.write_all(&encoded)?;
    let data = deflate.finish()?;
    Ok(StringsImage {
        data: writer.block(&data)?,
        count,
        encoded_len: encoded.len() as u64,
        text_len,
        sorted,
    })
}

pub fn load(reader: &Reader, image: StringsImage) -> Result<Strings> {
    ensure!(
        image.text_len < u32::MAX as u64
            && image.count <= image.encoded_len
            && image.encoded_len <= (image.text_len + 20 * image.count),
        "invalid string list dimensions"
    );
    let data = Packed::<u8>::load(reader, image.data)?;
    let mut encoded = Vec::with_capacity(image.encoded_len as usize);
    // One byte past the declared length detects oversized streams.
    DeflateDecoder::new(&data[..])
        .take(image.encoded_len + 1)
        .read_to_end(&mut encoded)?;
    ensure!(
        encoded.len() as u64 == image.encoded_len,
        "string list length mismatch"
    );
    let mut strings = Strings {
        text: Vec::with_capacity(image.text_len as usize),
        offsets: Vec::with_capacity(image.count as usize + 1),
    };
    strings.offsets.push(0);
    let mut input = &encoded[..];
    let mut previous = 0..0;
    for i in 0..image.count {
        let shared = if image.sorted { take(&mut input)? } else { 0 } as usize;
        let suffix = take(&mut input)? as usize;
        ensure!(
            shared <= previous.len() && suffix <= input.len(),
            "invalid string entry"
        );
        let start = strings.text.len();
        strings
            .text
            .extend_from_within(previous.start..previous.start + shared);
        strings.text.extend_from_slice(&input[..suffix]);
        input = &input[suffix..];
        ensure!(
            strings.text.len() as u64 <= image.text_len,
            "string list exceeds its size"
        );
        let current = start..strings.text.len();
        ensure!(
            !image.sorted
                || i == 0
                || strings.text[previous.clone()] < strings.text[current.clone()],
            "unsorted string list"
        );
        strings.offsets.push(current.end as u32);
        previous = current;
    }
    ensure!(
        input.is_empty() && strings.text.len() as u64 == image.text_len,
        "trailing string list data"
    );
    Ok(strings)
}

pub(crate) fn put(bytes: &mut Vec<u8>, mut value: u64) {
    while value >= 128 {
        bytes.push(value as u8 | 128);
        value >>= 7;
    }
    bytes.push(value as u8);
}

pub(crate) fn take(bytes: &mut &[u8]) -> Result<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = bytes
            .split_first()
            .ok_or_else(|| anyhow::anyhow!("truncated varint"))?;
        *bytes = rest;
        value |= u64::from(byte & 127) << shift;
        if byte & 128 == 0 {
            ensure!(shift < 63 || byte <= 1, "invalid varint");
            return Ok(value);
        }
    }
    anyhow::bail!("invalid varint")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(strings: &[&[u8]], sorted: bool) -> Strings {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("strings");
        let mut writer = Writer::create(&path).unwrap();
        let image = save(&mut writer, strings.iter().copied(), sorted).unwrap();
        writer.finish(&image).unwrap();
        let reader = unsafe { Reader::open(&path).unwrap() };
        load(&reader, reader.metadata().unwrap()).unwrap()
    }

    #[test]
    fn sorted_and_unsorted_lists_roundtrip() {
        let sorted: Vec<&[u8]> = vec![b"", b"a", b"ab", b"abc", b"b", b"\xff\x00x"];
        let decoded = roundtrip(&sorted, true);
        assert_eq!(decoded.len(), sorted.len());
        for (i, s) in sorted.iter().enumerate() {
            assert_eq!(decoded.get(i), *s);
            assert_eq!(decoded.binary_search(s), Ok(i));
        }
        assert_eq!(decoded.binary_search(b"aa"), Err(2));
        let unsorted: Vec<&[u8]> = vec![b"z", b"z", b"", b"a"];
        let decoded = roundtrip(&unsorted, false);
        assert_eq!((0..4).map(|i| decoded.get(i)).collect::<Vec<_>>(), unsorted);
        assert!(roundtrip(&[], true).is_empty());
    }

    #[test]
    fn interning_numbers_distinct_strings_in_first_seen_order() {
        let mut interner = Interner::default();
        let ids: Vec<_> = [&b"b"[..], b"", b"a", b"b", b""]
            .iter()
            .map(|s| interner.intern(s).unwrap())
            .collect();
        assert_eq!(
            ids,
            [(0, true), (1, true), (2, true), (0, false), (1, false)]
        );
        assert_eq!(interner.strings.get(2), b"a");
        assert_eq!(interner.strings.len(), 3);
        // Two strings under one hash stay apart.
        let hash = interner.hasher.hash_one(&b"c"[..]);
        interner.heads.insert(hash, 2);
        assert_eq!(interner.intern(b"c").unwrap(), (3, true));
        assert_eq!(interner.intern(b"c").unwrap(), (3, false));
        assert_eq!(interner.next[3], 2);
    }

    #[test]
    fn rejects_unsorted_input_and_bad_dimensions() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = Writer::create(&dir.path().join("bad")).unwrap();
        assert!(save(&mut writer, [&b"b"[..], b"a"], true).is_err());
        assert!(save(&mut writer, [&b"a"[..], b"a"], true).is_err());
        let image = save(&mut writer, [&b"a"[..], b"b"], true).unwrap();
        writer.finish(&image).unwrap();
        let reader = unsafe { Reader::open(&dir.path().join("bad")).unwrap() };
        for change in [
            |i: &mut StringsImage| i.count += 1,
            |i: &mut StringsImage| i.text_len += 1,
            |i: &mut StringsImage| i.encoded_len -= 1,
            |i: &mut StringsImage| i.sorted = false,
        ] {
            let mut bad = image;
            change(&mut bad);
            assert!(load(&reader, bad).is_err());
        }
    }
}

//! Independently bit-packed 256-value blocks, with constant blocks using no payload.
//! Values remain randomly accessible directly from the immutable mapping.
use super::storage::{Packed, Reader, Span, Writer};
use anyhow::{Result, ensure};
use bytemuck::Pod;
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, marker::PhantomData};

const BLOCK: usize = 256;

pub trait Integer: Pod + Copy + Ord {
    fn ordered(self) -> u64;
    fn from_ordered(value: u64) -> Self;
    const MAX: u64;
}
impl Integer for u64 {
    fn ordered(self) -> u64 {
        self
    }
    fn from_ordered(value: u64) -> Self {
        value
    }
    const MAX: u64 = u64::MAX;
}
impl Integer for u32 {
    fn ordered(self) -> u64 {
        u64::from(self)
    }
    fn from_ordered(value: u64) -> Self {
        value as u32
    }
    const MAX: u64 = u32::MAX as u64;
}
impl Integer for i64 {
    fn ordered(self) -> u64 {
        (self as u64) ^ (1 << 63)
    }
    fn from_ordered(value: u64) -> Self {
        (value ^ (1 << 63)) as i64
    }
    const MAX: u64 = u64::MAX;
}

pub struct Column<T: Integer> {
    words: Packed<u64>,
    bases: Packed<u64>,
    /// Word offset of each block: a prefix sum of the widths, so it is
    /// recomputed at load rather than stored.
    offsets: Packed<u32>,
    widths: Packed<u8>,
    len: usize,
    /// `Some(bias)`: each value is stored as `value + bias - index`, so a
    /// dense ascending run (file IDs without gaps) or a near-identity
    /// permutation (child order of a canonical walk) packs into few or no
    /// bits. Chosen per column when it is smaller than plain packing.
    relative: Option<u64>,
    marker: PhantomData<T>,
}

impl<T: Integer> Default for Column<T> {
    fn default() -> Self {
        Vec::new().into()
    }
}

#[derive(Serialize, Deserialize)]
pub struct ColumnImage {
    words: Span,
    bases: Span,
    widths: Span,
    len: usize,
    #[serde(default)]
    relative: Option<u64>,
}

impl<T: Integer> From<Vec<T>> for Column<T> {
    /// Packs plain or index-relative, whichever takes fewer words.
    fn from(values: Vec<T>) -> Self {
        let relative = relative_bias(&values)
            .filter(|&bias| packed_words(&values, Some(bias)) < packed_words(&values, None));
        Self::pack(values, relative)
    }
}

/// The value stored for `value` at `index`: plain, or shifted by the index.
fn stored(index: usize, value: u64, relative: Option<u64>) -> u64 {
    match relative {
        Some(bias) => value + bias - index as u64,
        None => value,
    }
}

/// The smallest bias that keeps every `value + bias - index` within u64, or
/// `None` if no bias does (huge values far below their index).
fn relative_bias<T: Integer>(values: &[T]) -> Option<u64> {
    let mut bias = 0i128;
    let mut top = 0i128;
    for (i, v) in values.iter().enumerate() {
        let shifted = v.ordered() as i128 - i as i128;
        bias = bias.max(-shifted);
        top = top.max(shifted);
    }
    (top + bias <= u64::MAX as i128).then_some(bias as u64)
}

fn packed_words<T: Integer>(values: &[T], relative: Option<u64>) -> usize {
    values
        .chunks(BLOCK)
        .enumerate()
        .map(|(b, block)| {
            let at = |i: usize| stored(b * BLOCK + i, block[i].ordered(), relative);
            let base = (0..block.len()).map(at).min().unwrap_or(0);
            let max = (0..block.len()).map(at).max().unwrap_or(0);
            (block.len() * (64 - (max - base).leading_zeros()) as usize).div_ceil(64)
        })
        .sum()
}

impl<T: Integer> Column<T> {
    fn pack(values: Vec<T>, relative: Option<u64>) -> Self {
        let mut words = Vec::new();
        let mut bases = Vec::new();
        let mut offsets = Vec::new();
        let mut widths = Vec::new();
        for (b, block) in values.chunks(BLOCK).enumerate() {
            let at = |i: usize| stored(b * BLOCK + i, block[i].ordered(), relative);
            let base = (0..block.len()).map(at).min().unwrap();
            let max = (0..block.len()).map(at).max().unwrap();
            let width = (64 - (max - base).leading_zeros()) as usize;
            let offset = words.len();
            // A segment already has a u32 entry/offset limit.
            offsets.push(u32::try_from(offset).expect("column exceeds word offset range"));
            bases.push(base);
            widths.push(width as u8);
            words.resize(offset + (block.len() * width).div_ceil(64), 0u64);
            if width == 0 {
                continue;
            }
            for i in 0..block.len() {
                let delta = at(i) - base;
                let bit = i * width;
                words[offset + bit / 64] |= delta << (bit % 64);
                if bit % 64 + width > 64 {
                    words[offset + bit / 64 + 1] |= delta >> (64 - bit % 64);
                }
            }
        }
        words.shrink_to_fit();
        bases.shrink_to_fit();
        offsets.shrink_to_fit();
        widths.shrink_to_fit();
        Self {
            words: words.into(),
            bases: bases.into(),
            offsets: offsets.into(),
            widths: widths.into(),
            len: values.len(),
            relative,
            marker: PhantomData,
        }
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, index: usize) -> T {
        assert!(index < self.len());
        let block = index / BLOCK;
        let width = self.widths[block] as usize;
        let base = self.bases[block];
        let unshift = |v: u64| match self.relative {
            Some(bias) => v + index as u64 - bias,
            None => v,
        };
        if width == 0 {
            return T::from_ordered(unshift(base));
        }
        let bit = (index % BLOCK) * width;
        let word = self.offsets[block] as usize + bit / 64;
        let mut delta = self.words[word] >> (bit % 64);
        if bit % 64 + width > 64 {
            delta |= self.words[word + 1] << (64 - bit % 64);
        }
        if width < 64 {
            delta &= (1u64 << width) - 1;
        }
        T::from_ordered(unshift(base + delta))
    }
    /// The index of `value` in a column of strictly increasing values. A
    /// strictly increasing integer sequence can only reach `value` within
    /// the gaps it has skipped, so the search is confined to that range:
    /// O(1) for a gap-free column such as fresh file IDs.
    pub fn position_strict(&self, value: T) -> Option<usize> {
        let (first, last) = (self.first()?.ordered(), self.last()?.ordered());
        let v = value.ordered();
        if v < first || v > last {
            return None;
        }
        // value(i) >= first + i and value(i) <= last - (len - 1 - i).
        let hi = ((v - first) as usize).min(self.len() - 1);
        let lo = (self.len() - 1).saturating_sub((last - v) as usize);
        let (mut lo, mut hi) = (lo, hi + 1);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.get(mid).ordered().cmp(&v) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => return Some(mid),
            }
        }
        None
    }
    pub fn iter(&self) -> impl ExactSizeIterator<Item = T> + '_ {
        (0..self.len()).map(|i| self.get(i))
    }
    pub fn pairs(&self) -> impl Iterator<Item = [T; 2]> + '_ {
        (1..self.len()).map(|i| [self.get(i - 1), self.get(i)])
    }
    pub fn first(&self) -> Option<T> {
        (!self.is_empty()).then(|| self.get(0))
    }
    pub fn last(&self) -> Option<T> {
        (!self.is_empty()).then(|| self.get(self.len() - 1))
    }
    pub fn bytes(&self) -> usize {
        self.words.capacity() * 8
            + self.bases.capacity() * 8
            + self.offsets.capacity() * 4
            + self.widths.capacity()
    }
    pub fn partition_point(&self, mut predicate: impl FnMut(T) -> bool) -> usize {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if predicate(self.get(mid)) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }
    pub fn binary_search_by(
        &self,
        mut compare: impl FnMut(T) -> Ordering,
    ) -> std::result::Result<usize, usize> {
        let at = self.partition_point(|v| compare(v) == Ordering::Less);
        if at < self.len() && compare(self.get(at)) == Ordering::Equal {
            Ok(at)
        } else {
            Err(at)
        }
    }
    pub fn binary_search_by_key<K: Ord>(
        &self,
        key: &K,
        mut f: impl FnMut(T) -> K,
    ) -> std::result::Result<usize, usize> {
        self.binary_search_by(|v| f(v).cmp(key))
    }
    pub fn save(&self, writer: &mut Writer) -> Result<ColumnImage> {
        Ok(ColumnImage {
            words: self.words.save(writer)?,
            bases: self.bases.save(writer)?,
            widths: self.widths.save(writer)?,
            len: self.len,
            relative: self.relative,
        })
    }
    pub fn load(reader: &Reader, image: ColumnImage) -> Result<Self> {
        let ColumnImage {
            words,
            bases,
            widths,
            len,
            relative,
        } = image;
        ensure!(
            len <= u32::MAX as usize,
            "column count exceeds ordinal range"
        );
        let words: Packed<u64> = Packed::load(reader, words)?;
        let bases: Packed<u64> = Packed::load(reader, bases)?;
        let widths: Packed<u8> = Packed::load(reader, widths)?;
        let blocks = len.div_ceil(BLOCK);
        ensure!(
            bases.len() == blocks && widths.len() == blocks,
            "invalid column block lengths"
        );
        let mut offsets = Vec::with_capacity(blocks);
        let mut end = 0;
        for block in 0..blocks {
            let width = widths[block] as usize;
            ensure!(
                width <= 64 && end <= u32::MAX as usize && bases[block] <= T::MAX,
                "invalid column block header"
            );
            offsets.push(end as u32);
            end += ((len - block * BLOCK).min(BLOCK) * width).div_ceil(64);
            ensure!(end <= words.len(), "truncated column block");
            // Validate decoded addition and type width before exposing
            // accessors. The block's bounds usually prove every value fits
            // without decoding it.
            let count = (len - block * BLOCK).min(BLOCK);
            let mask = if width == 64 {
                u64::MAX
            } else {
                (1u64 << width) - 1
            };
            let first = (block * BLOCK) as u128;
            let (low, high) = (
                u128::from(bases[block]),
                u128::from(bases[block]) + u128::from(mask),
            );
            let fits = match relative {
                // `get` adds the index before subtracting the bias.
                Some(bias) => {
                    let top = high + first + count as u128;
                    low + first >= u128::from(bias)
                        && top <= u128::from(u64::MAX)
                        && top - u128::from(bias) <= u128::from(T::MAX)
                }
                None => high <= u128::from(T::MAX),
            };
            if fits {
                continue;
            }
            for i in 0..count {
                // The decoded value, `stored + index - bias`, must fit T.
                let index = (block * BLOCK + i) as u64;
                let decode = |stored: Option<u64>| match relative {
                    Some(bias) => stored
                        .and_then(|v| v.checked_add(index))
                        .and_then(|v| v.checked_sub(bias)),
                    None => stored,
                };
                if width == 0 {
                    ensure!(
                        decode(Some(bases[block])).is_some_and(|v| v <= T::MAX),
                        "column value overflow"
                    );
                    continue;
                }
                let bit = i * width;
                let word = offsets[block] as usize + bit / 64;
                let mut delta = words[word] >> (bit % 64);
                if bit % 64 + width > 64 {
                    delta |= words[word + 1] << (64 - bit % 64);
                }
                if width < 64 {
                    delta &= (1u64 << width) - 1;
                }
                ensure!(
                    decode(bases[block].checked_add(delta)).is_some_and(|v| v <= T::MAX),
                    "column value overflow"
                );
            }
        }
        ensure!(end == words.len(), "trailing column payload");
        Ok(Self {
            words,
            bases,
            offsets: offsets.into(),
            widths,
            len,
            relative,
            marker: PhantomData,
        })
    }
    pub(crate) fn remap(&mut self, reader: &Reader) -> Result<()> {
        self.words.remap(reader)?;
        self.bases.remap(reader)?;
        self.offsets.remap(reader)?;
        self.widths.remap(reader)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn roundtrip<T: Integer + std::fmt::Debug>(values: Vec<T>) {
        roundtrip_as(values.clone(), None);
        if let Some(bias) = relative_bias(&values) {
            roundtrip_as(values, Some(bias));
        }
    }
    fn roundtrip_as<T: Integer + std::fmt::Debug>(values: Vec<T>, relative: Option<u64>) {
        let column = Column::pack(values.clone(), relative);
        assert_eq!(column.iter().collect::<Vec<_>>(), values);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("column");
        let mut writer = Writer::create(&path).unwrap();
        let image = column.save(&mut writer).unwrap();
        writer.finish(&image).unwrap();
        let reader = unsafe { Reader::open(&path).unwrap() };
        let loaded = Column::<T>::load(&reader, reader.metadata().unwrap()).unwrap();
        assert_eq!(loaded.iter().collect::<Vec<_>>(), values);
    }
    #[test]
    fn blocks_roundtrip_constants_extremes_signed_and_cross_word_widths() {
        roundtrip(Vec::<u64>::new());
        roundtrip(vec![u64::MAX; 1000]);
        roundtrip(vec![i64::MIN, -1, 0, 1, i64::MAX]);
        roundtrip((0..1031u32).map(|v| v * 13).collect());
        for width in 1..=64 {
            let mask = u64::MAX >> (64 - width);
            roundtrip(
                (0..777u64)
                    .map(|i| i.wrapping_mul(0x9e3779b97f4a7c15) & mask)
                    .collect(),
            );
        }
    }
    #[test]
    fn dense_ascending_ids_pack_without_payload() {
        let ids: Vec<u64> = (1..=10_000).collect();
        let column = Column::from(ids.clone());
        assert!(column.relative.is_some());
        assert_eq!(column.words.len(), 0);
        assert_eq!(column.iter().collect::<Vec<_>>(), ids);
        assert_eq!(column.position_strict(5000), Some(4999));
        // Values below their index use a bias rather than plain packing.
        roundtrip(vec![5u64, 0, 1]);
        roundtrip(vec![u64::MAX, 0, 1]);
    }
    #[test]
    fn near_identity_permutations_pack_relative() {
        // A child order where a few late additions moved: plain packing
        // spends 8 bits per value on a 256-value block of 0..256.
        let mut order: Vec<u32> = (0..100_000).collect();
        order.swap(10, 50_000);
        order.swap(70_000, 99_999);
        let column = Column::from(order.clone());
        assert!(column.relative.is_some());
        // Four widened blocks instead of 12,500 words of 8-bit offsets.
        assert!(column.words.len() < 400, "{} words", column.words.len());
        assert_eq!(column.iter().collect::<Vec<_>>(), order);
        roundtrip(order);
    }
    #[test]
    fn strict_positions_match_binary_search() {
        let mut seed = 7u64;
        let mut ids = Vec::new();
        let mut id = 3u64;
        for _ in 0..5000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            id += if seed >> 60 == 0 {
                1 + (seed >> 40) % 1000
            } else {
                1
            };
            ids.push(id);
        }
        let column = Column::from(ids.clone());
        for probe in 0..=id + 2 {
            assert_eq!(
                column.position_strict(probe),
                ids.binary_search(&probe).ok(),
                "{probe}"
            );
        }
        assert_eq!(Column::<u64>::default().position_strict(1), None);
    }
    #[test]
    fn invalid_width_and_overflow_are_rejected() {
        for (base, width, value) in [(0, 65, 0), (u64::MAX, 1, 1), (u32::MAX as u64 + 1, 0, 0)] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("column");
            let mut writer = Writer::create(&path).unwrap();
            let image = ColumnImage {
                words: Packed::from(if width == 0 {
                    vec![]
                } else {
                    vec![value as u64]
                })
                .save(&mut writer)
                .unwrap(),
                bases: Packed::from(vec![base]).save(&mut writer).unwrap(),
                widths: Packed::from(vec![width as u8]).save(&mut writer).unwrap(),
                len: 1,
                relative: None,
            };
            writer.finish(&image).unwrap();
            let reader = unsafe { Reader::open(&path).unwrap() };
            assert!(Column::<u32>::load(&reader, reader.metadata().unwrap()).is_err());
        }
    }
}

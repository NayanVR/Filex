//! Original filename spellings, stored against the folded search dictionary.
//!
//! A catalog slot names a folded dictionary entry plus a variant: 0 means
//! the original bytes equal the folded text (most names), and `k > 0` is the
//! name's `k`-th stored spelling. ASCII spellings that differ only in case
//! store just their uppercase positions; anything else (other Unicode
//! spellings, invalid UTF-8, root names) is stored verbatim. Names that have
//! no searchable folded form get IDs past the dictionary and only verbatim
//! spellings. This replaces a second, raw-name dictionary that duplicated
//! almost every byte of the folded one.
use crate::catalog::{
    columns::{Column, ColumnImage},
    storage::{Reader, Writer},
    strings::{self, Strings, StringsImage},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

const CASE: u8 = 0;
const VERBATIM: u8 = 1;

#[derive(Default)]
pub(crate) struct Spellings {
    /// Name IDs that have spellings, ascending, and where each one's
    /// entries start (`names.len() + 1` values).
    names: Vec<u32>,
    starts: Vec<u32>,
    entries: Strings,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct SpellingsImage {
    owners: ColumnImage,
    entries: StringsImage,
}

/// The encoded entry for `raw` against `folded` (the dictionary text, or
/// `None` for a name with no folded form).
pub(crate) fn encode(raw: &[u8], folded: Option<&[u8]>) -> Vec<u8> {
    if let Some(folded) = folded
        && raw.is_ascii()
        && raw.len() == folded.len()
        && raw.to_ascii_lowercase() == folded
    {
        let mut entry = vec![CASE];
        let mut previous = 0;
        for (i, _) in raw
            .iter()
            .enumerate()
            .filter(|(_, b)| b.is_ascii_uppercase())
        {
            strings::put(&mut entry, (i - previous) as u64);
            previous = i;
        }
        return entry;
    }
    let mut entry = Vec::with_capacity(raw.len() + 1);
    entry.push(VERBATIM);
    entry.extend_from_slice(raw);
    entry
}

impl Spellings {
    /// From `(name, encoded entry)` pairs in ascending name order, each
    /// name's entries in variant order.
    pub fn build(entries: Vec<(u32, Vec<u8>)>) -> Result<Self> {
        let mut spellings = Self {
            entries: Strings {
                text: Vec::new(),
                offsets: vec![0],
            },
            ..Default::default()
        };
        for (i, (name, entry)) in entries.into_iter().enumerate() {
            if spellings.names.last() != Some(&name) {
                ensure!(
                    spellings.names.last().is_none_or(|&last| last < name),
                    "spellings must ascend by name"
                );
                spellings.names.push(name);
                spellings.starts.push(i as u32);
            }
            spellings.entries.text.extend_from_slice(&entry);
            spellings
                .entries
                .offsets
                .push(u32::try_from(spellings.entries.text.len())?);
        }
        spellings.starts.push(spellings.entries.len() as u32);
        Ok(spellings)
    }

    pub fn save(&self, writer: &mut Writer) -> Result<SpellingsImage> {
        let owners: Vec<u32> = (0..self.names.len())
            .flat_map(|i| {
                std::iter::repeat_n(
                    self.names[i],
                    (self.starts[i + 1] - self.starts[i]) as usize,
                )
            })
            .collect();
        Ok(SpellingsImage {
            owners: Column::from(owners).save(writer)?,
            entries: strings::save(
                writer,
                (0..self.entries.len()).map(|i| self.entries.get(i)),
                false,
            )?,
        })
    }

    pub fn load(reader: &Reader, image: SpellingsImage) -> Result<Self> {
        let owners = Column::<u32>::load(reader, image.owners)?;
        let entries = strings::load(reader, image.entries)?;
        ensure!(owners.len() == entries.len(), "spelling owner mismatch");
        let mut spellings = Self {
            entries,
            ..Default::default()
        };
        for (i, name) in owners.iter().enumerate() {
            if spellings.names.last() != Some(&name) {
                ensure!(
                    spellings.names.last().is_none_or(|&last| last < name),
                    "unordered spellings"
                );
                spellings.names.push(name);
                spellings.starts.push(i as u32);
            }
            let entry = spellings.entries.get(i);
            ensure!(
                matches!(entry.first(), Some(&CASE) | Some(&VERBATIM)),
                "invalid spelling entry"
            );
        }
        spellings.starts.push(spellings.entries.len() as u32);
        Ok(spellings)
    }

    /// How many spellings `name` has.
    pub fn count(&self, name: u32) -> u32 {
        self.names
            .binary_search(&name)
            .map_or(0, |i| self.starts[i + 1] - self.starts[i])
    }

    /// Name IDs that have spellings, ascending.
    pub fn names(&self) -> &[u32] {
        &self.names
    }

    /// Variant `k` (1-based) of `name`, decoded against its folded text.
    /// Callers have validated `k <= count(name)` and that case entries only
    /// belong to names with folded text.
    pub fn spelling<'a>(&'a self, name: u32, k: u32, folded: Option<&[u8]>) -> Cow<'a, [u8]> {
        self.try_spelling(name, k, folded)
            .expect("validated spelling")
    }

    /// `spelling` for entries that may not have been validated yet: `None`
    /// for a missing entry or a case mask that does not fit `folded`.
    pub fn try_spelling<'a>(
        &'a self,
        name: u32,
        k: u32,
        folded: Option<&[u8]>,
    ) -> Option<Cow<'a, [u8]>> {
        let i = self.names.binary_search(&name).ok()?;
        let index = self.starts[i].checked_add(k.checked_sub(1)?)?;
        if index >= self.starts[i + 1] {
            return None;
        }
        let entry = self.entries.get(index as usize);
        match *entry.first()? {
            CASE => {
                let mut raw = folded?.to_vec();
                let mut positions = &entry[1..];
                let mut at = 0usize;
                while !positions.is_empty() {
                    at = at.checked_add(strings::take(&mut positions).ok()? as usize)?;
                    let byte = raw.get_mut(at)?;
                    *byte = byte.to_ascii_uppercase();
                }
                Some(Cow::Owned(raw))
            }
            _ => Some(Cow::Borrowed(&entry[1..])),
        }
    }

    /// Checks every entry of `name` against its folded text: case positions
    /// must land on distinct lowercase ASCII letters, and verbatim spellings
    /// of searchable names must fold to that text.
    pub fn validate(&self, name: u32, folded: Option<&str>) -> Result<()> {
        for k in 1..=self.count(name) {
            let i = self.names.binary_search(&name).expect("counted name");
            let entry = self.entries.get((self.starts[i] + k - 1) as usize);
            match (entry[0], folded) {
                (CASE, Some(folded)) => {
                    let mut positions = &entry[1..];
                    let mut at = None::<usize>;
                    while !positions.is_empty() {
                        let delta = strings::take(&mut positions)? as usize;
                        let next = at.map_or(Some(delta), |at| {
                            (delta > 0).then(|| at.checked_add(delta)).flatten()
                        });
                        ensure!(
                            next.is_some_and(|n| folded
                                .as_bytes()
                                .get(n)
                                .is_some_and(u8::is_ascii_lowercase)),
                            "invalid case spelling"
                        );
                        at = next;
                    }
                }
                (CASE, None) => anyhow::bail!("case spelling without folded text"),
                (_, Some(folded)) => ensure!(
                    std::str::from_utf8(&entry[1..])
                        .is_ok_and(|raw| crate::catalog::normalize::nfc_fold(raw) == folded),
                    "spelling does not fold to its name"
                ),
                (_, None) => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_and_verbatim_spellings_roundtrip() {
        let folded = b"xmlhttprequest.rs";
        let case = encode(b"XMLHttpRequest.rs", Some(folded));
        assert_eq!(case[0], CASE);
        assert!(case.len() < 8);
        let unicode = encode("E\u{301}cole".as_bytes(), Some("école".as_bytes()));
        assert_eq!(unicode[0], VERBATIM);
        let opaque = encode(b"\xff/root", None);
        let spellings = Spellings::build(vec![(3, case), (3, unicode), (9, opaque)]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spellings");
        let mut writer = Writer::create(&path).unwrap();
        let image = spellings.save(&mut writer).unwrap();
        writer.finish(&image).unwrap();
        let reader = unsafe { Reader::open(&path).unwrap() };
        let loaded = Spellings::load(&reader, reader.metadata().unwrap()).unwrap();
        assert_eq!(
            (loaded.count(3), loaded.count(9), loaded.count(4)),
            (2, 1, 0)
        );
        assert_eq!(
            loaded.spelling(3, 1, Some(folded)).as_ref(),
            b"XMLHttpRequest.rs"
        );
        assert_eq!(loaded.spelling(9, 1, None).as_ref(), b"\xff/root");
        loaded.validate(9, None).unwrap();
        // A case entry checked against text it can't uppercase is rejected.
        assert!(loaded.validate(3, Some("12345")).is_err());
        assert!(Spellings::build(vec![(2, vec![VERBATIM]), (1, vec![VERBATIM])]).is_err());
    }
}

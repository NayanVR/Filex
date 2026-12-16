//! The decoded search dictionary text, held in memory for scanning.
//!
//! Format 5 persists names only as compressed string lists
//! ([`super::strings`]) and decodes them once at load, so every read here is
//! a borrowed slice; the paged compression and decoded-page caches of
//! earlier formats are gone.
use std::{borrow::Cow, ops::Range};

pub(crate) struct BytePool(Vec<u8>);

impl BytePool {
    pub fn plain(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
    pub fn bytes(&self) -> usize {
        self.0.capacity()
    }
    pub fn read(&self, range: Range<usize>) -> Cow<'_, [u8]> {
        Cow::Borrowed(&self.0[range])
    }
    #[cfg(test)]
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }
    pub fn cursor(&self) -> Cursor<'_> {
        Cursor(self)
    }
}

/// Kept so scans read names through one interface; plain text needs no
/// page state.
pub(crate) struct Cursor<'a>(&'a BytePool);
impl Cursor<'_> {
    pub fn read(&mut self, range: Range<usize>) -> &[u8] {
        &self.0.0[range]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_borrow_the_decoded_text() {
        let pool = BytePool::plain(b"alpha\0beta\0".to_vec());
        assert!(matches!(pool.read(0..5), Cow::Borrowed(b"alpha")));
        assert_eq!(pool.cursor().read(6..10), b"beta");
    }
}

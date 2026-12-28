//! What Filex needs from a file server, whatever it speaks.

use std::io::Read;
use std::time::SystemTime;

use anyhow::Result;

/// What an entry is. Links are told apart because deleting one must never
/// reach its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    /// A link, and whether it leads to a folder.
    Link {
        to_dir: bool,
    },
}

impl Kind {
    /// Whether opening it lists something.
    pub fn opens_as_dir(self) -> bool {
        matches!(self, Self::Dir | Self::Link { to_dir: true })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntry {
    pub name: String,
    pub kind: Kind,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// Why the server turned something down, for callers that react to it.
/// Anything else is a plain error with the server's own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteError {
    NotFound,
    Denied,
    Exists,
    /// The connection is gone or no longer trustworthy; it must be replaced.
    Disconnected(String),
}

impl std::fmt::Display for RemoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "The server has no such file or folder"),
            Self::Denied => write!(f, "The server didn’t allow that"),
            Self::Exists => write!(f, "Something with that name is already there"),
            Self::Disconnected(why) => write!(f, "The connection was lost ({why})"),
        }
    }
}

impl std::error::Error for RemoteError {}

/// Receives a file's bytes; an error stops the download.
pub type Sink<'a> = &'a mut dyn FnMut(&[u8]) -> Result<()>;

/// How much of a file moves at a time, so cancelling lands promptly.
pub const CHUNK: usize = 256 * 1024;

/// One signed-in connection. Paths are absolute and `/`-separated. Every
/// call blocks, up to the connection's timeout: never on the UI thread.
/// Implementations must pass [`super::suite`].
pub trait RemoteFs: Send {
    /// The folder the user starts in.
    fn home(&mut self) -> Result<String>;
    /// Everything in `dir` but `.` and `..`, in any order. Names that can't
    /// be a single file name are left out (see [`valid_name`]).
    fn list(&mut self, dir: &str) -> Result<Vec<RemoteEntry>>;
    /// The entry itself, not a link's target.
    fn stat(&mut self, path: &str) -> Result<RemoteEntry>;
    fn read(&mut self, path: &str, sink: Sink) -> Result<()>;
    /// Write a whole file. With `replace` off, an existing file is an
    /// [`RemoteError::Exists`] and stays as it was.
    fn write(&mut self, path: &str, source: &mut dyn Read, replace: bool) -> Result<()>;
    fn make_dir(&mut self, path: &str) -> Result<()>;
    /// Remove a file, or a link (never its target).
    fn remove_file(&mut self, path: &str) -> Result<()>;
    /// Remove an empty folder.
    fn remove_dir(&mut self, path: &str) -> Result<()>;
    /// Never replaces: an occupied `to` is an error.
    fn rename(&mut self, from: &str, to: &str) -> Result<()>;
}

/// Whether a name from a server is one plain file name. A hostile or broken
/// server could send `../../.ssh/authorized_keys`, which a download would
/// happily follow out of its folder.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\0', '\r', '\n'])
        && !(cfg!(windows) && name.contains(['\\', ':']))
}

/// The last component of an absolute server path.
pub(super) fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or("")
}

pub(super) fn join(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_would_leave_the_folder_are_refused() {
        for bad in ["", ".", "..", "../x", "a/b", "/etc", "a\0b", "a\r\nDELE b"] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        for good in ["a", ".hidden", "..a", "a b", "ü"] {
            assert!(valid_name(good), "{good:?}");
        }
        assert_eq!(join("/", "a"), "/a");
        assert_eq!(join("/a", "b"), "/a/b");
        assert_eq!(leaf("/a/b"), "b");
    }
}

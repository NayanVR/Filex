//! Folders on SFTP and FTP servers (docs/design-remote-fs.md).
//!
//! [`address`] is the pure part every build has: how a server's folder is
//! written and carried around as a path. The rest needs the `remote`
//! feature: one [`RemoteFs`] per connection, spoken over [`sftp`] or
//! [`ftp`], and the signed-in [`Session`]s, keyed by server, that listings
//! and file operations find by path.

pub mod address;

pub use address::{RemotePath, RemoteUrl, Scheme, Server, is_remote, same_machine};

#[cfg(feature = "remote")]
pub mod copies;
/// Also in debug builds, for the workspace's flow tests.
#[cfg(all(any(test, debug_assertions), feature = "remote"))]
#[doc(hidden)]
pub mod fake;
#[cfg(feature = "remote")]
pub mod fs;
#[cfg(feature = "remote")]
mod ftp;
#[cfg(all(test, unix, feature = "remote"))]
mod live_tests;
#[cfg(feature = "remote")]
pub mod secrets;
#[cfg(feature = "remote")]
mod session;
#[cfg(feature = "remote")]
mod sftp;
#[cfg(all(test, feature = "remote"))]
mod suite;
#[cfg(feature = "remote")]
pub mod transfer;
#[cfg(feature = "remote")]
mod trust;

#[cfg(feature = "remote")]
pub use session::*;

/// List a server's folder. Builds without the feature (the daemon) have no
/// sessions, and never get here with a real folder.
#[cfg(not(feature = "remote"))]
pub fn list_dir(path: &std::path::Path) -> anyhow::Result<Vec<crate::listing::Entry>> {
    anyhow::bail!("{} is on a server", path.display())
}

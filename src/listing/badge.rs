//! The one thing about an entry its icon's corner badge says
//! (docs/design-icons.md, "Badges").

use std::fs::{FileType, Metadata};
use std::path::Path;

use super::platform;

/// Most important first: an icon has one badge slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Badge {
    /// A link whose target is gone.
    BrokenLink,
    /// The user may not open it.
    NoAccess,
    /// A symlink, or a Windows `.lnk` / `.url` shortcut.
    Shortcut,
    /// A cloud file whose contents aren't on this computer yet.
    OnlineOnly,
}

impl Badge {
    /// The badge for one listing entry. Without `metadata` (a names-only
    /// read) only links are known. With it, a link costs one `stat` of its
    /// target and an entry whose mode bits shut the user out one `access`;
    /// anything else costs no I/O. Off the UI thread, like all listing.
    pub(super) fn of(
        name: &str,
        path: &Path,
        file_type: FileType,
        metadata: Option<&Metadata>,
    ) -> Option<Self> {
        if file_type.is_symlink() {
            // Only "not found" is broken: a target on an unmounted share or
            // behind a permission error may well exist.
            let broken = metadata.is_some()
                && std::fs::metadata(path)
                    .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound);
            return Some(if broken {
                Self::BrokenLink
            } else {
                Self::Shortcut
            });
        }
        if metadata.is_some_and(|meta| platform::is_denied(path, meta)) {
            return Some(Self::NoAccess);
        }
        if metadata.is_some_and(platform::is_online_only) {
            return Some(Self::OnlineOnly);
        }
        let shortcut = cfg!(windows)
            && name.rsplit_once('.').is_some_and(|(_, ext)| {
                ext.eq_ignore_ascii_case("lnk") || ext.eq_ignore_ascii_case("url")
            });
        shortcut.then_some(Self::Shortcut)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::*;
    use super::*;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    #[test]
    fn links_and_locked_entries_get_a_badge() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        std::fs::write(at("plain"), b"x").unwrap();
        symlink(at("plain"), at("link")).unwrap();
        symlink(at("gone"), at("broken")).unwrap();
        std::fs::write(at("locked"), b"x").unwrap();
        std::fs::create_dir(at("shut")).unwrap();
        let mode = |name: &str, mode| {
            std::fs::set_permissions(at(name), std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mode("locked", 0o000);
        mode("shut", 0o000);

        let sort = SortSettings::default();
        let badge =
            |entries: &[Entry], name: &str| entries.iter().find(|e| e.name == name).unwrap().badge;
        let names = read_names(dir.path(), &sort).unwrap();
        assert_eq!(badge(&names, "link"), Some(Badge::Shortcut));
        assert_eq!(badge(&names, "broken"), Some(Badge::Shortcut));

        let full = backfill(names, &AtomicBool::new(false)).unwrap();
        // Root may open anything, so nothing is locked for it.
        // SAFETY: `geteuid` has no preconditions.
        let locked = (unsafe { libc::geteuid() } != 0).then_some(Badge::NoAccess);
        assert_eq!(badge(&full, "plain"), None);
        assert_eq!(badge(&full, "link"), Some(Badge::Shortcut));
        assert_eq!(badge(&full, "broken"), Some(Badge::BrokenLink));
        assert_eq!(badge(&full, "locked"), locked);
        assert_eq!(badge(&full, "shut"), locked);
        mode("shut", 0o700);
    }
}

//! The anonymous analytics ID, sent as the PostHog `distinct_id` so
//! unique users, funnels and retention count one machine + OS account once.
//!
//! It is a salted SHA-256 of the OS machine ID ([`super::machine_id`]) and
//! the account's home directory, shaped as a UUID. So it survives
//! reinstalls, a deleted data folder and opting out then back in, and two
//! accounts on one machine count separately. The raw machine ID and home
//! path never leave the process, and the filex-only salt keeps the hash
//! from matching any other app's. When the OS has no machine ID it falls
//! back to a random UUIDv4 kept in the file.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{machine_id, wire};

/// `<data_local_dir>/filex/analytics-id`.
pub fn default_path() -> Option<PathBuf> {
    Some(dirs::data_local_dir()?.join("filex").join("analytics-id"))
}

/// Outcome of [`load_or_create`]: the ID and whether this run minted it
/// (a first launch with sharing on, which `app_launched` reports).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallId {
    pub id: String,
    pub created: bool,
}

/// The analytics ID for this machine + account. The file at `path` records
/// the last ID used: `created` means there was none (first launch with
/// sharing on, or the data folder was deleted). A write failure still
/// returns the ID.
pub fn load_or_create(path: &Path) -> InstallId {
    let derived = machine_id::read()
        .zip(dirs::home_dir())
        .map(|(machine, home)| derive(&machine, home.as_os_str().as_encoded_bytes()));
    load_or_create_with(path, derived)
}

fn load_or_create_with(path: &Path, derived: Option<String>) -> InstallId {
    let stored = std::fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| is_uuid(text));
    let id = derived
        .or_else(|| stored.clone())
        .unwrap_or_else(|| wire::uuid_v4(wire::random_bytes()));
    if stored.as_deref() != Some(id.as_str()) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, &id);
    }
    InstallId {
        id,
        created: stored.is_none(),
    }
}

/// Salted hash of machine + account, as a UUID. Length-prefixed so no two
/// different inputs concatenate to the same bytes.
fn derive(machine: &[u8], account: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"filex-analytics-id-v1");
    for part in [machine, account] {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    let digest = hash.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    wire::uuid_v4(bytes)
}

/// Delete the ID file (sharing turned off). A derived ID comes back the
/// same on opt-in; only a random fallback ID is truly forgotten.
pub fn forget(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// Accept only a canonical UUID, so a hand-edited file can't smuggle
/// arbitrary text (say, an email) into every event as the distinct ID.
fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_id_is_stable_per_machine_and_account() {
        let id = derive(b"machine-a", b"/Users/alice");
        assert!(is_uuid(&id));
        assert_eq!(id, derive(b"machine-a", b"/Users/alice"));
        assert_ne!(id, derive(b"machine-a", b"/Users/bob"), "per account");
        assert_ne!(id, derive(b"machine-b", b"/Users/alice"), "per machine");
        // Length prefixes: moving bytes between the parts changes the ID.
        assert_ne!(derive(b"ab", b"c"), derive(b"a", b"bc"));
    }

    #[test]
    fn derived_id_survives_deleting_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("filex").join("analytics-id");
        let derived = || Some(derive(b"m", b"u"));
        let first = load_or_create_with(&path, derived());
        assert!(first.created);
        assert!(!load_or_create_with(&path, derived()).created);
        forget(&path);
        let again = load_or_create_with(&path, derived());
        assert_eq!(again.id, first.id, "same machine + account, same ID");
        assert!(again.created);
    }

    #[test]
    fn upgrade_from_a_random_id_switches_without_counting_a_new_install() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("analytics-id");
        let old = load_or_create_with(&path, None);
        let new = load_or_create_with(&path, Some(derive(b"m", b"u")));
        assert_ne!(new.id, old.id);
        assert!(!new.created);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), new.id);
    }

    #[test]
    fn this_machine_derives_an_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("analytics-id");
        let id = load_or_create(&path).id;
        assert_eq!(load_or_create(&dir.path().join("other")).id, id);
    }

    #[test]
    fn creates_once_then_reuses() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("filex").join("analytics-id");
        let first = load_or_create_with(&path, None);
        assert!(first.created);
        assert!(is_uuid(&first.id));
        let second = load_or_create_with(&path, None);
        assert!(!second.created);
        assert_eq!(first.id, second.id);
    }

    #[test]
    fn forget_starts_a_new_random_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("analytics-id");
        let first = load_or_create_with(&path, None);
        forget(&path);
        let second = load_or_create_with(&path, None);
        assert!(second.created);
        assert_ne!(first.id, second.id);
    }

    #[test]
    fn non_uuid_contents_are_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("analytics-id");
        std::fs::write(&path, "bob@example.com").unwrap();
        let id = load_or_create_with(&path, None);
        assert!(id.created);
        assert!(is_uuid(&id.id));
    }
}

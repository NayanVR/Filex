//! Per-OS "hidden" metadata bits for directory listings.

/// Whether the OS marks this entry hidden beyond the dotfile convention.
/// Windows: `FILE_ATTRIBUTE_HIDDEN`. macOS: the Finder `UF_HIDDEN` flag
/// in `st_flags`. Linux has no such bit, only dotfiles.
#[cfg(target_os = "windows")]
pub(super) fn has_hidden_flag(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
}

/// See the Windows variant.
#[cfg(target_os = "macos")]
pub(super) fn has_hidden_flag(meta: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt as _;
    const UF_HIDDEN: u32 = 0x8000;
    meta.st_flags() & UF_HIDDEN != 0
}

/// See the Windows variant.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub(super) fn has_hidden_flag(_meta: &std::fs::Metadata) -> bool {
    false
}

/// Whether the entry is a cloud placeholder: listed here, its contents
/// still at the provider (iCloud, OneDrive, Dropbox…).
/// Windows: any of the "recall on open/data access" or offline attributes.
/// macOS: `SF_DATALESS`, set by File Provider on files it evicted.
/// Linux has no common marker.
#[cfg(target_os = "windows")]
pub(super) fn is_online_only(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    meta.file_attributes() & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
}

/// See the Windows variant.
#[cfg(target_os = "macos")]
pub(super) fn is_online_only(meta: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt as _;
    const SF_DATALESS: u32 = 0x4000_0000;
    meta.st_flags() & SF_DATALESS != 0
}

/// See the Windows variant.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub(super) fn is_online_only(_meta: &std::fs::Metadata) -> bool {
    false
}

/// Whether this user can't read the file or enter the folder.
/// The mode bits settle nearly every entry for free: only one closed to its
/// owner, or to "other" when someone else owns it, is worth asking the
/// kernel about. `access` then also weighs groups and ACLs. macOS privacy (TCC) blocks don't show here.
#[cfg(unix)]
pub(super) fn is_denied(path: &std::path::Path, meta: &std::fs::Metadata) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::MetadataExt as _;
    let need = if meta.is_dir() { 0o5 } else { 0o4 };
    // Asked once: a syscall per entry shows up at 100k entries.
    // SAFETY: `geteuid` has no preconditions.
    static USER: std::sync::LazyLock<u32> = std::sync::LazyLock::new(|| unsafe { libc::geteuid() });
    let mine = meta.uid() == *USER;
    let class = if mine { meta.mode() >> 6 } else { meta.mode() };
    if class & need == need {
        return false;
    }
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mode = if meta.is_dir() {
        libc::R_OK | libc::X_OK
    } else {
        libc::R_OK
    };
    // SAFETY: `path` is a valid NUL-terminated string for the call.
    let denied = unsafe { libc::access(path.as_ptr(), mode) } != 0;
    denied && std::io::Error::last_os_error().kind() == std::io::ErrorKind::PermissionDenied
}

/// Windows permissions are ACLs with no cheap answer per entry, so nothing
/// is marked there.
#[cfg(not(unix))]
pub(super) fn is_denied(_path: &std::path::Path, _meta: &std::fs::Metadata) -> bool {
    false
}

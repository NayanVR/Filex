//! The OS's own stable machine identifier, read only to be hashed into the
//! analytics ID ([`super::identity`]). The raw value never leaves this
//! process. `None` when the OS doesn't provide one; the caller falls back
//! to a random ID.

/// macOS: the host UUID (`gethostuuid`, the same value as IOPlatformUUID).
/// Assumes an unsandboxed process: inside the App Sandbox the call is
/// refused, which surfaces as `None`.
#[cfg(target_os = "macos")]
pub fn read() -> Option<Vec<u8>> {
    let mut id = [0u8; 16];
    let wait = libc::timespec {
        tv_sec: 1,
        tv_nsec: 0,
    };
    // SAFETY: `id` is the 16-byte uuid_t buffer the call fills.
    let ok = unsafe { libc::gethostuuid(id.as_mut_ptr(), &wait) } == 0;
    (ok && id != [0; 16]).then(|| id.to_vec())
}

/// Windows: `HKLM\SOFTWARE\Microsoft\Cryptography\MachineGuid`, written at
/// OS install. Read from the 64-bit registry view so a 32-bit build would
/// see the same value. Cloned VM images share it, which is accepted.
#[cfg(target_os = "windows")]
pub fn read() -> Option<Vec<u8>> {
    use windows::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
    };
    use windows::core::w;
    // A GUID string is 36 UTF-16 units plus the terminator.
    let mut buf = [0u16; 64];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: `buf`/`size` are a valid buffer and its length in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Cryptography"),
            w!("MachineGuid"),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status.is_err() {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    non_blank(String::from_utf16_lossy(&buf[..len]))
}

/// Linux: systemd's `/etc/machine-id` (D-Bus's copy as a fallback), a
/// 32-hex-digit ID generated at OS install. Cloned images share it.
#[cfg(target_os = "linux")]
pub fn read() -> Option<Vec<u8>> {
    ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .iter()
        .find_map(|path| non_blank(std::fs::read_to_string(path).ok()?))
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn read() -> Option<Vec<u8>> {
    None
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn non_blank(text: String) -> Option<Vec<u8>> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.as_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    #[test]
    fn this_machine_has_a_stable_id() {
        // Every CI OS provides one; two reads agree.
        let first = super::read().expect("machine id");
        assert!(!first.is_empty());
        assert_eq!(super::read(), Some(first));
    }
}

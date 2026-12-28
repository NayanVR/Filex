//! Saved server passwords, in the system's keychain only: macOS Keychain,
//! Windows Credential Manager, or the desktop's Secret Service on Linux.
//! Blocking, and the system may ask the user: never on the UI thread.

use super::address::Server;

/// `None` without a user name: nothing is ever saved for nobody.
fn entry(server: &Server) -> Option<keyring::Entry> {
    if server.user.is_empty() {
        return None;
    }
    keyring::Entry::new("Filex", &server.url())
        .inspect_err(|err| tracing::warn!("no keychain: {err}"))
        .ok()
}

pub fn load(server: &Server) -> Option<String> {
    entry(server)?.get_password().ok()
}

/// Whether it was saved: a Linux desktop may have nowhere to.
pub fn save(server: &Server, password: &str) -> bool {
    entry(server).is_some_and(|entry| {
        entry
            .set_password(password)
            .inspect_err(|err| tracing::warn!("couldn't save a server password: {err}"))
            .is_ok()
    })
}

/// Forget a password that stopped working.
pub fn forget(server: &Server) {
    if let Some(entry) = entry(server) {
        let _ = entry.delete_credential();
    }
}

//! Knowing a server by its key: OpenSSH's `known_hosts` for SFTP, and a file
//! of Filex's own for FTPS certificates no authority vouches for. Both work
//! by trust on first use: the user approves a fingerprint once, and a server
//! that later shows another one is refused.

use std::io::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};

/// What `known_hosts` says about a server's key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Known,
    /// The host isn't listed with this type of key.
    Unknown,
    /// Listed with another key of this type, or this key is revoked.
    Changed,
}

/// `SHA256:…` as `ssh` prints it, for the user to compare.
pub fn fingerprint(key: &[u8]) -> String {
    let hash = ring::digest::digest(&ring::digest::SHA256, key);
    format!("SHA256:{}", STANDARD_NO_PAD.encode(hash))
}

/// A file name standing for `bytes`.
pub fn digest_name(bytes: &[u8]) -> String {
    let hash = ring::digest::digest(&ring::digest::SHA256, bytes);
    hash.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// The key's type name (`ssh-ed25519`), the first string of its wire format
/// (RFC 4253 §6.6: a big-endian length, then the bytes).
pub fn key_type(key: &[u8]) -> Option<&str> {
    let len = u32::from_be_bytes(key.get(..4)?.try_into().ok()?) as usize;
    std::str::from_utf8(key.get(4..4usize.checked_add(len)?)?).ok()
}

/// How `known_hosts` names a server: bare on port 22, `[host]:port` elsewhere.
fn listed_as(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_owned()
    } else {
        format!("[{host}]:{port}")
    }
}

struct Line<'a> {
    revoked: bool,
    key_type: &'a str,
    key: &'a str,
}

/// The lines of a `known_hosts` file (sshd(8), "SSH_KNOWN_HOSTS FILE
/// FORMAT") naming `host`. Certificate authorities are skipped: libssh2
/// can't check host certificates.
fn lines_for<'a>(file: &'a str, host: &str) -> impl Iterator<Item = Line<'a>> {
    file.lines().filter_map(move |line| {
        let mut fields = line.split_whitespace();
        let mut names = fields.next()?;
        if names.starts_with('#') {
            return None;
        }
        let mut revoked = false;
        if let Some(marker) = names.strip_prefix('@') {
            if marker != "revoked" {
                return None;
            }
            revoked = true;
            names = fields.next()?;
        }
        names_match(names, host).then_some(())?;
        Some(Line {
            revoked,
            key_type: fields.next()?,
            key: fields.next()?,
        })
    })
}

/// Whether a line's comma-separated patterns (`*`, `?`, `!` to exclude) or
/// its hashed name (`|1|salt|HMAC-SHA1`) cover `host`.
fn names_match(names: &str, host: &str) -> bool {
    if let Some(hashed) = names.strip_prefix("|1|") {
        let Some((salt, hash)) = hashed.split_once('|') else {
            return false;
        };
        let (Ok(salt), Ok(hash)) = (STANDARD.decode(salt), STANDARD.decode(hash)) else {
            return false;
        };
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
        return ring::hmac::verify(&key, host.as_bytes(), &hash).is_ok();
    }
    let mut found = false;
    for pattern in names.split(',') {
        match pattern.strip_prefix('!') {
            Some(pattern) if glob(pattern.as_bytes(), host.as_bytes()) => return false,
            Some(_) => {}
            None => found |= glob(pattern.as_bytes(), host.as_bytes()),
        }
    }
    found
}

/// `*` and `?` matching, case ignored. Backtracks to the last `*` only.
fn glob(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t, mut star) = (0, 0, None);
    while t < text.len() {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, t));
                p += 1;
            }
            Some(&c) if c == b'?' || c.eq_ignore_ascii_case(&text[t]) => {
                p += 1;
                t += 1;
            }
            _ => match &mut star {
                Some((at, from)) => {
                    *from += 1;
                    (p, t) = (*at + 1, *from);
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == b'*')
}

/// Check a server's key against the contents of a `known_hosts` file.
pub fn check(file: &str, host: &str, port: u16, key: &[u8]) -> Verdict {
    let encoded = STANDARD.encode(key);
    let kind = key_type(key).unwrap_or("");
    let mut verdict = Verdict::Unknown;
    for line in lines_for(file, &listed_as(host, port)) {
        match (line.key == encoded, line.revoked) {
            (true, true) => return Verdict::Changed,
            (true, false) => verdict = Verdict::Known,
            (false, false) if line.key_type == kind && verdict == Verdict::Unknown => {
                verdict = Verdict::Changed;
            }
            _ => {}
        }
    }
    verdict
}

/// The key types a host is listed with, to ask the server for one of those:
/// offered another type, a server everyone knows would look new.
pub fn known_types(file: &str, host: &str, port: u16) -> Vec<String> {
    let mut types: Vec<String> = Vec::new();
    for line in lines_for(file, &listed_as(host, port)).filter(|line| !line.revoked) {
        if !types.iter().any(|known| known == line.key_type) {
            types.push(line.key_type.to_owned());
        }
    }
    types
}

/// Add the key to `known_hosts` as `ssh` would, leaving every other line
/// alone. Creates the file, and `~/.ssh`, readable by the user only.
pub fn remember(path: &Path, host: &str, port: u16, key: &[u8]) -> Result<()> {
    let kind = key_type(key).context("the server’s key has no type")?;
    let line = format!("{} {kind} {}", listed_as(host, port), STANDARD.encode(key));
    append_line(path, &line)
}

fn append_line(path: &Path, line: &str) -> Result<()> {
    if let Some(dir) = path.parent().filter(|dir| !dir.exists()) {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    let ends_open =
        std::fs::read(path).is_ok_and(|old| old.last().is_some_and(|&last| last != b'\n'));
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .with_context(|| format!("opening {}", path.display()))?;
    // One write, so a concurrent `ssh` can't interleave with it.
    let text = format!("{}{line}\n", if ends_open { "\n" } else { "" });
    file.write_all(text.as_bytes())
        .with_context(|| format!("writing {}", path.display()))
}

/// The FTPS certificates the user approved: lines of `host:port fingerprint`.
pub fn check_certificate(file: &str, host: &str, port: u16, fingerprint: &str) -> Verdict {
    let server = format!("{host}:{port}");
    // The last approval counts.
    let approved = file
        .lines()
        .rev()
        .find_map(|line| line.split_once(' ').filter(|(name, _)| *name == server));
    match approved {
        Some((_, known)) if known == fingerprint => Verdict::Known,
        Some(_) => Verdict::Changed,
        None => Verdict::Unknown,
    }
}

pub fn remember_certificate(path: &Path, host: &str, port: u16, fingerprint: &str) -> Result<()> {
    append_line(path, &format!("{host}:{port} {fingerprint}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(kind: &str, body: &[u8]) -> Vec<u8> {
        let mut key = (kind.len() as u32).to_be_bytes().to_vec();
        key.extend_from_slice(kind.as_bytes());
        key.extend_from_slice(body);
        key
    }

    #[test]
    fn known_changed_and_unknown_keys_are_told_apart() {
        let ed = key("ssh-ed25519", b"one");
        let rsa = key("ssh-rsa", b"two");
        let b64 = |k: &[u8]| STANDARD.encode(k);
        let file = format!(
            "# comment\n\nexample.com,10.0.0.1 ssh-ed25519 {} me@laptop\n\
             [example.com]:2222 ssh-rsa {}\n\
             @cert-authority *.corp ssh-rsa {}\n\
             *.lan,!bad.lan ssh-ed25519 {}\n\
             @revoked old.host ssh-ed25519 {}\ngarbage",
            b64(&ed),
            b64(&rsa),
            b64(&rsa),
            b64(&ed),
            b64(&ed)
        );
        let check = |host, port, key: &[u8]| check(&file, host, port, key);
        assert_eq!(check("example.com", 22, &ed), Verdict::Known);
        assert_eq!(check("EXAMPLE.com", 22, &ed), Verdict::Known);
        assert_eq!(
            check("example.com", 22, &key("ssh-ed25519", b"evil")),
            Verdict::Changed
        );
        // Another type of key is new, not an attack; `known_types` steers
        // the handshake away from ever asking.
        assert_eq!(check("example.com", 22, &rsa), Verdict::Unknown);
        assert_eq!(known_types(&file, "example.com", 22), ["ssh-ed25519"]);
        assert_eq!(check("example.com", 2222, &rsa), Verdict::Known);
        assert_eq!(check("example.com", 2200, &ed), Verdict::Unknown);
        assert_eq!(check("nas.lan", 22, &ed), Verdict::Known);
        assert_eq!(check("bad.lan", 22, &ed), Verdict::Unknown);
        assert_eq!(check("x.corp", 22, &rsa), Verdict::Unknown);
        assert_eq!(check("old.host", 22, &ed), Verdict::Changed);
    }

    /// Made with `ssh-keygen -H`'s format: `|1|base64(salt)|base64(hmac)`.
    #[test]
    fn hashed_names_match_only_their_host() {
        let ed = key("ssh-ed25519", b"one");
        let salt = [7u8; 20];
        let mac = ring::hmac::sign(
            &ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt),
            b"[example.com]:2222",
        );
        let file = format!(
            "|1|{}|{} ssh-ed25519 {}\n",
            STANDARD.encode(salt),
            STANDARD.encode(mac),
            STANDARD.encode(&ed)
        );
        assert_eq!(check(&file, "example.com", 2222, &ed), Verdict::Known);
        assert_eq!(check(&file, "example.com", 22, &ed), Verdict::Unknown);
        assert_eq!(
            check("|1|??|x ssh-rsa AAAA", "h", 22, &ed),
            Verdict::Unknown
        );
    }

    #[test]
    fn remembering_a_key_appends_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".ssh/known_hosts");
        let ed = key("ssh-ed25519", b"one");
        remember(&path, "h", 22, &ed).unwrap();
        // A file someone edited without a final newline.
        std::fs::write(&path, std::fs::read_to_string(&path).unwrap().trim_end()).unwrap();
        remember(&path, "h", 2222, &ed).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert_eq!(check(&text, "h", 22, &ed), Verdict::Known);
        assert_eq!(check(&text, "h", 2222, &ed), Verdict::Known);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(path.parent().unwrap()), 0o700);
        }
    }

    #[test]
    fn a_new_certificate_needs_a_new_approval() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("certs");
        remember_certificate(&path, "nas", 21, "SHA256:a").unwrap();
        let read = || std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            check_certificate(&read(), "nas", 21, "SHA256:a"),
            Verdict::Known
        );
        assert_eq!(
            check_certificate(&read(), "nas", 21, "SHA256:b"),
            Verdict::Changed
        );
        assert_eq!(
            check_certificate(&read(), "nas", 990, "SHA256:a"),
            Verdict::Unknown
        );
    }

    #[test]
    fn malformed_keys_have_no_type() {
        assert_eq!(key_type(&[]), None);
        assert_eq!(key_type(&[0, 0, 0, 9, b'x']), None);
        assert_eq!(key_type(&[255; 8]), None);
        assert_eq!(key_type(&key("ssh-rsa", b"")), Some("ssh-rsa"));
    }

    #[test]
    fn fingerprints_match_openssh() {
        // `printf '' | openssl dgst -sha256 -binary | base64`
        assert_eq!(
            fingerprint(b""),
            "SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU"
        );
    }
}

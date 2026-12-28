//! Where a folder on an SFTP or FTP server lives, in the three spellings
//! Filex uses: the URL people type and read (`sftp://me@host/srv/data`), the
//! server (host, port and user: one signed-in session), and the *virtual
//! path* that stands for the folder everywhere a `PathBuf` is expected:
//!
//! ```text
//! ::{filex-remote}/sftp%3A%2F%2Fme%40host%3A22/srv/data
//! ```
//!
//! Like "This PC", the first component can't be a real folder that anyone
//! has, and it is relative, so code that wrongly hands one to the OS gets
//! "not found" rather than a stranger's file. Joining, parents and
//! `starts_with` all work as on a local path. Pure string work, no I/O.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use crate::network::{percent_decode, percent_encode};

/// The virtual folder every server sits under. Never listed or shown.
const REMOTE_ROOT: &str = "::{filex-remote}";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scheme {
    /// File transfer over SSH.
    Sftp,
    /// FTP in clear text.
    Ftp,
    /// FTP inside TLS: from the first byte on port 990 (implicit), upgraded
    /// with `AUTH TLS` on any other port (explicit).
    Ftps,
}

impl Scheme {
    pub fn name(self) -> &'static str {
        match self {
            Self::Sftp => "sftp",
            Self::Ftp => "ftp",
            Self::Ftps => "ftps",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Self::Sftp => 22,
            Self::Ftp => 21,
            Self::Ftps => IMPLICIT_TLS_PORT,
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [Self::Sftp, Self::Ftp, Self::Ftps]
            .into_iter()
            .find(|scheme| scheme.name().eq_ignore_ascii_case(text))
    }
}

pub const IMPLICIT_TLS_PORT: u16 = 990;

/// One server and who to be on it: what a session is signed in to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Server {
    pub scheme: Scheme,
    /// Empty until someone says who: the sign-in fills it in.
    pub user: String,
    /// Host name or address, lowercase, IPv6 without its brackets.
    pub host: String,
    pub port: u16,
}

impl Server {
    /// `sftp://user@host:port`, leaving out what is default or unknown.
    pub fn url(&self) -> String {
        let mut url = format!("{}://", self.scheme.name());
        if !self.user.is_empty() {
            url.push_str(&percent_encode(&self.user));
            url.push('@');
        }
        url.push_str(&self.host_port());
        url
    }

    /// `host`, `host:2222` or `[::1]:2222`.
    fn host_port(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == self.scheme.default_port() {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }

    /// Short name for tabs, crumbs and the sidebar: `me@host`.
    pub fn label(&self) -> String {
        if self.user.is_empty() {
            self.host_port()
        } else {
            format!("{}@{}", self.user, self.host_port())
        }
    }

    /// The virtual path of this server's `/`.
    pub fn root(&self) -> PathBuf {
        Path::new(REMOTE_ROOT).join(percent_encode(&self.url()))
    }
}

/// A folder or file on a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePath {
    pub server: Server,
    /// Absolute, `/`-separated, with no empty, `.` or `..` parts and no
    /// trailing separator: `/` or `/srv/data`.
    pub path: String,
}

/// An address someone typed, before the server has said anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteUrl {
    pub server: Server,
    /// `None` when only the server was named: start in the user's folder.
    pub path: Option<String>,
}

impl RemoteUrl {
    /// Parse `sftp://[user@]host[:port][/path]` (also `ftp`, `ftps`).
    /// `None` for anything else. A password in the URL is dropped: it would
    /// end up in history, tabs and the clipboard.
    pub fn parse(text: &str) -> Option<Self> {
        let (scheme, rest) = text.trim().split_once("://")?;
        let scheme = Scheme::parse(scheme)?;
        let (authority, path) = match rest.split_once('/') {
            Some((authority, path)) => (authority, Some(path)),
            None => (rest, None),
        };
        let (user, host_port) = authority.rsplit_once('@').unwrap_or(("", authority));
        let user = percent_decode(user.split(':').next().unwrap_or(""))?;
        let (host, port) = if let Some(rest) = host_port.strip_prefix('[') {
            let (host, rest) = rest.split_once(']')?;
            (host, rest.strip_prefix(':'))
        } else {
            match host_port.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (host_port, None),
            }
        };
        let port = match port {
            Some(port) => port.parse().ok().filter(|&port| port != 0)?,
            None => scheme.default_port(),
        };
        let plain = |c: char| !c.is_whitespace() && !c.is_control();
        if host.is_empty() || !host.chars().all(plain) || user.chars().any(char::is_control) {
            return None;
        }
        let path = match path.filter(|path| !path.is_empty()) {
            Some(path) => Some(normalize(&percent_decode(path)?)?),
            None => None,
        };
        Some(Self {
            server: Server {
                scheme,
                user,
                host: host.to_ascii_lowercase(),
                port,
            },
            path,
        })
    }
}

/// `/a/b` from any `/`-separated spelling; `None` if it climbs with `..`.
fn normalize(path: &str) -> Option<String> {
    let mut out = String::new();
    for part in path.split('/').filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." || part.contains('\0') {
            return None;
        }
        out.push('/');
        out.push_str(part);
    }
    Some(if out.is_empty() { "/".into() } else { out })
}

impl RemotePath {
    /// Read a virtual path back; `None` for local paths.
    pub fn of(path: &Path) -> Option<Self> {
        let mut parts = path.components();
        if parts.next()? != Component::Normal(OsStr::new(REMOTE_ROOT)) {
            return None;
        }
        let Component::Normal(server) = parts.next()? else {
            return None;
        };
        let server = RemoteUrl::parse(&percent_decode(server.to_str()?)?)?.server;
        let mut remote = String::new();
        for part in parts {
            let Component::Normal(part) = part else {
                return None;
            };
            remote.push('/');
            remote.push_str(part.to_str()?);
        }
        if remote.is_empty() {
            remote.push('/');
        }
        Some(Self {
            server,
            path: remote,
        })
    }

    /// The virtual path standing for this place.
    pub fn to_path(&self) -> PathBuf {
        let mut path = self.server.root();
        path.extend(self.path.split('/').filter(|p| !p.is_empty()));
        path
    }

    /// The URL to show and copy: readable, with only what would confuse
    /// reading it back escaped.
    pub fn url(&self) -> String {
        let path = self.path.replace('%', "%25");
        format!("{}{path}", self.server.url())
    }

    /// The part after the last `/`; empty for the server's root.
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or("")
    }

    pub fn is_root(&self) -> bool {
        self.path == "/"
    }
}

/// Whether `path` stands for a place on a server. Cheap: compares the first
/// component only.
pub fn is_remote(path: &Path) -> bool {
    path.components().next() == Some(Component::Normal(OsStr::new(REMOTE_ROOT)))
}

/// Whether both are on this computer, or both on the same server.
pub fn same_machine(a: &Path, b: &Path) -> bool {
    let server = |path| RemotePath::of(path).map(|place| place.server);
    server(a) == server(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> RemoteUrl {
        RemoteUrl::parse(text).unwrap_or_else(|| panic!("{text} should parse"))
    }

    #[test]
    fn urls_parse_with_defaults() {
        let a = url("sftp://Example.COM");
        assert_eq!(a.server.host, "example.com");
        assert_eq!((a.server.port, a.server.user.as_str()), (22, ""));
        assert_eq!(a.path, None);
        assert_eq!(url("sftp://h/").path, None);
        let b = url(" ftp://j%40me@h:2121/a//b/./c%20d/ ");
        assert_eq!(b.server.user, "j@me");
        assert_eq!(b.server.port, 2121);
        assert_eq!(b.path.as_deref(), Some("/a/b/c d"));
        let c = url("FTPS://[fe80::1]:21/x");
        assert_eq!((c.server.host.as_str(), c.server.port), ("fe80::1", 21));
        assert_eq!(c.server.url(), "ftps://[fe80::1]:21");
    }

    #[test]
    fn a_password_in_the_url_is_dropped() {
        let a = url("sftp://me:hunter2@h/x");
        assert_eq!(a.server.user, "me");
        assert!(!format!("{a:?}").contains("hunter2"));
    }

    #[test]
    fn other_text_is_not_a_server() {
        for text in [
            "",
            "sftp://",
            "sftp:///etc",
            "smb://nas/share",
            "http://h/",
            "/usr/bin",
            "sftp://h:0/",
            "sftp://h:99999/",
            "sftp://h/%zz",
            "sftp://h/a/../../b",
            "sftp://a b/",
        ] {
            assert_eq!(RemoteUrl::parse(text), None, "{text}");
        }
    }

    #[test]
    fn virtual_paths_round_trip_and_behave_like_folders() {
        for text in [
            "sftp://me@h:2222/srv/my data/100%25",
            "ftp://h/",
            "ftps://[::1]/a",
        ] {
            let a = url(text);
            let place = RemotePath {
                server: a.server,
                path: a.path.unwrap_or_else(|| "/".into()),
            };
            let path = place.to_path();
            assert!(is_remote(&path) && !path.is_absolute());
            assert_eq!(RemotePath::of(&path).as_ref(), Some(&place));
            assert_eq!(place.url(), text);
            let child = path.join("x y");
            assert!(child.starts_with(&path));
            assert_eq!(RemotePath::of(&child).unwrap().name(), "x y");
            assert_eq!(child.parent(), Some(path.as_path()));
            assert!(same_machine(&child, &path));
            assert!(!same_machine(&child, Path::new("/x")));
        }
        assert!(!is_remote(Path::new("/srv")));
        assert!(!is_remote(Path::new("")));
        assert_eq!(RemotePath::of(Path::new("/srv")), None);
        // The virtual root itself is no place.
        assert_eq!(RemotePath::of(Path::new(REMOTE_ROOT)), None);
        // `..` in a virtual path never reaches a server.
        let climb = url("sftp://h").server.root().join("..").join("x");
        assert_eq!(RemotePath::of(&climb), None);
    }
}

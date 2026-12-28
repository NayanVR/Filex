//! Signed-in servers, and getting signed in.

use std::collections::HashMap;
use std::net::{TcpStream, ToSocketAddrs as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::Result;

use super::address::{RemotePath, RemoteUrl, Scheme, Server};
use super::fs::{RemoteEntry, RemoteError, RemoteFs};
use super::{ftp, secrets, sftp};
use crate::listing::{Badge, Entry};

/// What the user has given so far to get in.
#[derive(Clone, Default)]
pub struct SignIn {
    /// Password, or an SSH key's passphrase. Kept in memory for as long as
    /// the session, to reconnect; saved only in the system keychain.
    pub password: Option<String>,
    /// Fingerprint of the unknown key or certificate the user approved.
    pub approved: Option<String>,
}

impl std::fmt::Debug for SignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignIn")
            .field("password", &self.password.as_ref().map(|_| "…"))
            .field("approved", &self.approved)
            .finish()
    }
}

/// Why connecting stopped. The first two are questions, not failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectProblem {
    /// Never seen this server; the user should compare its fingerprint.
    UnknownServer {
        fingerprint: String,
        /// "Ed25519 key", "certificate".
        kind: &'static str,
    },
    /// Needs a user name or password; says what is wrong with the last one.
    SignIn(String),
    /// It shows another key than the one on record: someone may be posing
    /// as it. Not approvable here, as in `ssh`.
    ChangedServer {
        fingerprint: String,
    },
    Failed(String),
}

impl std::fmt::Display for ConnectProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownServer { .. } => write!(f, "This server hasn’t been approved yet."),
            Self::SignIn(message) | Self::Failed(message) => write!(f, "{message}"),
            Self::ChangedServer { fingerprint } => write!(
                f,
                "This server’s identity has changed, so Filex didn’t connect. Someone may be \
                 posing as it. If you know why it changed, remove its old entry first. It now \
                 shows {fingerprint}."
            ),
        }
    }
}

impl std::error::Error for ConnectProblem {}

/// Open a TCP connection with timeouts on it, trying every address.
pub(super) fn dial(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    let failed = |why: String| ConnectProblem::Failed(format!("Couldn’t reach {host}: {why}"));
    let addresses = (host, port)
        .to_socket_addrs()
        .map_err(|_| failed("no server has that name".into()))?;
    let mut last = "no server has that name".to_owned();
    for address in addresses {
        match TcpStream::connect_timeout(&address, timeout) {
            Ok(stream) => {
                stream.set_read_timeout(Some(timeout))?;
                stream.set_write_timeout(Some(timeout))?;
                stream.set_nodelay(true)?;
                return Ok(stream);
            }
            Err(err) => last = err.to_string(),
        }
    }
    Err(failed(last).into())
}

/// Which of a session's connections to use. A server answers one request at
/// a time per connection, so copying a film must not hold up browsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    Browse,
    Transfer,
    Preview,
}

type Connection = Option<Box<dyn RemoteFs>>;
type Dial = Box<dyn Fn() -> Result<Box<dyn RemoteFs>> + Send + Sync>;

/// A server someone is signed in to.
pub struct Session {
    pub server: Server,
    lanes: [Mutex<Connection>; 3],
    /// Opens another connection with the credentials that worked.
    dial: Dial,
}

/// A panic while holding a connection leaves it in an unknown state, but the
/// `Option` around it is sound; the next failure replaces it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

fn is_disconnected(err: &anyhow::Error) -> bool {
    matches!(err.downcast_ref(), Some(RemoteError::Disconnected(_)))
}

impl Session {
    pub fn new(server: Server, first: Box<dyn RemoteFs>, dial: Dial) -> Self {
        Self {
            server,
            lanes: [Mutex::new(Some(first)), Mutex::new(None), Mutex::new(None)],
            dial,
        }
    }

    /// Run `work` on a connection, opening it if needed. If an idle one
    /// turns out to be dead, reconnect and run `work` once more: so `work`
    /// must be safe to repeat (looking, not changing).
    pub fn look<T>(
        &self,
        lane: Lane,
        mut work: impl FnMut(&mut dyn RemoteFs) -> Result<T>,
    ) -> Result<T> {
        let mut slot = self.connection(lane)?;
        let result = run(&mut slot, &mut work);
        if result.as_ref().is_err_and(is_disconnected) {
            *slot = Some((self.dial)()?);
            return run(&mut slot, &mut work);
        }
        result
    }

    /// Run `work`, which changes something or streams a file, exactly once.
    pub fn change<T>(
        &self,
        lane: Lane,
        mut work: impl FnMut(&mut dyn RemoteFs) -> Result<T>,
    ) -> Result<T> {
        // Notices a connection the server dropped while idle, here where
        // reconnecting is harmless.
        self.look(lane, |fs| fs.stat("/").map(drop))?;
        let mut slot = self.connection(lane)?;
        run(&mut slot, &mut work)
    }

    /// The lane's connection, opened. Servers limit how many a user may
    /// have, so when another one is refused, share the browsing one.
    fn connection(&self, lane: Lane) -> Result<MutexGuard<'_, Connection>> {
        let mut slot = lock(&self.lanes[lane as usize]);
        if slot.is_none() {
            match (self.dial)() {
                Ok(fs) => *slot = Some(fs),
                Err(err) if lane == Lane::Browse => return Err(err),
                Err(_) => {
                    drop(slot);
                    return self.connection(Lane::Browse);
                }
            }
        }
        Ok(slot)
    }
}

/// Run `work`, giving the connection up unless the server plainly said yes
/// or no: a transfer cut short leaves it mid-sentence.
fn run<T>(
    slot: &mut Connection,
    work: &mut impl FnMut(&mut dyn RemoteFs) -> Result<T>,
) -> Result<T> {
    let Some(fs) = slot.as_mut() else {
        return Err(RemoteError::Disconnected("not connected".into()).into());
    };
    let result = work(fs.as_mut());
    if let Err(err) = &result
        && (is_disconnected(err) || !err.is::<RemoteError>())
    {
        *slot = None;
    }
    result
}

static SESSIONS: LazyLock<Mutex<HashMap<Server, Arc<Session>>>> = LazyLock::new(Default::default);

/// Every signed-in server, for the sidebar, in a steady order.
pub fn servers() -> Vec<Server> {
    let mut servers: Vec<Server> = lock(&SESSIONS).keys().cloned().collect();
    servers.sort_by_key(Server::url);
    servers
}

/// Where `url` leads if someone is already signed in there: no connecting,
/// no waiting. `None` also when it names only a server, whose starting
/// folder the server has to tell.
pub fn known_place(url: &RemoteUrl) -> Option<PathBuf> {
    let same = |server: &Server| {
        let (a, b) = (server, &url.server);
        (a.scheme, &a.host, a.port) == (b.scheme, &b.host, b.port)
            && (b.user.is_empty() || a.user == b.user)
    };
    let server = servers().into_iter().find(same)?;
    let path = url.path.clone()?;
    Some(RemotePath { server, path }.to_path())
}

/// Sign out: drop the connections, and the password from memory. Work in
/// progress finishes on the connection it holds.
pub fn disconnect(server: &Server) {
    lock(&SESSIONS).remove(server);
}

pub(super) fn register(session: Session) -> Arc<Session> {
    let session = Arc::new(session);
    lock(&SESSIONS).insert(session.server.clone(), session.clone());
    session
}

/// The place `path` stands for and its session. A server not signed in to
/// (a tab or favourite from earlier) is signed in to with what the keychain
/// and SSH agent know; anything that needs the user is an error.
pub fn session_for(path: &Path) -> Result<(Arc<Session>, RemotePath)> {
    let place = RemotePath::of(path).ok_or(RemoteError::NotFound)?;
    let known = lock(&SESSIONS).get(&place.server).cloned();
    let session = match known {
        Some(session) => session,
        None => {
            let sign_in = SignIn {
                password: secrets::load(&place.server),
                approved: None,
            };
            open(&place.server, sign_in)
                .map_err(|err| err.context(format!("Not signed in to {}", place.server.label())))?
        }
    };
    Ok((session, place))
}

/// Connect to `url` and return the folder to show. Blocking, for up to
/// several timeouts. An error is a [`ConnectProblem`] whenever the user can
/// do something about it.
pub fn connect(url: &RemoteUrl, sign_in: SignIn) -> Result<PathBuf> {
    let session = open(&url.server, sign_in)?;
    let path = match &url.path {
        Some(path) => path.clone(),
        None => session
            .look(Lane::Browse, |fs| fs.home())
            // Any starting point will do; the root always exists.
            .unwrap_or_else(|_| "/".into()),
    };
    let place = RemotePath {
        server: url.server.clone(),
        path,
    };
    Ok(place.to_path())
}

fn open(server: &Server, sign_in: SignIn) -> Result<Arc<Session>> {
    let first = dial_server(server, &sign_in)?;
    let again = {
        let server = server.clone();
        // Approval was for the first connection, which recorded it.
        let sign_in = SignIn {
            approved: None,
            ..sign_in
        };
        move || dial_server(&server, &sign_in)
    };
    Ok(register(Session::new(
        server.clone(),
        first,
        Box::new(again),
    )))
}

fn dial_server(server: &Server, sign_in: &SignIn) -> Result<Box<dyn RemoteFs>> {
    Ok(match server.scheme {
        Scheme::Sftp => Box::new(sftp::SftpFs::connect(
            server,
            sign_in,
            &sftp::SshFiles::of_user(),
        )?),
        Scheme::Ftp | Scheme::Ftps => {
            let certificates = dirs::config_dir()
                .unwrap_or_default()
                .join("filex")
                .join("approved-certificates");
            Box::new(ftp::FtpFs::connect(server, sign_in, &certificates)?)
        }
    })
}

/// List a server's folder as the browser shows any other. Unsorted.
pub fn list_dir(path: &Path) -> Result<Vec<Entry>> {
    let (session, place) = session_for(path)?;
    let entries = session.look(Lane::Browse, |fs| fs.list(&place.path))?;
    Ok(entries
        .into_iter()
        .map(|entry| to_entry(path, entry))
        .collect())
}

fn to_entry(dir: &Path, entry: RemoteEntry) -> Entry {
    use super::fs::Kind;
    let is_dir = entry.kind.opens_as_dir();
    Entry {
        path: dir.join(&entry.name),
        is_hidden: entry.name.starts_with('.'),
        name: entry.name,
        is_dir,
        size: if is_dir { 0 } else { entry.size },
        modified: entry.modified,
        badge: matches!(entry.kind, Kind::Link { .. }).then_some(Badge::Shortcut),
    }
}

/// The entry at a server path.
pub fn stat(path: &Path) -> Result<RemoteEntry> {
    let (session, place) = session_for(path)?;
    session.look(Lane::Browse, |fs| fs.stat(&place.path))
}

/// Whether something is at a server path. A server that doesn't answer is
/// an error, not a "no".
pub fn exists(path: &Path) -> Result<bool> {
    match stat(path) {
        Ok(_) => Ok(true),
        Err(err) if err.downcast_ref() == Some(&RemoteError::NotFound) => Ok(false),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::{FakeFs, Node};
    use super::*;

    #[test]
    fn a_listing_reads_like_a_folder_and_survives_an_idle_hang_up() {
        let fake = FakeFs::default();
        let root = fake.serve("listing.test");
        fake.put("/docs", Node::Dir);
        fake.put("/docs/a.txt", Node::File(b"abc".into()));
        fake.put("/.profile", Node::File(vec![]));
        fake.put("/link", Node::Link("/docs".into()));
        fake.0.lock().unwrap().hang_up = true;
        let mut entries = list_dir(&root).unwrap();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let seen: Vec<_> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.is_dir, e.is_hidden, e.badge))
            .collect();
        assert_eq!(
            seen,
            [
                (".profile", false, true, None),
                ("docs", true, false, None),
                ("link", true, false, Some(Badge::Shortcut)),
            ]
        );
        assert_eq!(fake.0.lock().unwrap().connections, 2, "reconnected once");
        assert_eq!(list_dir(&root.join("docs")).unwrap()[0].size, 3);
        assert!(exists(&root.join("docs/a.txt")).unwrap());
        assert!(!exists(&root.join("nope")).unwrap());
        assert_eq!(crate::listing::location_label(&root), "test@listing.test");
        assert_eq!(crate::drives::parent_location(&root), None);
        assert_eq!(
            crate::drives::parent_location(&root.join("docs")),
            Some(root.clone())
        );
    }

    #[test]
    fn a_change_is_never_repeated_but_starts_on_a_live_connection() {
        let fake = FakeFs::default();
        let root = fake.serve("change.test");
        let (session, _) = session_for(&root).unwrap();
        // Dead before it starts: noticed and replaced.
        fake.0.lock().unwrap().hang_up = true;
        session
            .change(Lane::Browse, |fs| fs.make_dir("/new"))
            .unwrap();
        // Dying in the middle: reported, not tried again.
        let mut runs = 0;
        let result = session.change(Lane::Browse, |_| {
            runs += 1;
            Err::<(), _>(RemoteError::Disconnected("gone".into()).into())
        });
        assert!(result.is_err());
        assert_eq!(runs, 1);
    }

    #[test]
    fn signing_out_forgets_the_server() {
        let root = FakeFs::default().serve("bye.test");
        let server = RemotePath::of(&root).unwrap().server;
        assert!(servers().contains(&server));
        let known = |text: &str| known_place(&RemoteUrl::parse(text).unwrap());
        assert_eq!(known("sftp://bye.test/a b"), Some(root.join("a b")));
        assert_eq!(known("sftp://test@bye.test/a"), Some(root.join("a")));
        assert_eq!(known("sftp://other@bye.test/a"), None);
        assert_eq!(known("sftp://bye.test"), None);
        disconnect(&server);
        assert!(!servers().contains(&server));
    }

    #[test]
    fn secrets_stay_out_of_debug_output() {
        let sign_in = SignIn {
            password: Some("hunter2".into()),
            approved: None,
        };
        assert!(!format!("{sign_in:?}").contains("hunter2"));
    }
}

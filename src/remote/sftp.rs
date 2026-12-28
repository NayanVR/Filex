//! SFTP over libssh2.

use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use ssh2::{
    ErrorCode, FileStat, HostKeyType, KeyboardInteractivePrompt, MethodType, OpenFlags, OpenType,
    RenameFlags, Session, Sftp,
};

use super::address::Server;
use super::fs::{CHUNK, Kind, RemoteEntry, RemoteError, RemoteFs, Sink, leaf, valid_name};
use super::trust::{self, Verdict};
use super::{ConnectProblem, SignIn, dial};

/// How long one request may go unanswered.
const TIMEOUT: Duration = Duration::from_secs(20);

pub struct SftpFs {
    sftp: Sftp,
    // After `sftp`: libssh2 frees the channel through its session.
    _session: Session,
}

/// Where a user's SSH files are.
pub struct SshFiles {
    pub known_hosts: PathBuf,
    pub keys: Vec<PathBuf>,
    /// Whether to ask the SSH agent; tests must not reach the developer's.
    pub agent: bool,
}

impl SshFiles {
    pub fn of_user() -> Self {
        let dir = dirs::home_dir().unwrap_or_default().join(".ssh");
        Self {
            known_hosts: dir.join("known_hosts"),
            keys: ["id_ed25519", "id_ecdsa", "id_rsa"]
                .map(|name| dir.join(name))
                .to_vec(),
            agent: true,
        }
    }
}

impl SftpFs {
    /// Connect, check the server's key, and only then sign in: nothing about
    /// the user is sent to a server they haven't approved.
    pub fn connect(server: &Server, sign_in: &SignIn, files: &SshFiles) -> Result<Self> {
        if server.user.is_empty() {
            return Err(ConnectProblem::SignIn("Enter your user name.".into()).into());
        }
        let stream = dial(&server.host, server.port, TIMEOUT)?;
        let mut session = Session::new()?;
        session.set_timeout(TIMEOUT.as_millis() as u32);
        let known = std::fs::read_to_string(&files.known_hosts).unwrap_or_default();
        prefer_known_keys(&session, &known, server)?;
        session.set_tcp_stream(stream);
        session
            .handshake()
            .map_err(|err| ConnectProblem::Failed(format!("Couldn’t start SSH: {err}")))?;
        check_key(&session, &known, server, sign_in, files)?;
        authenticate(&session, &server.user, sign_in, files)?;
        let sftp = session
            .sftp()
            .map_err(|err| ConnectProblem::Failed(format!("The server has no SFTP: {err}")))?;
        Ok(Self {
            sftp,
            _session: session,
        })
    }
}

/// Ask for the types of key `known_hosts` lists the server with first; it
/// would otherwise pick another type and look like a stranger.
fn prefer_known_keys(session: &Session, known: &str, server: &Server) -> Result<()> {
    let types = trust::known_types(known, &server.host, server.port);
    if types.is_empty() {
        return Ok(());
    }
    let mut order = Vec::new();
    for kind in &types {
        // One RSA key signs under three names; the old one is the weakest.
        if kind == "ssh-rsa" {
            order.extend(["rsa-sha2-512", "rsa-sha2-256"]);
        }
        order.push(kind.as_str());
    }
    for other in session.supported_algs(MethodType::HostKey)? {
        if !order.contains(&other) {
            order.push(other);
        }
    }
    session.method_pref(MethodType::HostKey, &order.join(","))?;
    Ok(())
}

fn check_key(
    session: &Session,
    known: &str,
    server: &Server,
    sign_in: &SignIn,
    files: &SshFiles,
) -> Result<()> {
    let (key, kind) = session.host_key().context("the server sent no key")?;
    let fingerprint = trust::fingerprint(key);
    match trust::check(known, &server.host, server.port, key) {
        Verdict::Known => Ok(()),
        Verdict::Changed => Err(ConnectProblem::ChangedServer { fingerprint }.into()),
        Verdict::Unknown if sign_in.approved.as_deref() == Some(fingerprint.as_str()) => {
            trust::remember(&files.known_hosts, &server.host, server.port, key)
        }
        Verdict::Unknown => Err(ConnectProblem::UnknownServer {
            fingerprint,
            kind: match kind {
                HostKeyType::Rsa => "RSA key",
                HostKeyType::Ed25519 => "Ed25519 key",
                HostKeyType::Ecdsa256 | HostKeyType::Ecdsa384 | HostKeyType::Ecdsa521 => {
                    "ECDSA key"
                }
                _ => "key",
            },
        }
        .into()),
    }
}

/// Sign in as `ssh` would: the agent's keys, key files, then the password.
fn authenticate(session: &Session, user: &str, sign_in: &SignIn, files: &SshFiles) -> Result<()> {
    // Asking what is allowed also signs in where nothing is needed.
    let methods = match session.auth_methods(user) {
        Ok(methods) => methods.to_owned(),
        Err(_) if session.authenticated() => return Ok(()),
        Err(err) => return Err(ConnectProblem::Failed(format!("Couldn’t sign in: {err}")).into()),
    };
    let allows = |method: &str| methods.split(',').any(|m| m == method);
    if allows("publickey") {
        if files.agent {
            try_agent(session, user);
        }
        for key in &files.keys {
            if session.authenticated() {
                return Ok(());
            }
            if key.is_file() {
                let passphrase = sign_in.password.as_deref();
                let _ = session.userauth_pubkey_file(user, None, key, passphrase);
            }
        }
    }
    if let Some(password) = &sign_in.password {
        if !session.authenticated() && allows("password") {
            let _ = session.userauth_password(user, password);
        }
        if !session.authenticated() && allows("keyboard-interactive") {
            let _ = session.userauth_keyboard_interactive(user, &mut Answer(password));
        }
    }
    if session.authenticated() {
        return Ok(());
    }
    let message = match &sign_in.password {
        Some(_) => "The user name or password wasn’t accepted.",
        None if allows("password") || allows("keyboard-interactive") => "Enter your password.",
        None => "The server wants an SSH key. Enter its passphrase, or add it to your SSH agent.",
    };
    Err(ConnectProblem::SignIn(message.into()).into())
}

fn try_agent(session: &Session, user: &str) {
    let Ok(mut agent) = session.agent() else {
        return;
    };
    if agent.connect().is_err() || agent.list_identities().is_err() {
        return;
    }
    // Servers hang up after about six tries; leave some for the key files
    // and the password.
    for identity in agent.identities().unwrap_or_default().iter().take(3) {
        if agent.userauth(user, identity).is_ok() {
            break;
        }
    }
    let _ = agent.disconnect();
}

/// Answers hidden prompts with the password, others with nothing.
struct Answer<'a>(&'a str);

impl KeyboardInteractivePrompt for Answer<'_> {
    fn prompt(&mut self, _: &str, _: &str, prompts: &[ssh2::Prompt]) -> Vec<String> {
        prompts
            .iter()
            .map(|prompt| if prompt.echo { "" } else { self.0 }.to_owned())
            .collect()
    }
}

/// The error behind an SFTP status, or a lost connection for anything the
/// session itself reports: after a timeout its state can't be trusted.
fn error(err: ssh2::Error) -> anyhow::Error {
    // Status codes of draft-ietf-secsh-filexfer.
    match err.code() {
        ErrorCode::SFTP(2 | 10) => RemoteError::NotFound.into(),
        ErrorCode::SFTP(3) => RemoteError::Denied.into(),
        ErrorCode::SFTP(11) => RemoteError::Exists.into(),
        ErrorCode::SFTP(_) => anyhow::anyhow!("The server refused: {}", err.message()),
        ErrorCode::Session(_) => RemoteError::Disconnected(err.message().to_owned()).into(),
    }
}

/// `Read`/`Write` on a remote file wrap the libssh2 error in an `io::Error`
/// and drop its code, so a failed transfer always costs the connection.
fn io_error(err: std::io::Error) -> anyhow::Error {
    match err.kind() {
        std::io::ErrorKind::NotFound => RemoteError::NotFound.into(),
        _ => RemoteError::Disconnected(err.to_string()).into(),
    }
}

impl SftpFs {
    fn entry(&mut self, path: &str, name: String, stat: &FileStat) -> RemoteEntry {
        let kind = if stat.file_type().is_symlink() {
            // Extra round trip, but only for links.
            let target = self.sftp.stat(Path::new(path));
            Kind::Link {
                to_dir: target.is_ok_and(|stat| stat.is_dir()),
            }
        } else if stat.is_dir() {
            Kind::Dir
        } else {
            Kind::File
        };
        RemoteEntry {
            name,
            kind,
            size: stat.size.unwrap_or(0),
            modified: stat
                .mtime
                .map(|secs| UNIX_EPOCH + Duration::from_secs(secs)),
        }
    }
}

impl RemoteFs for SftpFs {
    fn home(&mut self) -> Result<String> {
        let home = self.sftp.realpath(Path::new(".")).map_err(error)?;
        Ok(home.to_str().unwrap_or("/").to_owned())
    }

    fn list(&mut self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let mut handle = self.sftp.opendir(Path::new(dir)).map_err(error)?;
        let mut found = Vec::new();
        loop {
            match handle.readdir() {
                Ok((name, stat)) => {
                    // Not UTF-8: it couldn't be opened by the name shown.
                    if let Some(name) = name.to_str().filter(|name| valid_name(name)) {
                        found.push((name.to_owned(), stat));
                    }
                }
                Err(err) if err.code() == ErrorCode::Session(NO_MORE_FILES) => break,
                Err(err) => return Err(error(err)),
            }
        }
        drop(handle);
        Ok(found
            .into_iter()
            .map(|(name, stat)| self.entry(&super::fs::join(dir, &name), name, &stat))
            .collect())
    }

    fn stat(&mut self, path: &str) -> Result<RemoteEntry> {
        let stat = self.sftp.lstat(Path::new(path)).map_err(error)?;
        Ok(self.entry(path, leaf(path).to_owned(), &stat))
    }

    fn read(&mut self, path: &str, sink: Sink) -> Result<()> {
        let mut file = self.sftp.open(Path::new(path)).map_err(error)?;
        // libssh2 asks for a buffer this size in parallel pieces.
        let mut buffer = vec![0; CHUNK];
        loop {
            match file.read(&mut buffer).map_err(io_error)? {
                0 => return Ok(()),
                len => sink(&buffer[..len])?,
            }
        }
    }

    fn write(&mut self, path: &str, source: &mut dyn Read, replace: bool) -> Result<()> {
        let path = Path::new(path);
        let mut flags = OpenFlags::WRITE | OpenFlags::CREATE;
        flags |= if replace {
            OpenFlags::TRUNCATE
        } else {
            OpenFlags::EXCLUSIVE
        };
        let mut file = match self.sftp.open_mode(path, flags, 0o644, OpenType::File) {
            Ok(file) => file,
            // OpenSSH answers a plain "failure" for a name that's taken.
            Err(_) if !replace && self.sftp.lstat(path).is_ok() => {
                return Err(RemoteError::Exists.into());
            }
            Err(err) => return Err(error(err)),
        };
        let mut buffer = vec![0; CHUNK];
        loop {
            match source.read(&mut buffer).map_err(unwrap_canceled)? {
                0 => break,
                len => file.write_all(&buffer[..len]).map_err(io_error)?,
            }
        }
        // Where a full disk or quota shows up.
        file.close().map_err(error)
    }

    fn make_dir(&mut self, path: &str) -> Result<()> {
        let path = Path::new(path);
        match self.sftp.mkdir(path, 0o755) {
            Err(_) if self.sftp.lstat(path).is_ok() => Err(RemoteError::Exists.into()),
            made => made.map_err(error),
        }
    }

    fn remove_file(&mut self, path: &str) -> Result<()> {
        self.sftp.unlink(Path::new(path)).map_err(error)
    }

    fn remove_dir(&mut self, path: &str) -> Result<()> {
        self.sftp.rmdir(Path::new(path)).map_err(error)
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        let to = Path::new(to);
        if self.sftp.lstat(to).is_ok() {
            return Err(RemoteError::Exists.into());
        }
        // Without OVERWRITE, a file that lands there meanwhile is kept.
        let flags = RenameFlags::ATOMIC | RenameFlags::NATIVE;
        self.sftp
            .rename(Path::new(from), to, Some(flags))
            .map_err(error)
    }
}

/// `LIBSSH2_ERROR_FILE`, how the crate ends a directory listing.
const NO_MORE_FILES: i32 = -16;

/// The reader handed to `write` reports a cancel as an `io::Error` around
/// the real one; bring that back out.
pub(super) fn unwrap_canceled(err: std::io::Error) -> anyhow::Error {
    if err
        .get_ref()
        .is_some_and(|inner| inner.is::<crate::ops::OpCanceled>())
    {
        return anyhow::Error::new(crate::ops::OpCanceled);
    }
    anyhow::Error::new(err).context("reading the local file")
}

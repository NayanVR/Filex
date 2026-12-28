//! FTP and FTPS. Passive mode only: active mode needs the server to connect
//! back, which home routers and firewalls refuse.

use std::io::{Read, Write as _};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use suppaftp::list::{File, ListParser};
use suppaftp::rustls::client::WebPkiServerVerifier;
use suppaftp::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use suppaftp::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use suppaftp::rustls::{self, ClientConfig, DigitallySignedStruct, SignatureScheme};
use suppaftp::types::FileType;
use suppaftp::{FtpError, RustlsConnector, RustlsFtpStream, Status};

use super::address::{IMPLICIT_TLS_PORT, Scheme, Server};
use super::fs::{CHUNK, Kind, RemoteEntry, RemoteError, RemoteFs, Sink, join, leaf, valid_name};
use super::sftp::unwrap_canceled;
use super::trust::{self, Verdict};
use super::{ConnectProblem, SignIn, dial};

const TIMEOUT: Duration = Duration::from_secs(20);

pub struct FtpFs {
    stream: RustlsFtpStream,
    /// The server has `MLSD`: exact sizes, UTC times and types. Without it,
    /// `LIST` output is parsed, whose format is anyone's guess.
    mlsd: bool,
}

impl FtpFs {
    pub fn connect(
        server: &Server,
        sign_in: &SignIn,
        certificates: &std::path::Path,
    ) -> Result<Self> {
        let host = server.host.as_str();
        let tcp = dial(host, server.port, TIMEOUT)?;
        let refused = Arc::new(Mutex::new(None));
        let stream = match server.scheme {
            Scheme::Ftps => {
                let config = tls_config(server, sign_in, certificates, refused.clone())?;
                let tls = RustlsConnector::from(Arc::new(config));
                if server.port == IMPLICIT_TLS_PORT {
                    RustlsFtpStream::connect_secure_implicit_with_stream(tcp, tls, host)
                } else {
                    RustlsFtpStream::connect_with_stream(tcp)
                        .and_then(|plain| plain.into_secure(tls, host))
                }
            }
            _ => RustlsFtpStream::connect_with_stream(tcp),
        };
        // A certificate nobody approved fails the handshake; say so rather
        // than passing on whatever TLS error came of it.
        if let Some(problem) = refused.lock().unwrap_or_else(|e| e.into_inner()).take() {
            return Err(problem.into());
        }
        let stream = stream
            .map_err(|err| ConnectProblem::Failed(format!("Couldn’t connect: {}", say(&err))))?;
        let mut stream = stream.passive_stream_builder(|address| {
            let stream = std::net::TcpStream::connect_timeout(&address, TIMEOUT)
                .map_err(FtpError::ConnectionError)?;
            limit(&stream).map_err(FtpError::ConnectionError)?;
            Ok(stream)
        });
        // Servers behind a router often announce their private address.
        stream.set_passive_nat_workaround(true);

        let (user, password) = match (&*server.user, &sign_in.password) {
            ("", _) => ("anonymous", "anonymous@"),
            (user, Some(password)) => (user, password.as_str()),
            (_, None) => return Err(ConnectProblem::SignIn("Enter your password.".into()).into()),
        };
        if [user, password]
            .iter()
            .any(|text| text.contains(['\r', '\n']))
        {
            return Err(ConnectProblem::SignIn("That can’t be a password.".into()).into());
        }
        stream.login(user, password).map_err(|err| match err {
            FtpError::UnexpectedResponse(_) if server.user.is_empty() => {
                ConnectProblem::SignIn("This server needs a user name and password.".into())
            }
            FtpError::UnexpectedResponse(_) => {
                ConnectProblem::SignIn("The user name or password wasn’t accepted.".into())
            }
            err => ConnectProblem::Failed(format!("Couldn’t sign in: {}", say(&err))),
        })?;
        stream.transfer_type(FileType::Binary).map_err(error)?;
        let features = stream.feat().unwrap_or_default();
        let has = |name: &str| features.keys().any(|key| key.eq_ignore_ascii_case(name));
        let mlsd = has("MLSD") || has("MLST");
        if has("UTF8") {
            // Most servers with the feature are in UTF-8 already and some
            // refuse the command; names decode as UTF-8 either way.
            let _ = stream.opts("UTF8", Some("ON"));
        }
        Ok(Self { stream, mlsd })
    }

    /// The raw listing of `dir`, leaving it the working folder.
    fn list_lines(&mut self, dir: &str) -> Result<Vec<String>> {
        // By working folder rather than argument: `LIST a b` means two
        // things to some servers, and `-x` an option.
        self.stream.cwd(dir).map_err(error)?;
        if self.mlsd {
            match self.stream.mlsd(None) {
                Err(FtpError::UnexpectedResponse(_)) => self.mlsd = false,
                lines => return lines.map_err(error),
            }
        }
        self.stream.list(None).map_err(error)
    }
}

fn limit(stream: &std::net::TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))
}

/// The server's reply without the client library's wording around it.
fn say(err: &FtpError) -> String {
    match err {
        FtpError::UnexpectedResponse(reply) => {
            String::from_utf8_lossy(&reply.body).trim().to_owned()
        }
        err => err.to_string(),
    }
}

fn error(err: FtpError) -> anyhow::Error {
    match &err {
        FtpError::UnexpectedResponse(reply) => match reply.status {
            // "Not available" covers missing, taken and forbidden alike.
            Status::FileUnavailable => {
                let text = say(&err).to_ascii_lowercase();
                if ["denied", "permission", "not allowed", "read-only"]
                    .iter()
                    .any(|word| text.contains(word))
                {
                    RemoteError::Denied.into()
                } else if text.contains("exists") {
                    RemoteError::Exists.into()
                } else if [
                    "no such",
                    "not found",
                    "doesn't exist",
                    "does not exist",
                    "cannot find",
                ]
                .iter()
                .any(|word| text.contains(word))
                {
                    RemoteError::NotFound.into()
                } else {
                    anyhow::anyhow!("The server refused: {}", say(&err))
                }
            }
            // 421: "closing control connection", usually after idling.
            Status::NotAvailable => RemoteError::Disconnected(say(&err)).into(),
            _ => anyhow::anyhow!("The server refused: {}", say(&err)),
        },
        _ => RemoteError::Disconnected(say(&err)).into(),
    }
}

/// One listing line in whichever format it is in.
fn parse_line(line: &str, mlsd: bool) -> Option<RemoteEntry> {
    let line = line.trim_end_matches(['\r', '\n']);
    let file = if mlsd {
        // `cdir` and `pdir` are `.` and `..`, sometimes under their full
        // names. Unix links come as `OS.unix=slink:target`.
        let (facts, _) = line.split_once("; ").unwrap_or((line, ""));
        let kind = facts.split(';').find_map(|fact| {
            let (key, value) = fact.split_once('=')?;
            key.trim().eq_ignore_ascii_case("type").then_some(value)
        });
        if kind.is_some_and(|kind| {
            kind.eq_ignore_ascii_case("cdir") || kind.eq_ignore_ascii_case("pdir")
        }) {
            return None;
        }
        match kind {
            Some(kind) if kind.to_ascii_lowercase().starts_with("os.unix=s") => {
                ListParser::parse_mlsd(&line.replacen(kind, "link", 1))
            }
            _ => ListParser::parse_mlsd(line),
        }
        .ok()?
    } else {
        ListParser::parse_posix(line)
            .or_else(|_| ListParser::parse_dos(line))
            .ok()?
    };
    entry(&file)
}

fn entry(file: &File) -> Option<RemoteEntry> {
    valid_name(file.name()).then_some(())?;
    Some(RemoteEntry {
        name: file.name().to_owned(),
        kind: if file.is_directory() {
            Kind::Dir
        } else if file.is_symlink() {
            Kind::Link { to_dir: false }
        } else {
            Kind::File
        },
        size: file.size() as u64,
        modified: Some(file.modified()).filter(|&time| time != UNIX_EPOCH),
    })
}

impl RemoteFs for FtpFs {
    fn home(&mut self) -> Result<String> {
        self.stream.pwd().map_err(error)
    }

    fn list(&mut self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let lines = self.list_lines(dir)?;
        let mut entries: Vec<RemoteEntry> = lines
            .iter()
            .filter_map(|line| parse_line(line, self.mlsd))
            .collect();
        for entry in &mut entries {
            if let Kind::Link { to_dir } = &mut entry.kind {
                // Only a server knows where its links lead.
                *to_dir = self.stream.cwd(join(dir, &entry.name)).is_ok();
            }
        }
        Ok(entries)
    }

    /// Looks the entry up in its folder's listing: `MLST` is rare, and
    /// `SIZE` can't tell a folder from nothing.
    fn stat(&mut self, path: &str) -> Result<RemoteEntry> {
        if path == "/" {
            self.stream.cwd("/").map_err(error)?;
            return Ok(RemoteEntry {
                name: String::new(),
                kind: Kind::Dir,
                size: 0,
                modified: None::<SystemTime>,
            });
        }
        let name = leaf(path);
        let parent = path[..path.len() - name.len()].trim_end_matches('/');
        let parent = if parent.is_empty() { "/" } else { parent };
        let lines = self.list_lines(parent)?;
        let mut entry = lines
            .iter()
            .filter_map(|line| parse_line(line, self.mlsd))
            .find(|entry| entry.name == name)
            .ok_or(RemoteError::NotFound)?;
        if let Kind::Link { to_dir } = &mut entry.kind {
            *to_dir = self.stream.cwd(path).is_ok();
        }
        Ok(entry)
    }

    fn read(&mut self, path: &str, sink: Sink) -> Result<()> {
        let mut data = self.stream.retr_as_stream(path).map_err(error)?;
        let mut buffer = vec![0; CHUNK];
        loop {
            let len = data
                .read(&mut buffer)
                .map_err(|err| RemoteError::Disconnected(err.to_string()))?;
            if len == 0 {
                // The server's word that it sent everything: a data
                // connection that merely closes looks the same as the end.
                return data.finish().map_err(error);
            }
            sink(&buffer[..len])?;
        }
    }

    fn write(&mut self, path: &str, source: &mut dyn Read, replace: bool) -> Result<()> {
        // FTP can't say "only if new", so look first.
        if !replace && self.stat(path).is_ok() {
            return Err(RemoteError::Exists.into());
        }
        let mut data = self.stream.put_with_stream(path).map_err(error)?;
        // The library closes an upload in order only once something was
        // written. Without this, an empty file over TLS ends in a reset,
        // which the server may report as a failed upload.
        let _ = data.write(&[]);
        let mut buffer = vec![0; CHUNK];
        loop {
            match source.read(&mut buffer).map_err(unwrap_canceled)? {
                0 => return data.finish().map_err(error),
                len => data
                    .write_all(&buffer[..len])
                    .map_err(|err| RemoteError::Disconnected(err.to_string()))?,
            }
        }
    }

    fn make_dir(&mut self, path: &str) -> Result<()> {
        match self.stream.mkdir(path).map_err(error) {
            Err(_) if self.stat(path).is_ok() => Err(RemoteError::Exists.into()),
            made => made,
        }
    }

    fn remove_file(&mut self, path: &str) -> Result<()> {
        self.stream.rm(path).map_err(error)
    }

    fn remove_dir(&mut self, path: &str) -> Result<()> {
        // Some servers won't remove the folder a client is in.
        self.stream.cwd("/").map_err(error)?;
        self.stream.rmdir(path).map_err(error)
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        // Many servers replace silently.
        if self.stat(to).is_ok() {
            return Err(RemoteError::Exists.into());
        }
        self.stream.rename(from, to).map_err(error)
    }
}

type Refused = Arc<Mutex<Option<ConnectProblem>>>;

fn tls_config(
    server: &Server,
    sign_in: &SignIn,
    certificates: &std::path::Path,
    refused: Refused,
) -> Result<ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let inner =
        WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build()?;
    Ok(ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Approved {
            inner,
            server: server.clone(),
            approved: sign_in.approved.clone(),
            certificates: certificates.to_owned(),
            refused,
        }))
        .with_no_client_auth())
}

/// Accepts certificates a public authority vouches for, and beyond those
/// only the exact ones the user approved: most home servers sign their own.
/// Signatures are always checked, so knowing an approved certificate isn't
/// enough to pose as its server.
#[derive(Debug)]
struct Approved {
    inner: Arc<WebPkiServerVerifier>,
    server: Server,
    approved: Option<String>,
    certificates: std::path::PathBuf,
    refused: Refused,
}

impl ServerCertVerifier for Approved {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let vouched = self
            .inner
            .verify_server_cert(certificate, intermediates, name, ocsp, now);
        let Err(err) = vouched else {
            return vouched;
        };
        let fingerprint = trust::fingerprint(certificate);
        let (host, port) = (&self.server.host, self.server.port);
        let file = std::fs::read_to_string(&self.certificates).unwrap_or_default();
        let verdict = trust::check_certificate(&file, host, port, &fingerprint);
        if verdict == Verdict::Known {
            return Ok(ServerCertVerified::assertion());
        }
        if self.approved.as_deref() == Some(fingerprint.as_str()) {
            if let Err(err) =
                trust::remember_certificate(&self.certificates, host, port, &fingerprint)
            {
                tracing::warn!("couldn't save the approved certificate: {err:#}");
            }
            return Ok(ServerCertVerified::assertion());
        }
        *self.refused.lock().unwrap_or_else(|e| e.into_inner()) = Some(match verdict {
            Verdict::Changed => ConnectProblem::ChangedServer { fingerprint },
            _ => ConnectProblem::UnknownServer {
                fingerprint,
                kind: "certificate",
            },
        });
        Err(err)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner
            .verify_tls12_signature(message, certificate, signature)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner
            .verify_tls13_signature(message, certificate, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(line: &str, mlsd: bool) -> Option<(String, Kind, u64)> {
        parse_line(line, mlsd).map(|e| (e.name, e.kind, e.size))
    }

    #[test]
    fn mlsd_lines_parse_and_skip_the_folder_itself() {
        let file = |name: &str, size| Some((name.to_owned(), Kind::File, size));
        assert_eq!(
            seen("type=file;size=12;modify=20260102030405; a b;c.txt\r", true),
            file("a b;c.txt", 12)
        );
        assert_eq!(
            seen("Type=dir;Modify=20260102030405;UNIX.mode=0755; pub", true),
            Some(("pub".into(), Kind::Dir, 0))
        );
        assert_eq!(
            seen("type=OS.unix=slink:/x;size=3; link", true),
            Some(("link".into(), Kind::Link { to_dir: false }, 3))
        );
        for skipped in [
            "type=cdir;modify=20260102030405; /srv",
            "type=pdir; ..",
            "type=dir; .",
            "type=file;size=1; ../../evil",
        ] {
            assert_eq!(seen(skipped, true), None, "{skipped}");
        }
        let time = parse_line("type=file;modify=19700101000100; a", true).unwrap();
        assert_eq!(time.modified, Some(UNIX_EPOCH + Duration::from_secs(60)));
    }

    #[test]
    fn unix_and_windows_listings_parse() {
        assert_eq!(
            seen(
                "-rw-r--r--   1 ftp  staff  1234 Nov  5  2020 my file.txt",
                false
            ),
            Some(("my file.txt".into(), Kind::File, 1234))
        );
        assert_eq!(
            seen("drwxr-xr-x 2 1000 1000 4096 Jan 12 08:15 pub", false),
            Some(("pub".into(), Kind::Dir, 4096))
        );
        assert_eq!(
            seen("lrwxrwxrwx 1 0 0 4 Jan 12 2021 www -> /srv/www", false),
            Some(("www".into(), Kind::Link { to_dir: false }, 4))
        );
        assert_eq!(
            seen("10-19-20  03:19PM       <DIR>          pub", false),
            Some(("pub".into(), Kind::Dir, 0))
        );
        assert_eq!(
            seen("04-08-14  03:09PM                  403 readme.txt", false),
            Some(("readme.txt".into(), Kind::File, 403))
        );
        assert_eq!(seen("total 12", false), None);
        assert_eq!(seen("drwxr-xr-x 2 0 0 4096 Jan 12 08:15 ..", false), None);
    }
}

//! The behaviour suite over real sockets: OpenSSH's own server where the
//! machine has one, and a small FTP server kept here. Everything listens on
//! loopback, in temporary folders, with throwaway keys.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use suppaftp::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use suppaftp::rustls::{self, ServerConfig, ServerConnection, StreamOwned};

use super::address::{Scheme, Server};
use super::fs::{Kind, RemoteFs};
use super::ftp::FtpFs;
use super::session::{ConnectProblem, SignIn};
use super::sftp::{SftpFs, SshFiles};
use super::suite::behaves;

fn problem<T>(result: anyhow::Result<T>) -> ConnectProblem {
    match result {
        Ok(_) => panic!("should not connect"),
        Err(err) => match err.downcast_ref::<ConnectProblem>() {
            Some(problem) => problem.clone(),
            None => panic!("unexplained: {err:#}"),
        },
    }
}

struct Sshd {
    child: Child,
    server: Server,
    dir: tempfile::TempDir,
}

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn keygen(path: &Path, kind: &str, passphrase: &str) {
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", kind, "-N", passphrase, "-f"])
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success());
}

impl Sshd {
    /// `None` where there is no `sshd` to run.
    fn start() -> Option<Self> {
        let sshd = Path::new("/usr/sbin/sshd");
        if !sshd.exists() {
            eprintln!("no sshd here; skipped");
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        keygen(&at("host_ed25519"), "ed25519", "");
        keygen(&at("host_rsa"), "rsa", "");
        keygen(&at("user"), "ed25519", "");
        keygen(&at("locked"), "ed25519", "open sesame");
        std::fs::create_dir(at("base")).unwrap();
        let keys = ["user.pub", "locked.pub"].map(|k| std::fs::read_to_string(at(k)).unwrap());
        std::fs::write(at("authorized"), keys.concat()).unwrap();
        // Free now; nothing else on the machine is racing for it.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let config = format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {0}/host_rsa\n\
             HostKey {0}/host_ed25519\nAuthorizedKeysFile {0}/authorized\nPidFile none\n\
             StrictModes no\nUsePAM no\nPasswordAuthentication no\n\
             KbdInteractiveAuthentication no\nSubsystem sftp internal-sftp\n",
            dir.path().display()
        );
        std::fs::write(at("config"), config).unwrap();
        let child = Command::new(sshd)
            .arg("-D")
            .arg("-f")
            .arg(at("config"))
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < deadline, "sshd didn't start");
            std::thread::sleep(Duration::from_millis(20));
        }
        let user = Command::new("id").arg("-un").output().unwrap().stdout;
        Some(Self {
            child,
            server: Server {
                scheme: Scheme::Sftp,
                user: String::from_utf8(user).unwrap().trim().into(),
                host: "127.0.0.1".into(),
                port,
            },
            dir,
        })
    }

    fn files(&self, key: &str) -> SshFiles {
        SshFiles {
            known_hosts: self.dir.path().join("known_hosts"),
            keys: vec![self.dir.path().join(key)],
            agent: false,
        }
    }
}

#[test]
fn sftp_signs_in_carefully_and_behaves() {
    let Some(sshd) = Sshd::start() else {
        return;
    };
    let connect = |sign_in: &SignIn, key| SftpFs::connect(&sshd.server, sign_in, &sshd.files(key));

    // A stranger is a question, asked again until it is approved.
    let ask = problem(connect(&SignIn::default(), "user"));
    let ConnectProblem::UnknownServer { fingerprint, .. } = ask else {
        panic!("{ask:?}");
    };
    let shown = ["host_ed25519.pub", "host_rsa.pub"].map(|key| {
        let out = Command::new("ssh-keygen")
            .arg("-lf")
            .arg(sshd.dir.path().join(key))
            .output();
        String::from_utf8(out.unwrap().stdout).unwrap()
    });
    assert!(
        shown.iter().any(|line| line.contains(&fingerprint)),
        "as ssh prints it"
    );
    let wrong = SignIn {
        approved: Some("SHA256:other".into()),
        ..Default::default()
    };
    assert!(matches!(
        problem(connect(&wrong, "user")),
        ConnectProblem::UnknownServer { .. }
    ));
    let approved = SignIn {
        approved: Some(fingerprint),
        ..Default::default()
    };
    connect(&approved, "user").unwrap();

    // From here on it is known, and a key is enough.
    let mut fs = connect(&SignIn::default(), "user").unwrap();
    assert!(fs.home().unwrap().starts_with('/'));
    let base = sshd.dir.path().join("base").canonicalize().unwrap();
    behaves(&mut fs, base.to_str().unwrap());

    // Links: seen as links, followed for listing, removed alone.
    let target = sshd.dir.path().join("target");
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("keep"), b"x").unwrap();
    std::os::unix::fs::symlink(&target, base.join("link")).unwrap();
    let link = base.join("link");
    let link = link.to_str().unwrap();
    assert_eq!(fs.stat(link).unwrap().kind, Kind::Link { to_dir: true });
    assert_eq!(fs.list(link).unwrap().len(), 1);
    fs.remove_file(link).unwrap();
    assert!(target.join("keep").exists());

    // A locked key asks, refuses a wrong passphrase, takes the right one.
    let with = |password: Option<&str>| SignIn {
        password: password.map(Into::into),
        approved: None,
    };
    for password in [None, Some("nope")] {
        let asked = problem(connect(&with(password), "locked"));
        assert!(matches!(asked, ConnectProblem::SignIn(_)), "{asked:?}");
    }
    connect(&with(Some("open sesame")), "locked").unwrap();

    // Listed only by its RSA key, the server is asked for that one.
    let known = sshd.dir.path().join("known_hosts");
    let rsa = std::fs::read_to_string(sshd.dir.path().join("host_rsa.pub")).unwrap();
    let port = sshd.server.port;
    std::fs::write(&known, format!("[127.0.0.1]:{port} {rsa}")).unwrap();
    connect(&SignIn::default(), "user").unwrap();

    // An impostor's key stops everything, approval or not.
    let other = std::fs::read_to_string(sshd.dir.path().join("user.pub")).unwrap();
    std::fs::write(&known, format!("[127.0.0.1]:{port} {other}")).unwrap();
    assert!(matches!(
        problem(connect(&approved, "user")),
        ConnectProblem::ChangedServer { .. }
    ));
}

trait Wire: Read + Write + Send {}
impl<T: Read + Write + Send> Wire for T {}

/// Just enough of an FTP server, over a real folder.
struct FtpServer {
    server: Server,
    base: PathBuf,
    dir: tempfile::TempDir,
}

impl FtpServer {
    fn start(scheme: Scheme, mlsd: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap().join("base");
        std::fs::create_dir(&base).unwrap();
        let tls = (scheme == Scheme::Ftps).then(|| self_signed(dir.path()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let tls = tls.clone();
                std::thread::spawn(move || serve(stream, mlsd, tls));
            }
        });
        Self {
            server: Server {
                scheme,
                user: "me".into(),
                host: "127.0.0.1".into(),
                port,
            },
            base,
            dir,
        }
    }

    fn connect(&self, password: Option<&str>, approved: Option<&str>) -> anyhow::Result<FtpFs> {
        let sign_in = SignIn {
            password: password.map(Into::into),
            approved: approved.map(Into::into),
        };
        FtpFs::connect(&self.server, &sign_in, &self.dir.path().join("certs"))
    }
}

/// A certificate for nobody in particular, signed by itself.
fn self_signed(dir: &Path) -> Arc<ServerConfig> {
    let at = |name: &str| dir.join(name);
    let run = |args: &[&str]| {
        let done = Command::new("openssl")
            .current_dir(dir)
            .args(args)
            .stderr(Stdio::null())
            .status();
        assert!(done.unwrap().success(), "openssl {args:?}");
    };
    run(&[
        "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "key.pem", "-out", "cert.pem",
        "-days", "2", "-subj", "/CN=nas",
    ]);
    run(&[
        "x509", "-in", "cert.pem", "-outform", "DER", "-out", "cert.der",
    ]);
    run(&[
        "pkcs8", "-topk8", "-nocrypt", "-in", "key.pem", "-outform", "DER", "-out", "key.der",
    ]);
    let cert = CertificateDer::from(std::fs::read(at("cert.der")).unwrap());
    let key = PrivatePkcs8KeyDer::from(std::fs::read(at("key.der")).unwrap());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], PrivateKeyDer::Pkcs8(key))
        .unwrap();
    Arc::new(config)
}

fn secure(stream: TcpStream, tls: &Arc<ServerConfig>) -> Box<dyn Wire> {
    let connection = ServerConnection::new(tls.clone()).unwrap();
    Box::new(StreamOwned::new(connection, stream))
}

fn read_command(control: &mut dyn Wire) -> Option<String> {
    let mut line = Vec::new();
    let mut byte = [0];
    loop {
        control.read_exact(&mut byte).ok()?;
        match byte[0] {
            b'\n' => return String::from_utf8(line).ok(),
            b'\r' => {}
            other => line.push(other),
        }
    }
}

fn serve(stream: TcpStream, mlsd: bool, tls: Option<Arc<ServerConfig>>) -> Option<()> {
    let raw = stream.try_clone().ok()?;
    let mut control: Box<dyn Wire> = Box::new(stream);
    let mut cwd = PathBuf::from("/");
    let mut passive: Option<TcpListener> = None;
    let mut protect = false;
    let mut from = PathBuf::new();
    write!(control, "220 test\r\n").ok()?;
    loop {
        let line = read_command(control.as_mut())?;
        let (command, arg) = line.split_once(' ').unwrap_or((&line, ""));
        let path = cwd.join(arg);
        // What `std::fs` says, in FTP.
        let reply = |done: std::io::Result<()>| match done {
            Ok(()) => "250 done".to_owned(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                "550 No such file or directory".into()
            }
            Err(err) => format!("550 {err}"),
        };
        let mut data = |control: &mut dyn Wire, move_it: &mut dyn FnMut(&mut dyn Wire)| {
            write!(control, "150 go\r\n").ok()?;
            control.flush().ok()?;
            let (stream, _) = passive.take()?.accept().ok()?;
            match tls.as_ref().filter(|_| protect) {
                Some(tls) => {
                    let connection = ServerConnection::new(tls.clone()).ok()?;
                    let mut stream = StreamOwned::new(connection, stream);
                    // Like real servers: no handshake, no transfer.
                    while stream.conn.is_handshaking() {
                        if stream.conn.complete_io(&mut stream.sock).is_err() {
                            return Some("426 TLS handshake failed".to_owned());
                        }
                    }
                    move_it(&mut stream);
                    stream.conn.send_close_notify();
                    // The client may have closed already.
                    let _ = stream.flush();
                }
                None => move_it(&mut { stream }),
            }
            Some("226 sent".to_owned())
        };
        let answer = match command {
            "AUTH" => {
                write!(control, "234 go\r\n").ok()?;
                control = secure(raw.try_clone().ok()?, tls.as_ref()?);
                continue;
            }
            "PBSZ" => "200 ok".into(),
            "PROT" => {
                protect = arg == "P";
                "200 ok".into()
            }
            "USER" => "331 password?".into(),
            "PASS" if arg == "secret" => "230 in".into(),
            "PASS" => "530 Login incorrect".into(),
            "TYPE" => "200 ok".into(),
            "FEAT" if mlsd => "211-Features:\r\n MLSD\r\n UTF8\r\n211 End".into(),
            "FEAT" => "211-Features:\r\n SIZE\r\n211 End".into(),
            "OPTS" => "200 ok".into(),
            "PWD" => format!("257 \"{}\"", cwd.display()),
            "CWD" if path.is_dir() => {
                cwd = path;
                "250 ok".into()
            }
            "CWD" => "550 No such directory".into(),
            "PASV" => {
                let listener = TcpListener::bind("127.0.0.1:0").ok()?;
                let port = listener.local_addr().ok()?.port();
                passive = Some(listener);
                // A private address, as servers behind a router announce.
                format!("227 Passive (10,9,8,7,{},{})", port >> 8, port & 255)
            }
            "MLSD" | "LIST" => {
                let mut lines = String::new();
                for entry in std::fs::read_dir(&cwd).ok()?.flatten() {
                    let (meta, name) = (entry.metadata().ok()?, entry.file_name());
                    let (dir, len, name) = (meta.is_dir(), meta.len(), name.to_str()?.to_owned());
                    lines += &if mlsd {
                        let kind = if dir { "dir" } else { "file" };
                        format!("type={kind};size={len};modify=20260102030405; {name}\r\n")
                    } else {
                        let kind = if dir { 'd' } else { '-' };
                        format!("{kind}rw-r--r-- 1 me us {len} Jan 02 2026 {name}\r\n")
                    };
                }
                data(control.as_mut(), &mut |out| {
                    out.write_all(lines.as_bytes()).unwrap();
                })?
            }
            "RETR" => match std::fs::read(&path) {
                Ok(bytes) => data(control.as_mut(), &mut |out| {
                    let _ = out.write_all(&bytes);
                })?,
                Err(err) => reply(Err(err)),
            },
            "STOR" => {
                let mut bytes = Vec::new();
                let mut got = Ok(0);
                let done = data(control.as_mut(), &mut |from| {
                    got = from.read_to_end(&mut bytes);
                })?;
                std::fs::write(&path, bytes).ok()?;
                // Like real servers: a reset is a failed upload.
                got.map_or_else(|err| format!("426 {err}"), |_| done)
            }
            "DELE" => reply(std::fs::remove_file(&path)),
            "RMD" => reply(std::fs::remove_dir(&path)),
            "MKD" => match std::fs::create_dir(&path) {
                Ok(()) => format!("257 \"{arg}\" made"),
                err => reply(err),
            },
            "RNFR" => {
                from = path;
                "350 to?".into()
            }
            "RNTO" => reply(std::fs::rename(&from, &path)),
            "QUIT" => return None,
            _ => "502 what?".into(),
        };
        write!(control, "{answer}\r\n").ok()?;
        control.flush().ok()?;
    }
}

#[test]
fn ftp_behaves_with_both_kinds_of_listing() {
    for mlsd in [true, false] {
        let ftp = FtpServer::start(Scheme::Ftp, mlsd);
        for password in [None, Some("wrong")] {
            let asked = problem(ftp.connect(password, None));
            assert!(matches!(asked, ConnectProblem::SignIn(_)), "{asked:?}");
        }
        let mut fs = ftp.connect(Some("secret"), None).unwrap();
        assert_eq!(fs.home().unwrap(), "/");
        behaves(&mut fs, ftp.base.to_str().unwrap());
    }
}

#[test]
fn ftps_asks_about_a_certificate_nobody_vouches_for() {
    if Command::new("openssl").arg("version").output().is_err() {
        eprintln!("no openssl here; skipped");
        return;
    }
    let ftp = FtpServer::start(Scheme::Ftps, true);
    let ask = problem(ftp.connect(Some("secret"), None));
    let ConnectProblem::UnknownServer { fingerprint, kind } = ask else {
        panic!("{ask:?}");
    };
    assert_eq!(kind, "certificate");
    ftp.connect(Some("secret"), Some(&fingerprint)).unwrap();
    // Approved once, known from then on, for files as well as commands.
    let mut fs = ftp.connect(Some("secret"), None).unwrap();
    behaves(&mut fs, ftp.base.to_str().unwrap());
    // An empty upload must still end in order, or the server may see a reset
    // (a race, seen on Linux only).
    for n in 0..20 {
        let path = ftp.base.join(format!("empty-{n}"));
        fs.write(path.to_str().unwrap(), &mut std::io::empty(), false)
            .unwrap();
        std::fs::remove_file(path).unwrap();
    }
    // Another certificate at the same address needs its own approval.
    std::fs::write(
        ftp.dir.path().join("certs"),
        format!("127.0.0.1:{} SHA256:other\n", ftp.server.port),
    )
    .unwrap();
    assert!(matches!(
        problem(ftp.connect(Some("secret"), Some("SHA256:other"))),
        ConnectProblem::ChangedServer { fingerprint: ref now } if *now == fingerprint
    ));
    ftp.connect(Some("secret"), Some(&fingerprint)).unwrap();
}

#[test]
fn nobody_there_is_explained() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let server = Server {
        scheme: Scheme::Ftp,
        user: String::new(),
        host: "127.0.0.1".into(),
        port,
    };
    let failed = problem(FtpFs::connect(&server, &SignIn::default(), Path::new("")));
    assert!(matches!(failed, ConnectProblem::Failed(text) if text.contains("127.0.0.1")));
}

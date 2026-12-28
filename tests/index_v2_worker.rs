//! The builder is a real child process so allocator lifetime and owner death
//! behave the same way here as in an installed daemon.
use filex::catalog::segment::{Identity, Record, Root, Segment};
use std::{
    fs::File,
    io::Write,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Worker(Child);
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(input: &Path, output: &Path) -> Worker {
    Worker(
        Command::new(env!("CARGO_BIN_EXE_filex-indexd"))
            .arg("--build-segment")
            .arg(input)
            .arg(output)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    )
}

fn input(path: &Path, records: impl IntoIterator<Item = Record>) {
    let mut file = std::io::BufWriter::new(File::create(path).unwrap());
    let roots = vec![Root {
        id: 1,
        path: "/fixture".into(),
        device: 0,
    }];
    serde_json::to_writer(
        &mut file,
        &serde_json::json!({
            "version": 4,
            "sequence": 7,
            "roots": roots,
            "tombstones": null,
            "segment_format": String::from_utf8_lossy(filex::catalog::storage::SEGMENT_FORMAT),
        }),
    )
    .unwrap();
    writeln!(file).unwrap();
    for record in records {
        filex::daemon::builder::write_record(&mut file, &record).unwrap();
    }
    file.flush().unwrap();
}

fn record(id: u64) -> Record {
    Record {
        id,
        parent: if id == 1 { 0 } else { 1 },
        root: 1,
        name: format!("file-{id}.txt").into_bytes(),
        flags: u8::from(id == 1),
        identity: Identity {
            key: id,
            ..Default::default()
        },
        size: Some(id),
        mtime: Some(0),
    }
}

#[test]
fn child_build_sorts_preserved_ids_and_produces_a_valid_segment() {
    let directory = tempfile::tempdir().unwrap();
    let request = directory.path().join("input with spaces");
    let output = directory.path().join("output.fx2");
    input(&request, [record(3), record(1), record(2)]);
    let mut worker = spawn(&request, &output);
    // Child::wait closes its own stdin handle; keep the owner's lifetime pipe
    // outside Child while waiting for a successful build.
    let _owner_lifetime = worker.0.stdin.take();
    assert!(worker.0.wait().unwrap().success());
    let segment = unsafe { Segment::open(&output) }.unwrap();
    assert_eq!(segment.sequence, 7);
    assert_eq!(segment.len(), 3);
    assert_eq!(segment.child(1, b"file-2.txt"), Some(1));
}

#[test]
fn child_exits_when_the_owner_lifetime_pipe_closes() {
    let directory = tempfile::tempdir().unwrap();
    let request = directory.path().join("input");
    let output = directory.path().join("output.fx2");
    input(&request, (1..=20_000).map(record));
    let mut worker = spawn(&request, &output);
    drop(worker.0.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = worker.0.try_wait().unwrap() {
            assert!(!status.success());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "orphaned segment worker did not exit"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Regression: the app starts the daemon from a macOS dispatch worker, which
/// blocks every signal. The daemon inherited that mask and ignored SIGTERM.
#[cfg(unix)]
#[test]
fn sigterm_stops_a_daemon_started_with_signals_blocked() {
    let data = tempfile::tempdir().unwrap();
    let root = data.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let index = data.path().join("index");
    let mut daemon = std::process::Command::new(env!("CARGO_BIN_EXE_filex-indexd"));
    daemon.arg("--data-dir").arg(&index).arg(&root);
    daemon
        .env("HOME", data.path())
        .env("XDG_DATA_HOME", data.path());
    // On its own thread, so the mask doesn't outlive the spawn.
    let mut child = std::thread::spawn(move || {
        // SAFETY: changes only this thread's mask.
        unsafe {
            let mut all: libc::sigset_t = std::mem::zeroed();
            libc::sigfillset(&mut all);
            libc::pthread_sigmask(libc::SIG_SETMASK, &all, std::ptr::null_mut());
        }
        daemon.spawn().unwrap()
    })
    .join()
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !index.join("endpoint.json").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    // SAFETY: signals the child just spawned, not yet reaped.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("the daemon ignored SIGTERM");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

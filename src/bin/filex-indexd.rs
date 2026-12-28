//! Persistent per-user v2 daemon. Supervised by launchd/systemd or started by
//! the client. Windows runs with the interactive user's filesystem permissions.
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "--build-segment") {
        args.next();
        let input = args
            .next()
            .ok_or_else(|| anyhow::anyhow!("missing build input"))?;
        let output = args
            .next()
            .ok_or_else(|| anyhow::anyhow!("missing build output"))?;
        anyhow::ensure!(args.next().is_none(), "unexpected segment worker argument");
        return match filex::daemon::builder::run_worker(input.as_ref(), output.as_ref()) {
            Err(error) if error.is::<filex::daemon::builder::WorkerSkew>() => {
                eprintln!("Error: {error:#}");
                std::process::exit(filex::daemon::builder::WORKER_SKEW_EXIT);
            }
            result => result,
        };
    }
    let mut directory = filex::daemon::ipc::default_directory();
    let mut roots = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            println!("Usage: filex-indexd [--user] [--data-dir DIRECTORY] [ROOT ...]");
            return Ok(());
        }
        if arg == "--user" {
            continue;
        }
        if arg == "--data-dir" {
            directory = args
                .next()
                .ok_or_else(|| anyhow::anyhow!("--data-dir needs a path"))?
                .into();
        } else {
            anyhow::ensure!(
                !arg.to_string_lossy().starts_with('-'),
                "unknown daemon option: {}",
                arg.to_string_lossy()
            );
            roots.push(std::path::PathBuf::from(arg));
        }
    }
    if roots.is_empty() {
        if let Some(path) = filex::settings::default_settings_file()
            && let Ok(settings) = filex::settings::Settings::load(&path)
        {
            roots = settings.roots;
        }
        if roots.is_empty() {
            roots = filex::drives::default_index_roots();
        }
    }
    let _log = filex::diagnostics::logging::init_in("filex-indexd", None);
    filex::diagnostics::telemetry::install_panic_hook("filex-indexd");
    // Owner only: the `--build-segment` worker returned above. It is
    // single-threaded work (`compile` on main), so a panic already ends it
    // with exit 101, which `builder::run_process` reports as a failed build.
    filex::daemon::exit_on_panic();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    // launchd/systemd stop, logout and upgrades all send SIGTERM. Registering
    // a handler also replaces an ignored disposition inherited across exec,
    // which would otherwise leave SIGKILL — and a WAL replay — as the only stop.
    // The mask is inherited too: the app starts the daemon from a dispatch
    // worker, and macOS blocks every signal there.
    // SAFETY: plain libc calls on a local, initialized set. Threads spawned
    // later inherit this one's mask.
    #[cfg(unix)]
    unsafe {
        let mut stops: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut stops);
        libc::sigaddset(&mut stops, libc::SIGTERM);
        libc::sigaddset(&mut stops, libc::SIGINT);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &stops, std::ptr::null_mut());
    }
    #[cfg(unix)]
    for signal in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        signal_hook::flag::register(signal, stop.clone())?;
    }
    filex::daemon::server::run(&directory, roots, stop)
}

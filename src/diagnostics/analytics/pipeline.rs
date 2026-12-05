//! The delivery worker: one background thread owns the buffer, batches
//! events, retries with backoff, caps per-event volume, summarizes the
//! session, and spools unsent events to disk at quit.
//!
//! Nothing here runs on the UI thread. `track` is a channel send. HTTP
//! only happens on this worker.
//!
//! **Spool.** Quit never waits on the network. At shutdown the worker
//! writes whatever is unsent (including `app_session_ended`) to
//! `<data_local_dir>/filex/analytics-spool.jsonl`, and the next run sends
//! it first. That also keeps the events of a session that ended offline.
//! Opting out deletes the spool ([`super::disable`]).

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::catalog::{AppSessionEnded, UsageSummary};
use super::event::Event;
use super::schema::Tally;
use super::wire::{self, Identity, Pending, SuperProps};

/// What one POST achieved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostOutcome {
    /// 2xx: the batch is PostHog's now.
    Delivered,
    /// Offline, timeout, 429 or 5xx: keep the events and try later.
    Retry,
    /// Any other 4xx: the batch will never be accepted, so drop it.
    Reject,
}

/// Sends one batch body. Implemented over `ureq` in `client.rs`, by
/// [`LogTransport`] for local development, and by a recorder in tests.
pub trait Transport: Send + Sync {
    fn post(&self, body: &Value) -> PostOutcome;
}

/// Writes each batch to the log instead of the network
/// (`FILEX_ANALYTICS=log`), so events can be inspected with no PostHog
/// project: `RUST_LOG=filex=info` shows every batch.
pub struct LogTransport;

impl Transport for LogTransport {
    fn post(&self, body: &Value) -> PostOutcome {
        for event in body["batch"].as_array().into_iter().flatten() {
            tracing::info!(
                target: "filex::analytics_log",
                "{} {}",
                event["event"].as_str().unwrap_or("?"),
                event["properties"]
            );
        }
        PostOutcome::Delivered
    }
}

/// Tunables, overridable in tests.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Flush once this many events are buffered.
    pub batch: usize,
    /// Flush at least this often while events are waiting.
    pub interval: Duration,
    /// Oldest events are dropped past this (memory and spool bound).
    pub max_buffer: usize,
    /// Emit a `usage_summary` this often.
    pub summary_every: Duration,
    /// Upper bound for retry backoff.
    pub max_backoff: Duration,
    /// Most events of one name per session; the rest are counted in the
    /// summary's `dropped`. A guard against a bug spending the quota.
    pub max_per_event: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            batch: 20,
            interval: Duration::from_secs(30),
            max_buffer: 1_000,
            summary_every: Duration::from_secs(30 * 60),
            max_backoff: Duration::from_secs(5 * 60),
            max_per_event: 2_000,
        }
    }
}

pub enum Msg {
    Event(Box<Pending>),
    /// Bump a named counter (one keyboard shortcut) reported in aggregate.
    Count(&'static str),
    /// Flush now; replies whether the buffer emptied.
    Flush(Sender<bool>),
}

/// Shared, immutable facts the worker and synchronous senders (crash
/// drain, feedback) need.
pub struct Shared {
    pub transport: Arc<dyn Transport>,
    pub identity: Identity,
    pub sup: SuperProps,
    /// Where unsent events wait between runs; `None` disables spooling.
    pub spool: Option<PathBuf>,
}

impl Shared {
    /// POST these events right now, on the calling thread.
    pub fn send_now(&self, pending: &[Pending]) -> PostOutcome {
        let events = pending
            .iter()
            .map(|p| wire::wire_event(p, &self.identity, &self.sup))
            .collect();
        self.transport
            .post(&wire::batch_body(events, chrono::Utc::now()))
    }
}

/// `<data_local_dir>/filex/analytics-spool.jsonl`.
pub fn default_spool_path() -> Option<PathBuf> {
    Some(
        dirs::data_local_dir()?
            .join("filex")
            .join("analytics-spool.jsonl"),
    )
}

/// Events recorded by a process that never sends (the picker), next to
/// `spool`: `analytics-pending.jsonl`. A worker with a spool takes it too.
pub fn pending_path(spool: &Path) -> PathBuf {
    spool.with_file_name("analytics-pending.jsonl")
}

/// The pending file stops growing past this, in case the main app never
/// runs again to send it.
const PENDING_MAX_BYTES: u64 = 256 * 1024;

/// Append one wire event as a JSON line. Each call is a single small
/// `O_APPEND` write, so concurrent pickers don't interleave lines.
pub fn append_pending(path: &Path, event: &Value) {
    use std::io::Write as _;
    if std::fs::metadata(path).is_ok_and(|m| m.len() > PENDING_MAX_BYTES) {
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(format!("{event}\n").as_bytes());
    }
}

/// Read and delete the spool: one wire event per line. A torn or corrupt
/// line is skipped. Assumes the file is only ever written by
/// [`write_spool`] of this or an earlier build.
pub fn take_spool(path: &Path) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let _ = std::fs::remove_file(path);
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["event"].is_string())
        .collect()
}

/// Write unsent wire events as JSON lines, replacing any previous spool
/// (the worker took it at start, so nothing is lost). Writes to a temp
/// file and renames, so a crash mid-write leaves the old file or none.
fn write_spool(path: &Path, events: &VecDeque<Value>) {
    if events.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let mut text = String::new();
    for event in events {
        text.push_str(&event.to_string());
        text.push('\n');
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("jsonl.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// The worker's state. It sits behind a mutex that the worker never holds
/// across a POST, so quit ([`finish`]) and opt-out ([`stop`]) take it
/// immediately even while a request hangs on a dead network.
pub struct Worker {
    shared: Arc<Shared>,
    limits: Limits,
    buf: VecDeque<Value>,
    /// The batch currently being POSTed (taken out of `buf`).
    inflight: Vec<Value>,
    /// Set by [`finish`] or [`stop`]: the worker exits and touches nothing.
    stopped: bool,
    /// Events sent per name this session.
    events: BTreeMap<&'static str, u64>,
    /// Events dropped by `max_per_event` since the last summary.
    dropped: BTreeMap<&'static str, u64>,
    /// Counters since the last summary.
    counters: BTreeMap<&'static str, u64>,
    started: Instant,
    last_summary: Instant,
    /// Last flush attempt, which paces the `interval` flush.
    last_flush: Instant,
    retry_at: Option<Instant>,
    backoff: Duration,
}

pub type State = Arc<Mutex<Worker>>;

fn lock(state: &Mutex<Worker>) -> MutexGuard<'_, Worker> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

impl Worker {
    pub fn new(shared: Arc<Shared>, limits: Limits) -> State {
        let now = Instant::now();
        Arc::new(Mutex::new(Worker {
            shared,
            backoff: Duration::from_secs(5).min(limits.max_backoff),
            limits,
            buf: VecDeque::new(),
            inflight: Vec::new(),
            stopped: false,
            events: BTreeMap::new(),
            dropped: BTreeMap::new(),
            counters: BTreeMap::new(),
            started: now,
            last_summary: now,
            last_flush: now,
            retry_at: None,
        }))
    }
}

/// Run the worker until [`finish`]/[`stop`] or the channel closes. A
/// closed channel means sharing was turned off: the buffer is discarded,
/// not spooled. Events are batched: sent when `batch` are waiting or
/// `interval` after the last flush, never one request per event.
pub fn run(rx: Receiver<Msg>, state: State) {
    let spool = lock(&state).shared.spool.clone();
    let mut spooled = spool.as_deref().map(take_spool).unwrap_or_default();
    if let Some(spool) = spool.as_deref() {
        spooled.extend(take_spool(&pending_path(spool)));
    }
    {
        let mut w = lock(&state);
        for event in spooled.into_iter().rev() {
            w.buf.push_front(event);
        }
    }
    loop {
        let wait = {
            let w = lock(&state);
            if w.stopped {
                return;
            }
            if w.buf.is_empty() {
                w.limits.interval
            } else {
                w.limits.interval.saturating_sub(w.last_flush.elapsed())
            }
        };
        let msg = rx.recv_timeout(wait);
        let mut reply = None;
        let due = {
            let mut w = lock(&state);
            if w.stopped {
                return;
            }
            let mut due = false;
            match msg {
                Ok(Msg::Event(pending)) => {
                    w.push(*pending);
                    due = w.buf.len() >= w.limits.batch;
                }
                Ok(Msg::Count(key)) => *w.counters.entry(key).or_default() += 1,
                Ok(Msg::Flush(r)) => reply = Some(r),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if w.last_summary.elapsed() >= w.limits.summary_every {
                w.usage_summary();
            }
            due || (!w.buf.is_empty() && w.last_flush.elapsed() >= w.limits.interval)
        };
        if let Some(reply) = reply {
            let _ = reply.send(flush(&state, true));
        } else if due {
            flush(&state, false);
        }
    }
}

/// Send buffered events in batches. Respects the backoff window unless
/// `force`. The lock is released during each POST. Returns whether the
/// buffer is now empty.
pub fn flush(state: &Mutex<Worker>, force: bool) -> bool {
    loop {
        let (batch, shared) = {
            let mut w = lock(state);
            w.last_flush = Instant::now();
            if w.stopped || !w.inflight.is_empty() {
                return false;
            }
            if w.buf.is_empty() {
                return true;
            }
            if !force && w.retry_at.is_some_and(|at| Instant::now() < at) {
                return false;
            }
            let n = w.buf.len().min(w.limits.batch.max(1));
            let batch: Vec<Value> = w.buf.drain(..n).collect();
            w.inflight = batch.clone();
            (batch, w.shared.clone())
        };
        let outcome = shared
            .transport
            .post(&wire::batch_body(batch, chrono::Utc::now()));
        let mut w = lock(state);
        let batch = std::mem::take(&mut w.inflight);
        if w.stopped {
            return false;
        }
        match outcome {
            PostOutcome::Delivered | PostOutcome::Reject => {
                w.retry_at = None;
                w.backoff = Duration::from_secs(5).min(w.limits.max_backoff);
            }
            PostOutcome::Retry => {
                for event in batch.into_iter().rev() {
                    w.buf.push_front(event);
                }
                while w.buf.len() > w.limits.max_buffer {
                    w.buf.pop_front();
                }
                w.retry_at = Some(Instant::now() + w.backoff);
                w.backoff = (w.backoff * 2).min(w.limits.max_backoff);
                return false;
            }
        }
    }
}

/// Quit: add `app_session_ended` and spool everything unsent, including a
/// batch still in flight, on the calling thread. Local disk only, never
/// waits on the network. Returns whether this call did it.
pub fn finish(state: &Mutex<Worker>) -> bool {
    let mut w = lock(state);
    if w.stopped {
        return false;
    }
    w.stopped = true;
    w.session_ended();
    // ponytail: an in-flight batch that still lands is resent next launch
    // (same event uuids). One duplicate batch at quit is the ceiling; track
    // delivered uuids in the spool if that ever shows up in the numbers.
    let mut unsent: VecDeque<Value> = w.inflight.drain(..).collect();
    unsent.extend(w.buf.drain(..));
    if let Some(path) = w.shared.spool.clone() {
        write_spool(&path, &unsent);
    }
    true
}

/// Opt-out: discard everything without spooling. Never blocks on a POST.
pub fn stop(state: &Mutex<Worker>) {
    let mut w = lock(state);
    w.stopped = true;
    w.buf.clear();
    w.inflight.clear();
}

impl Worker {
    fn push(&mut self, pending: Pending) {
        let name = pending.event.name;
        let sent = self.events.entry(name).or_default();
        if *sent >= self.limits.max_per_event {
            *self.dropped.entry(name).or_default() += 1;
            return;
        }
        *sent += 1;
        let wire = wire::wire_event(&pending, &self.shared.identity, &self.shared.sup);
        tracing::debug!(target: "filex::analytics_log", "queued {name} {}", wire["properties"]);
        self.buf.push_back(wire);
        while self.buf.len() > self.limits.max_buffer {
            self.buf.pop_front();
        }
    }

    fn take_tallies(&mut self) -> (Tally<&'static str>, Tally<&'static str>) {
        let counters = Tally(std::mem::take(&mut self.counters).into_iter().collect());
        let dropped = Tally(std::mem::take(&mut self.dropped).into_iter().collect());
        (counters, dropped)
    }

    fn usage_summary(&mut self) {
        let (counters, dropped) = self.take_tallies();
        let event = UsageSummary {
            duration_s: self.started.elapsed().as_secs(),
            since_last_summary_s: self.last_summary.elapsed().as_secs(),
            counters,
            dropped,
        };
        self.last_summary = Instant::now();
        self.push(Pending::new(Event::typed(&event), wire::random_bytes()));
    }

    fn session_ended(&mut self) {
        let (counters, dropped) = self.take_tallies();
        let event = AppSessionEnded {
            duration_s: self.started.elapsed().as_secs(),
            events: Tally(self.events.iter().map(|(k, v)| (*k, *v)).collect()),
            counters,
            dropped,
        };
        self.push(Pending::new(Event::typed(&event), wire::random_bytes()));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::mpsc::channel;

    /// Records bodies; answers from a script, then `Delivered`.
    #[derive(Default)]
    pub struct Recorder {
        pub bodies: Mutex<Vec<Value>>,
        pub script: Mutex<VecDeque<PostOutcome>>,
    }

    impl Transport for Recorder {
        fn post(&self, body: &Value) -> PostOutcome {
            self.bodies.lock().unwrap().push(body.clone());
            self.script
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(PostOutcome::Delivered)
        }
    }

    impl Recorder {
        pub fn events(&self) -> Vec<Value> {
            self.bodies
                .lock()
                .unwrap()
                .iter()
                .flat_map(|b| b["batch"].as_array().cloned().unwrap_or_default())
                .collect()
        }
    }

    pub fn shared(transport: Arc<Recorder>, spool: Option<PathBuf>) -> Arc<Shared> {
        Arc::new(Shared {
            transport,
            identity: Identity {
                distinct_id: "install".into(),
                session_id: "session".into(),
            },
            sup: SuperProps {
                app: "filex",
                version: "0.0.0",
            },
            spool,
        })
    }

    fn quick() -> Limits {
        Limits {
            batch: 2,
            interval: Duration::from_millis(10),
            max_buffer: 3,
            summary_every: Duration::from_secs(3600),
            max_backoff: Duration::from_millis(1),
            max_per_event: 100,
        }
    }

    fn pending(name: &'static str) -> Box<Pending> {
        Box::new(Pending::new(Event::raw(name), [0; 10]))
    }

    fn worker(rec: &Arc<Recorder>, limits: Limits) -> State {
        let state = Worker::new(shared(rec.clone(), None), limits);
        lock(&state).backoff = Duration::from_millis(1);
        state
    }

    /// Run a worker on a thread; returns its sender and join handle.
    fn spawn(state: &State) -> (Sender<Msg>, std::thread::JoinHandle<()>) {
        let (tx, rx) = channel();
        let state = state.clone();
        (tx, std::thread::spawn(move || run(rx, state)))
    }

    fn flushed(tx: &Sender<Msg>) -> bool {
        let (reply, done) = channel();
        tx.send(Msg::Flush(reply)).unwrap();
        done.recv().unwrap()
    }

    fn names(events: &[Value]) -> Vec<&str> {
        events.iter().filter_map(|e| e["event"].as_str()).collect()
    }

    #[test]
    fn pending_events_are_sent_by_the_next_worker() {
        let dir = tempfile::tempdir().unwrap();
        let spool = dir.path().join("spool.jsonl");
        let pending = pending_path(&spool);
        append_pending(&pending, &serde_json::json!({"event": "picker_closed"}));
        append_pending(&pending, &serde_json::json!({"event": "picker_closed"}));
        let rec = Arc::new(Recorder::default());
        let state = Worker::new(shared(rec.clone(), Some(spool)), quick());
        let (tx, worker) = spawn(&state);
        assert!(flushed(&tx));
        drop(tx);
        worker.join().unwrap();
        assert_eq!(names(&rec.events()), ["picker_closed", "picker_closed"]);
        assert!(!pending.exists());
    }

    #[test]
    fn shutdown_spools_instead_of_posting_and_next_run_sends_it() {
        let dir = tempfile::tempdir().unwrap();
        let spool = dir.path().join("spool.jsonl");
        // An offline network: nothing may be posted at shutdown anyway.
        let rec = Arc::new(Recorder::default());
        rec.script.lock().unwrap().extend([PostOutcome::Retry; 8]);
        let limits = Limits {
            interval: Duration::from_secs(60),
            batch: 50,
            ..quick()
        };
        let first = Worker::new(shared(rec.clone(), Some(spool.clone())), limits.clone());
        let (tx, handle) = spawn(&first);
        tx.send(Msg::Event(pending("folder_opened"))).unwrap();
        tx.send(Msg::Count("filex::GoUp")).unwrap();
        tx.send(Msg::Count("filex::GoUp")).unwrap();
        assert!(!flushed(&tx), "offline: the event stays buffered");
        assert!(finish(&first));
        drop(tx);
        handle.join().unwrap();
        // Offline the whole run: everything unsent is on disk now.
        let spooled = std::fs::read_to_string(&spool).unwrap();
        assert_eq!(spooled.lines().count(), 2, "{spooled}");

        // Next run: the spool goes out first, then the file is gone.
        let rec2 = Arc::new(Recorder::default());
        let second = Worker::new(shared(rec2.clone(), Some(spool.clone())), limits);
        let (tx, handle) = spawn(&second);
        assert!(flushed(&tx));
        drop(tx);
        handle.join().unwrap();
        let events = rec2.events();
        assert_eq!(names(&events), ["folder_opened", "app_session_ended"]);
        let summary = &events[1]["properties"];
        assert_eq!(summary["counters"]["filex::GoUp"], 2);
        assert_eq!(summary["events"]["folder_opened"], 1);
        assert!(!spool.exists());
    }

    #[test]
    fn revoked_consent_discards_instead_of_spooling() {
        let dir = tempfile::tempdir().unwrap();
        let spool = dir.path().join("spool.jsonl");
        let rec = Arc::new(Recorder::default());
        rec.script.lock().unwrap().extend([PostOutcome::Retry; 8]);
        let limits = Limits {
            batch: 50,
            ..quick()
        };
        let (tx, handle) = spawn(&Worker::new(shared(rec, Some(spool.clone())), limits));
        tx.send(Msg::Event(pending("a"))).unwrap();
        drop(tx);
        handle.join().unwrap();
        assert!(!spool.exists());
    }

    #[test]
    fn corrupt_spool_lines_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let spool = dir.path().join("spool.jsonl");
        std::fs::write(&spool, "{\"event\":\"a\"}\n{torn\n{\"no_event\":1}\n").unwrap();
        assert_eq!(names(&take_spool(&spool)), ["a"]);
        assert!(!spool.exists());
    }

    #[test]
    fn retry_keeps_events_and_reject_drops_them() {
        let rec = Arc::new(Recorder::default());
        rec.script
            .lock()
            .unwrap()
            .extend([PostOutcome::Retry, PostOutcome::Reject]);
        // Driven directly, not through timers, so a slow runner can't
        // reorder the two attempts.
        let state = worker(&rec, quick());
        lock(&state).push(*pending("a"));
        assert!(!flush(&state, true), "a retry keeps the event");
        assert_eq!(names(lock(&state).buf.make_contiguous()), ["a"]);
        assert!(flush(&state, true), "a reject drops it");
        let bodies = rec.bodies.lock().unwrap();
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0]["batch"][0]["event"], "a");
        assert_eq!(bodies[1]["batch"][0]["event"], "a");
    }

    #[test]
    fn buffer_is_bounded_dropping_oldest() {
        let rec = Arc::new(Recorder::default());
        let state = worker(&rec, quick());
        for name in ["e1", "e2", "e3", "e4", "e5"] {
            lock(&state).push(*pending(name));
        }
        assert_eq!(
            names(lock(&state).buf.make_contiguous()),
            ["e3", "e4", "e5"]
        );
        assert!(flush(&state, true));
        assert_eq!(rec.bodies.lock().unwrap().len(), 2, "batches of two");
    }

    #[test]
    fn per_event_cap_counts_what_it_drops() {
        let rec = Arc::new(Recorder::default());
        let state = worker(
            &rec,
            Limits {
                max_buffer: 100,
                max_per_event: 2,
                ..quick()
            },
        );
        let mut worker = lock(&state);
        for _ in 0..5 {
            worker.push(*pending("noisy"));
        }
        worker.push(*pending("quiet"));
        worker.session_ended();
        let kept = names(worker.buf.make_contiguous()).join(",");
        assert_eq!(kept, "noisy,noisy,quiet,app_session_ended");
        let summary = worker.buf.back().unwrap();
        assert_eq!(summary["properties"]["dropped"]["noisy"], 3);
        assert_eq!(summary["properties"]["events"]["noisy"], 2);
    }

    /// Regression: every event used to go out in its own POST. Below the
    /// batch size, nothing is sent until the interval (or a flush).
    #[test]
    fn events_are_batched_not_posted_one_by_one() {
        let rec = Arc::new(Recorder::default());
        let limits = Limits {
            batch: 50,
            interval: Duration::from_secs(60),
            ..quick()
        };
        let (tx, handle) = spawn(&worker(&rec, limits));
        for name in ["a", "b", "c"] {
            tx.send(Msg::Event(pending(name))).unwrap();
        }
        std::thread::sleep(Duration::from_millis(100));
        assert!(rec.bodies.lock().unwrap().is_empty(), "posted early");
        assert!(flushed(&tx));
        drop(tx);
        handle.join().unwrap();
        let bodies = rec.bodies.lock().unwrap();
        assert_eq!(bodies.len(), 1);
        assert_eq!(
            names(bodies[0]["batch"].as_array().unwrap()),
            ["a", "b", "c"]
        );
    }

    /// Blocks every POST until released, like a dead network.
    struct Hang {
        entered: Mutex<Option<Sender<()>>>,
        release: Mutex<Receiver<()>>,
    }

    impl Transport for Hang {
        fn post(&self, _: &Value) -> PostOutcome {
            if let Some(tx) = self.entered.lock().unwrap().take() {
                let _ = tx.send(());
            }
            let _ = self.release.lock().unwrap().recv();
            PostOutcome::Retry
        }
    }

    /// A worker stuck in a POST; returns it, its sender, and the release.
    fn hung(spool: Option<PathBuf>) -> (State, Sender<Msg>, Sender<()>) {
        let (entered_tx, entered) = channel();
        let (release, release_rx) = channel();
        let hang = Arc::new(Hang {
            entered: Mutex::new(Some(entered_tx)),
            release: Mutex::new(release_rx),
        });
        let shared = Arc::new(Shared {
            transport: hang,
            identity: Identity {
                distinct_id: "install".into(),
                session_id: "session".into(),
            },
            sup: SuperProps {
                app: "filex",
                version: "0.0.0",
            },
            spool,
        });
        let state = Worker::new(
            shared,
            Limits {
                batch: 1,
                ..quick()
            },
        );
        let (tx, _handle) = spawn(&state);
        tx.send(Msg::Event(pending("in_flight"))).unwrap();
        entered.recv().unwrap();
        (state, tx, release)
    }

    /// Run `f` on a thread and require it to finish within a second.
    fn promptly(f: impl FnOnce() + Send + 'static) {
        let (done, wait) = channel();
        std::thread::spawn(move || {
            f();
            let _ = done.send(());
        });
        assert!(
            wait.recv_timeout(Duration::from_secs(1)).is_ok(),
            "blocked on the in-flight POST"
        );
    }

    /// Regression: quit used to wait on a POST in flight, time out after
    /// 250ms and lose every unsent event, the session summary included.
    #[test]
    fn quit_spools_without_waiting_on_a_hung_post() {
        let dir = tempfile::tempdir().unwrap();
        let spool = dir.path().join("spool.jsonl");
        let (state, _tx, release) = hung(Some(spool.clone()));
        let s = state.clone();
        promptly(move || assert!(finish(&s)));
        let _ = release.send(());
        let spooled = take_spool(&spool);
        assert_eq!(names(&spooled), ["in_flight", "app_session_ended"]);
    }

    /// Regression: turning sharing off joined the worker on the UI thread,
    /// which could hang for the whole HTTP timeout.
    #[test]
    fn opt_out_does_not_wait_on_a_hung_post() {
        let (state, _tx, release) = hung(None);
        let s = state.clone();
        promptly(move || stop(&s));
        let _ = release.send(());
        assert!(lock(&state).buf.is_empty());
    }
}

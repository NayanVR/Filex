//! The two D-Bus services Filex answers on Linux once registered
//! ([`super::linux`]): `org.freedesktop.FileManager1` ("Show in folder") and
//! the desktop portal's `FileChooser` backend (other apps' Open/Save).
//!
//! Assumes D-Bus activation: the bus starts `filex --…-service` when a call
//! arrives, and starts it again after it leaves, so the process goes away
//! when idle. It never opens a window itself: it runs `filex <target>` or
//! `filex --pick`.

use super::linux::{Dirs, FILE_MANAGER_NAME, PORTAL_NAME};
use crate::launch::DesktopService;
use crate::picker::{FileFilter, PROTOCOL_VERSION, PickMode, PickRequest, PickResponse};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use zbus::ObjectServer;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const FILE_MANAGER_PATH: &str = "/org/freedesktop/FileManager1";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
/// Leave after this long without a call.
const IDLE_EXIT: Duration = Duration::from_secs(60);

/// Portal response codes.
const SUCCESS: u32 = 0;
const CANCELLED: u32 = 1;
const FAILED: u32 = 2;

type Options = HashMap<String, OwnedValue>;
/// A portal filter: a name and `(0 glob | 1 MIME type, pattern)` rules.
type PortalFilter = (String, Vec<(u32, String)>);

/// Answer `service`'s calls until none has come for a while.
pub fn serve(service: DesktopService) -> Result<()> {
    let exe = std::env::current_exe()?;
    let activity = Activity::default();
    let builder = zbus::blocking::connection::Builder::session()?;
    let _connection = match service {
        DesktopService::FileManager => {
            let files = FileManager {
                exe,
                activity: activity.clone(),
            };
            builder
                .serve_at(FILE_MANAGER_PATH, files)?
                .name(FILE_MANAGER_NAME)?
        }
        DesktopService::Portal => {
            let chooser = FileChooser {
                exe,
                activity: activity.clone(),
            };
            builder.serve_at(PORTAL_PATH, chooser)?.name(PORTAL_NAME)?
        }
    }
    .build()
    .context("joining the session bus")?;
    while !activity.idle_for(IDLE_EXIT) {
        std::thread::sleep(Duration::from_secs(1));
    }
    Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Calls in progress, and when the last one ended.
#[derive(Clone)]
struct Activity(Arc<Mutex<(usize, Instant)>>);

impl Default for Activity {
    fn default() -> Self {
        Self(Arc::new(Mutex::new((0, Instant::now()))))
    }
}

impl Activity {
    fn begin(&self) -> Busy {
        lock(&self.0).0 += 1;
        Busy(self.clone())
    }

    fn idle_for(&self, limit: Duration) -> bool {
        let state = lock(&self.0);
        state.0 == 0 && state.1.elapsed() >= limit
    }
}

struct Busy(Activity);

impl Drop for Busy {
    fn drop(&mut self) {
        let mut state = lock(&self.0.0);
        *state = (state.0 - 1, Instant::now());
    }
}

// --- org.freedesktop.FileManager1 ----------------------------------------

struct FileManager {
    exe: PathBuf,
    activity: Activity,
}

#[zbus::interface(name = "org.freedesktop.FileManager1")]
impl FileManager {
    fn show_folders(&self, uris: Vec<String>, startup_id: String) {
        for folder in uris.iter().filter_map(|uri| uri_to_path(uri)) {
            self.open(&[folder.as_os_str()], &startup_id);
        }
    }

    fn show_items(&self, uris: Vec<String>, startup_id: String) {
        // ponytail: Filex selects one item per launch, so several items of
        // one folder show the first. Needs a multi-item `Browse::Select`.
        let mut by_folder = BTreeMap::new();
        for item in uris.iter().filter_map(|uri| uri_to_path(uri)) {
            by_folder
                .entry(item.parent().map(Path::to_path_buf))
                .or_insert(item);
        }
        for item in by_folder.values() {
            self.open(&[OsStr::new("/select,"), item.as_os_str()], &startup_id);
        }
    }

    /// Filex has no properties window to open from outside: show the item.
    fn show_item_properties(&self, uris: Vec<String>, startup_id: String) {
        self.show_items(uris, startup_id);
    }
}

impl FileManager {
    fn open(&self, args: &[&OsStr], startup_id: &str) {
        let busy = self.activity.begin();
        let mut command = Command::new(&self.exe);
        command.args(args);
        if !startup_id.is_empty() {
            // What lets the window take focus (Wayland, then X11).
            command
                .env("XDG_ACTIVATION_TOKEN", startup_id)
                .env("DESKTOP_STARTUP_ID", startup_id);
        }
        match command.spawn() {
            // Stay until it exits: it may be the UI itself, and on systemd it
            // lives in this service's control group.
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                    drop(busy);
                });
            }
            Err(error) => tracing::warn!("could not start {}: {error}", self.exe.display()),
        }
    }
}

// --- org.freedesktop.impl.portal.FileChooser -----------------------------

struct FileChooser {
    exe: PathBuf,
    activity: Activity,
}

/// The dialog in progress, exported so the asking app can close it.
struct Request {
    picker: Arc<Mutex<Child>>,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl Request {
    fn close(&self) {
        let _ = lock(&self.picker).kill();
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl FileChooser {
    async fn open_file(
        &self,
        handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        title: String,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> (u32, Options) {
        let mode = match option::<bool>(&options, "directory") {
            Some(true) => PickMode::PickFolder,
            _ => PickMode::OpenFile,
        };
        let filters: Vec<PortalFilter> = option(&options, "filters").unwrap_or_default();
        let request = pick_request(mode, title, &options, &filters);
        self.ask(server, handle, request, &options, filters).await
    }

    async fn save_file(
        &self,
        handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        title: String,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> (u32, Options) {
        let filters: Vec<PortalFilter> = option(&options, "filters").unwrap_or_default();
        let request = pick_request(PickMode::SaveFile, title, &options, &filters);
        self.ask(server, handle, request, &options, filters).await
    }

    /// Save several files, named by the app, into one folder.
    async fn save_files(
        &self,
        handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        title: String,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> (u32, Options) {
        let request = pick_request(PickMode::PickFolder, title, &options, &[]);
        let (response, mut results) = self.ask(server, handle, request, &options, vec![]).await;
        if let Some(folder) =
            option::<Vec<String>>(&results, "uris").and_then(|uris| uri_to_path(uris.first()?))
        {
            let names: Vec<Vec<u8>> = option(&options, "files").unwrap_or_default();
            let files = names.into_iter().filter_map(|name| {
                // The app names files, it does not choose where they go.
                Some(folder.join(path_from_bytes(name)?.file_name()?))
            });
            put(
                &mut results,
                "uris",
                files.map(|p| path_to_uri(&p)).collect::<Vec<_>>(),
            );
        }
        (response, results)
    }
}

impl FileChooser {
    async fn ask(
        &self,
        server: &ObjectServer,
        handle: OwnedObjectPath,
        request: PickRequest,
        options: &Options,
        filters: Vec<PortalFilter>,
    ) -> (u32, Options) {
        let _busy = self.activity.begin();
        match self.pick(server, handle, request).await {
            Ok(PickResponse::Picked {
                paths,
                filter_index,
            }) => {
                let mut results = Options::new();
                put(
                    &mut results,
                    "uris",
                    paths.iter().map(|p| path_to_uri(p)).collect::<Vec<_>>(),
                );
                if let Some(filter) = filters.into_iter().nth(filter_index) {
                    put(&mut results, "current_filter", filter);
                }
                // Extra controls the app asked for are not shown; answer with
                // the values it proposed.
                type Choice = (String, String, Vec<(String, String)>, String);
                if let Some(choices) = option::<Vec<Choice>>(options, "choices") {
                    let initial = choices.into_iter().map(|(id, _, _, value)| (id, value));
                    put(&mut results, "choices", initial.collect::<Vec<_>>());
                }
                (SUCCESS, results)
            }
            Ok(PickResponse::Cancelled) => (CANCELLED, Options::new()),
            Err(error) => {
                tracing::warn!("the picker failed: {error:#}");
                (FAILED, Options::new())
            }
        }
    }

    async fn pick(
        &self,
        server: &ObjectServer,
        handle: OwnedObjectPath,
        request: PickRequest,
    ) -> Result<PickResponse> {
        let mut child = Command::new(&self.exe)
            .arg("--pick")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {}", self.exe.display()))?;
        let mut stdin = child.stdin.take().context("no stdin")?;
        let mut stdout = child.stdout.take().context("no stdout")?;
        let picker = Arc::new(Mutex::new(child));
        let closer = Request {
            picker: picker.clone(),
        };
        server.at(&handle, closer).await?;
        // The dialog stays up as long as the user likes: wait off the bus's
        // executor, which other calls (Close among them) need.
        let (done, answer) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let answer = (|| {
                stdin.write_all(&serde_json::to_vec(&request)?)?;
                drop(stdin);
                let mut out = String::new();
                stdout.read_to_string(&mut out)?;
                lock(&picker).wait()?;
                match out.lines().find(|l| !l.trim().is_empty()) {
                    Some(line) => Ok(serde_json::from_str(line)?),
                    // Closed by the app, or gone without an answer.
                    None => Ok(PickResponse::Cancelled),
                }
            })();
            let _ = done.send(answer);
        });
        let answer = answer.await.context("the picker thread died")?;
        server.remove::<Request, _>(&handle).await?;
        answer
    }
}

fn option<T: TryFrom<OwnedValue>>(options: &Options, key: &str) -> Option<T> {
    T::try_from(options.get(key)?.try_clone().ok()?).ok()
}

fn put<'a>(results: &mut Options, key: &str, value: impl Into<Value<'a>>) {
    match OwnedValue::try_from(value.into()) {
        Ok(value) => {
            results.insert(key.into(), value);
        }
        Err(error) => tracing::warn!("portal result {key}: {error}"),
    }
}

fn pick_request(
    mode: PickMode,
    title: String,
    options: &Options,
    filters: &[PortalFilter],
) -> PickRequest {
    let bytes = |key| option::<Vec<u8>>(options, key).and_then(path_from_bytes);
    let current_file = bytes("current_file");
    let current_filter: Option<PortalFilter> = option(options, "current_filter");
    let mimes = Dirs::from_env().ok();
    PickRequest {
        version: PROTOCOL_VERSION,
        mode,
        multiple: option(options, "multiple").unwrap_or(false),
        title: Some(title),
        // GTK marks the shortcut letter with an underscore.
        ok_label: option::<String>(options, "accept_label").map(|l| l.replacen('_', "", 1)),
        folder: current_file
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| bytes("current_folder")),
        file_name: option(options, "current_name").or_else(|| {
            Some(
                current_file
                    .as_deref()?
                    .file_name()?
                    .to_string_lossy()
                    .into_owned(),
            )
        }),
        filter_index: current_filter
            .and_then(|current| filters.iter().position(|f| *f == current))
            .unwrap_or(0),
        filters: filters
            .iter()
            .map(|(name, rules)| FileFilter {
                name: name.clone(),
                patterns: patterns(rules, |mime| {
                    mimes
                        .as_ref()
                        .map_or_else(Vec::new, |d| d.globs_for_mime(mime))
                }),
            })
            .collect(),
        default_extension: None,
        confirm_overwrite: true,
        owner: None,
    }
}

/// A filter's rules as name patterns. A type nobody knows the names of shows
/// every file: too many beats hiding the one the user wants.
fn patterns(rules: &[(u32, String)], globs_for_mime: impl Fn(&str) -> Vec<String>) -> Vec<String> {
    let mut patterns = Vec::new();
    for (kind, rule) in rules {
        match kind {
            0 => patterns.push(fold_case_classes(rule)),
            _ => {
                let globs = globs_for_mime(rule);
                if globs.is_empty() {
                    return vec!["*".into()];
                }
                patterns.extend(globs);
            }
        }
    }
    patterns
}

/// GTK spells case-insensitive suffixes `*.[pP][nN][gG]`; the picker's
/// patterns ignore case already and know no brackets.
fn fold_case_classes(glob: &str) -> String {
    let mut out = String::new();
    let mut rest = glob;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let class: Vec<char> = rest[open..].chars().take(4).collect();
        match class[..] {
            ['[', a, b, ']'] if a.to_lowercase().eq(b.to_lowercase()) => {
                out.push(a);
                rest = &rest[open + a.len_utf8() + b.len_utf8() + 2..];
            }
            // Any other class: one character, whichever it is.
            _ => {
                out.push('?');
                rest = rest[open..].split_once(']').map_or("", |(_, tail)| tail);
            }
        }
    }
    out + rest
}

/// A portal path: bytes, NUL-terminated.
fn path_from_bytes(mut bytes: Vec<u8>) -> Option<PathBuf> {
    if let Some(end) = bytes.iter().position(|&b| b == 0) {
        bytes.truncate(end);
    }
    (!bytes.is_empty()).then(|| PathBuf::from(OsString::from_vec(bytes)))
}

/// The path of a `file:` URI. `None` for other schemes, which a file manager
/// call has no business sending us.
fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let encoded = &rest.as_bytes()[rest.find('/')?..];
    let mut bytes = Vec::with_capacity(encoded.len());
    let mut at = 0;
    while at < encoded.len() {
        if encoded[at] == b'%' {
            let hex = std::str::from_utf8(encoded.get(at + 1..at + 3)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            bytes.push(encoded[at]);
            at += 1;
        }
    }
    path_from_bytes(bytes)
}

fn path_to_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            uri.push(byte.into());
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;
    use zbus::blocking::{Connection, Proxy, connection::Builder};

    #[test]
    fn uris_round_trip_any_bytes() {
        for path in ["/home/me/a b#1%.txt", "/tmp/ünïcode", "/"] {
            assert_eq!(
                uri_to_path(&path_to_uri(Path::new(path))).as_deref(),
                Some(Path::new(path))
            );
        }
        let raw = PathBuf::from(OsStr::from_bytes(b"/tmp/\xff"));
        assert_eq!(path_to_uri(&raw), "file:///tmp/%FF");
        assert_eq!(
            uri_to_path("file://host/srv/x").as_deref(),
            Some(Path::new("/srv/x"))
        );
        assert_eq!(uri_to_path("https://example.test/x"), None);
        assert_eq!(uri_to_path("file:///bad%2"), None);
    }

    #[test]
    fn filters_become_picker_patterns() {
        let rules = [
            (0, "*.[pP][nN][gG]".to_string()),
            (1, "image/jpeg".to_string()),
        ];
        let known = |_: &str| vec!["*.jpg".to_string()];
        assert_eq!(patterns(&rules, known), ["*.png", "*.jpg"]);
        assert_eq!(patterns(&rules, |_| vec![]), ["*"]);
        assert_eq!(fold_case_classes("a[0-9]b.txt"), "a?b.txt");
    }

    /// A stand-in `filex` that records its arguments and stdin, then runs
    /// `then`.
    fn fake_filex(dir: &Path, then: &str) -> PathBuf {
        let exe = dir.join("filex");
        let log = dir.display();
        std::fs::write(
            &exe,
            format!("#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{log}/args'\n{then}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&exe, PermissionsExt::from_mode(0o755)).unwrap();
        exe
    }

    /// A service and its client joined directly: real D-Bus messages, no bus.
    fn connect<I: zbus::object_server::Interface>(
        path: &'static str,
        service: I,
    ) -> (Connection, Connection) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            Builder::unix_stream(ours)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at(path, service)
                .unwrap()
                .build()
                .unwrap()
        });
        let client = Builder::unix_stream(theirs).p2p().build().unwrap();
        (server.join().unwrap(), client)
    }

    fn wait_for(mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn show_items_selects_one_item_per_folder() {
        let dir = tempfile::tempdir().unwrap();
        let activity = Activity::default();
        let files = FileManager {
            exe: fake_filex(dir.path(), ""),
            activity: activity.clone(),
        };
        let (_server, client) = connect(FILE_MANAGER_PATH, files);
        let proxy = Proxy::new(
            &client,
            FILE_MANAGER_NAME,
            FILE_MANAGER_PATH,
            FILE_MANAGER_NAME,
        )
        .unwrap();
        let uris = vec!["file:///d/one%20file", "file:///d/two"];
        proxy.call::<_, _, ()>("ShowItems", &(uris, "")).unwrap();
        wait_for(|| activity.idle_for(Duration::ZERO));
        let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
        assert_eq!(args, "/select,\n/d/one file\n");
    }

    fn chooser_call(dir: &Path, then: &str, options: Options) -> (u32, Options) {
        let chooser = FileChooser {
            exe: fake_filex(dir, then),
            activity: Activity::default(),
        };
        let (_server, client) = connect(PORTAL_PATH, chooser);
        let proxy = Proxy::new(
            &client,
            PORTAL_NAME,
            PORTAL_PATH,
            "org.freedesktop.impl.portal.FileChooser",
        )
        .unwrap();
        let handle = OwnedObjectPath::try_from("/request/1").unwrap();
        proxy
            .call("OpenFile", &(handle, "app", "", "Choose", options))
            .unwrap()
    }

    #[test]
    fn an_open_dialog_goes_through_the_picker_and_back() {
        let dir = tempfile::tempdir().unwrap();
        let filters: Vec<PortalFilter> = vec![
            ("Text".into(), vec![(0, "*.txt".into())]),
            ("PNG".into(), vec![(0, "*.[pP][nN][gG]".into())]),
        ];
        let mut options = Options::new();
        put(&mut options, "multiple", true);
        put(&mut options, "accept_label", "_Pick");
        put(&mut options, "current_folder", b"/srv/pics\0".to_vec());
        put(&mut options, "current_filter", filters[1].clone());
        put(&mut options, "filters", filters.clone());
        let then = format!(
            "cat > '{}/request'\necho '{{\"result\":\"picked\",\"paths\":[\"/srv/a b.png\"],\"filter_index\":1}}'",
            dir.path().display()
        );
        let (response, results) = chooser_call(dir.path(), &then, options);
        assert_eq!(response, SUCCESS);
        assert_eq!(
            option::<Vec<String>>(&results, "uris").unwrap(),
            ["file:///srv/a%20b.png"]
        );
        assert_eq!(
            option::<PortalFilter>(&results, "current_filter"),
            Some(filters[1].clone())
        );

        let sent = std::fs::read(dir.path().join("request")).unwrap();
        let sent: PickRequest = serde_json::from_slice(&sent).unwrap();
        assert_eq!(sent.mode, PickMode::OpenFile);
        assert!(sent.multiple);
        assert_eq!(sent.ok_label.as_deref(), Some("Pick"));
        assert_eq!(sent.folder.as_deref(), Some(Path::new("/srv/pics")));
        assert_eq!(sent.filter_index, 1);
        assert_eq!(sent.filters[1].patterns, ["*.png"]);
    }

    #[test]
    fn cancelling_and_a_broken_picker_are_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let cancelled = "cat > /dev/null; echo '{\"result\":\"cancelled\"}'";
        assert_eq!(
            chooser_call(dir.path(), cancelled, Options::new()).0,
            CANCELLED
        );
        let garbage = "cat > /dev/null; echo nonsense";
        assert_eq!(chooser_call(dir.path(), garbage, Options::new()).0, FAILED);
    }

    #[test]
    fn the_asking_app_can_close_the_dialog() {
        let dir = tempfile::tempdir().unwrap();
        let chooser = FileChooser {
            exe: fake_filex(dir.path(), "exec sleep 60"),
            activity: Activity::default(),
        };
        let (_server, client) = connect(PORTAL_PATH, chooser);
        let closing = client.clone();
        let started = dir.path().join("args");
        let closer = std::thread::spawn(move || {
            wait_for(|| started.exists());
            let request = "org.freedesktop.impl.portal.Request";
            let proxy = Proxy::new(&closing, PORTAL_NAME, "/request/1", request).unwrap();
            proxy.call::<_, _, ()>("Close", &()).unwrap();
        });
        let proxy = Proxy::new(
            &client,
            PORTAL_NAME,
            PORTAL_PATH,
            "org.freedesktop.impl.portal.FileChooser",
        )
        .unwrap();
        let handle = OwnedObjectPath::try_from("/request/1").unwrap();
        let (response, _): (u32, Options) = proxy
            .call("SaveFile", &(handle, "app", "", "Save", Options::new()))
            .unwrap();
        closer.join().unwrap();
        assert_eq!(response, CANCELLED);
    }
}

//! Linux: per-user files under the XDG base directories.
//!
//! Assumes the freedesktop layouts: `mimeapps.list` picks the handler for
//! `inode/directory` (what `xdg-open <folder>` asks for), a D-Bus service
//! file in `$XDG_DATA_HOME/dbus-1/services` starts Filex when a browser says
//! "Show in folder", and `portals.conf` picks the backend that draws
//! Open/Save dialogs. Everything is a plain file the user owns, so nothing
//! needs root, and unregistering puts back what was there.
//!
//! The D-Bus side is in [`super::linux_service`].

use super::Status;
use crate::launch::DesktopService;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Our own hidden desktop entry, so an installed `dev.filex.app.desktop` is
/// never touched. `mimeapps.list` refers to it by this name.
const DESKTOP_ID: &str = "dev.filex.app.folders.desktop";
const DIRECTORY_MIME: &str = "inode/directory";
const DEFAULT_APPS: &str = "Default Applications";

pub const FILE_MANAGER_NAME: &str = "org.freedesktop.FileManager1";
/// The backend's name in `portals.conf`, and its `.portal` file's stem.
const PORTAL_ID: &str = "filex";
pub const PORTAL_NAME: &str = "org.freedesktop.impl.portal.desktop.filex";
const PORTAL_SECTION: &str = "preferred";
const FILE_CHOOSER: &str = "org.freedesktop.impl.portal.FileChooser";

/// The base directories in effect. Tests point them at a scratch folder.
pub struct Dirs {
    config_home: PathBuf,
    data_home: PathBuf,
    /// `$XDG_CONFIG_DIRS` and `/etc`.
    config_dirs: Vec<PathBuf>,
    /// `$XDG_DATA_DIRS`.
    data_dirs: Vec<PathBuf>,
    /// `$XDG_CURRENT_DESKTOP`, lowercased.
    desktops: Vec<String>,
}

impl Dirs {
    pub fn from_env() -> Result<Self> {
        let list = |name: &str, default: &str| -> Vec<PathBuf> {
            let value = std::env::var(name).unwrap_or_default();
            let value = if value.is_empty() { default } else { &value };
            std::env::split_paths(value).collect()
        };
        let mut config_dirs = list("XDG_CONFIG_DIRS", "/etc/xdg");
        config_dirs.push("/etc".into());
        Ok(Self {
            config_home: dirs::config_dir().context("no configuration directory")?,
            data_home: dirs::data_dir().context("no data directory")?,
            config_dirs,
            data_dirs: list("XDG_DATA_DIRS", "/usr/local/share:/usr/share"),
            desktops: std::env::var("XDG_CURRENT_DESKTOP")
                .unwrap_or_default()
                .split(':')
                .filter(|d| !d.is_empty())
                .map(str::to_lowercase)
                .collect(),
        })
    }

    fn desktop_entry(&self) -> PathBuf {
        self.data_home.join("applications").join(DESKTOP_ID)
    }

    fn mimeapps(&self) -> PathBuf {
        self.config_home.join("mimeapps.list")
    }

    fn dbus_service(&self, name: &str) -> PathBuf {
        self.data_home
            .join("dbus-1/services")
            .join(format!("{name}.service"))
    }

    fn portal(&self) -> PathBuf {
        self.data_home
            .join("xdg-desktop-portal/portals")
            .join(format!("{PORTAL_ID}.portal"))
    }

    fn backups(&self) -> PathBuf {
        self.data_home.join("filex/shell-integration.json")
    }

    /// The one portal configuration xdg-desktop-portal reads: it takes the
    /// first that exists and merges nothing (portals.conf(5)).
    fn portals_conf(&self) -> Option<PathBuf> {
        let names: Vec<String> = self
            .desktops
            .iter()
            .map(|d| format!("{d}-portals.conf"))
            .chain(Some("portals.conf".into()))
            .collect();
        std::iter::once(&self.config_home)
            .chain(&self.config_dirs)
            .chain(Some(&self.data_home))
            .chain(&self.data_dirs)
            .flat_map(|dir| {
                names
                    .iter()
                    .map(move |n| dir.join("xdg-desktop-portal").join(n))
            })
            .find(|path| path.is_file())
    }

    /// File-name patterns for a MIME type (or `image/*`), from
    /// shared-mime-info's `globs2` (`weight:type:glob[:flags]` lines).
    pub fn globs_for_mime(&self, mime: &str) -> Vec<String> {
        let mut globs: Vec<String> = std::iter::once(&self.data_home)
            .chain(&self.data_dirs)
            .filter_map(|dir| std::fs::read_to_string(dir.join("mime/globs2")).ok())
            .flat_map(|text| globs_in(&text, mime))
            .collect();
        globs.sort();
        globs.dedup();
        globs
    }
}

fn globs_in(globs2: &str, mime: &str) -> Vec<String> {
    let family = mime.strip_suffix('*');
    globs2
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let mut fields = line.split(':').skip(1);
            let (kind, glob) = (fields.next()?, fields.next()?);
            let wanted = match family {
                Some(prefix) => kind.starts_with(prefix),
                None => kind == mime,
            };
            wanted.then(|| glob.to_string())
        })
        .collect()
}

pub fn status(dirs: &Dirs) -> Status {
    let read = |path: PathBuf, section, key| ini_get(&read_or_empty(&path).ok()?, section, key);
    let first_is = |value: Option<String>, ours: &str| {
        value.is_some_and(|v| v.split(';').next().map(str::trim) == Some(ours))
    };
    Status {
        default_explorer: first_is(
            read(dirs.mimeapps(), DEFAULT_APPS, DIRECTORY_MIME),
            DESKTOP_ID,
        ),
        dialogs: first_is(
            dirs.portals_conf()
                .and_then(|conf| read(conf, PORTAL_SECTION, FILE_CHOOSER)),
            PORTAL_ID,
        ),
        win_e: false,
    }
}

/// Open folders, and other apps' "Show in folder", in `exe`.
pub fn register_default(dirs: &Dirs, exe: &Path) -> Result<()> {
    write(
        &dirs.desktop_entry(),
        &format!(
            "[Desktop Entry]\nType=Application\nName=Filex\nExec={} %f\nIcon=filex\n\
             NoDisplay=true\nMimeType={DIRECTORY_MIME};\n",
            quote_exec(exe).replace('%', "%%")
        ),
    )?;
    write_dbus_service(dirs, DesktopService::FileManager, exe)?;
    let mimeapps = dirs.mimeapps();
    let text = read_or_empty(&mimeapps)?;
    set_key(
        dirs,
        &mimeapps,
        &text,
        DEFAULT_APPS,
        DIRECTORY_MIME,
        DESKTOP_ID,
    )
}

pub fn unregister_default(dirs: &Dirs) -> Result<()> {
    restore_key(dirs, DIRECTORY_MIME)?;
    remove(&dirs.dbus_service(FILE_MANAGER_NAME))?;
    remove(&dirs.desktop_entry())
}

/// Draw other apps' Open/Save dialogs with `exe`, where the desktop portal
/// does the asking.
pub fn register_dialogs(dirs: &Dirs, exe: &Path) -> Result<()> {
    write(
        &dirs.portal(),
        &format!("[portal]\nDBusName={PORTAL_NAME}\nInterfaces={FILE_CHOOSER};\n"),
    )?;
    write_dbus_service(dirs, DesktopService::Portal, exe)?;
    // The user's file replaces the system's as a whole, so start from a copy
    // of what applies now or every other portal would lose its backend.
    let current = dirs.portals_conf();
    let text = match &current {
        Some(path) => read_or_empty(path)?,
        None => format!("[{PORTAL_SECTION}]\ndefault=*\n"),
    };
    let target = current
        .filter(|path| path.starts_with(&dirs.config_home))
        .unwrap_or_else(|| {
            dirs.config_home
                .join("xdg-desktop-portal")
                .join("portals.conf")
        });
    // The previous backend stays second: a portal too old to find ours
    // (before 1.20 it only looks in system directories) goes on using it.
    let previous = ini_get(&text, PORTAL_SECTION, FILE_CHOOSER)
        .or_else(|| ini_get(&text, PORTAL_SECTION, "default"))
        .unwrap_or_else(|| "*".into());
    if previous.split(';').next() == Some(PORTAL_ID) {
        return Ok(());
    }
    let value = format!("{PORTAL_ID};{previous}");
    set_key(dirs, &target, &text, PORTAL_SECTION, FILE_CHOOSER, &value)
}

pub fn unregister_dialogs(dirs: &Dirs) -> Result<()> {
    restore_key(dirs, FILE_CHOOSER)?;
    remove(&dirs.dbus_service(PORTAL_NAME))?;
    remove(&dirs.portal())
}

/// Have the running session notice the change without a sign-out. Best
/// effort: a session without systemd picks it up at the next sign-in.
pub fn reload_session(portal: bool) {
    let mut commands = vec![vec![
        "busctl",
        "--user",
        "call",
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "ReloadConfig",
    ]];
    if portal {
        commands.push(vec![
            "systemctl",
            "--user",
            "try-restart",
            "xdg-desktop-portal.service",
        ]);
    }
    for command in commands {
        match Command::new(command[0]).args(&command[1..]).output() {
            Ok(out) if out.status.success() => {}
            Ok(out) => tracing::warn!("{command:?}: {}", String::from_utf8_lossy(&out.stderr)),
            Err(error) => tracing::warn!("{command:?}: {error}"),
        }
    }
}

fn write_dbus_service(dirs: &Dirs, service: DesktopService, exe: &Path) -> Result<()> {
    let name = match service {
        DesktopService::FileManager => FILE_MANAGER_NAME,
        DesktopService::Portal => PORTAL_NAME,
    };
    write(
        &dirs.dbus_service(name),
        &format!(
            "[D-BUS Service]\nName={name}\nExec={} {}\n",
            quote_exec(exe),
            service.flag()
        ),
    )
}

/// `exe` as one word of an `Exec=` line (desktop entries and D-Bus service
/// files share the quoting rules).
fn quote_exec(exe: &Path) -> String {
    let mut quoted = String::from("\"");
    for c in exe.to_string_lossy().chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted
}

// --- One key of somebody else's file, and putting it back ----------------

/// What a key we took over held before.
#[derive(Debug, Serialize, Deserialize)]
struct Backup {
    file: PathBuf,
    section: String,
    value: String,
    previous: Option<String>,
    /// The text we wrote, if the file did not exist: unchanged since, the
    /// whole file goes.
    created: Option<String>,
}

type Backups = BTreeMap<String, Backup>;

fn load_backups(dirs: &Dirs) -> Result<Backups> {
    let text = read_or_empty(&dirs.backups())?;
    if text.is_empty() {
        return Ok(Backups::new());
    }
    serde_json::from_str(&text).context("reading the shell integration backup")
}

/// Write `text` to `file` with `key` set to `value`, remembering what the
/// file had.
fn set_key(
    dirs: &Dirs,
    file: &Path,
    text: &str,
    section: &str,
    key: &str,
    value: &str,
) -> Result<()> {
    let previous = ini_get(text, section, key);
    if file.is_file() && previous.as_deref() == Some(value) {
        return Ok(());
    }
    let written = ini_set(text, section, key, Some(value));
    let mut backups = load_backups(dirs)?;
    backups.insert(
        key.into(),
        Backup {
            file: file.into(),
            section: section.into(),
            value: value.into(),
            previous,
            created: (!file.exists()).then(|| written.clone()),
        },
    );
    // The backup first: a crash in between must not lose the old value.
    write(&dirs.backups(), &serde_json::to_string_pretty(&backups)?)?;
    write(file, &written)
}

fn restore_key(dirs: &Dirs, key: &str) -> Result<()> {
    let mut backups = load_backups(dirs)?;
    let Some(backup) = backups.remove(key) else {
        return Ok(());
    };
    let text = read_or_empty(&backup.file)?;
    if backup.created.as_deref() == Some(text.as_str()) {
        remove(&backup.file)?;
    } else if ini_get(&text, &backup.section, key).as_deref() == Some(&backup.value) {
        // Anything else means the user has chosen again since: leave it.
        let restored = ini_set(&text, &backup.section, key, backup.previous.as_deref());
        write(&backup.file, &restored)?;
    }
    if backups.is_empty() {
        remove(&dirs.backups())
    } else {
        write(&dirs.backups(), &serde_json::to_string_pretty(&backups)?)
    }
}

/// The value of `key` in `[section]`.
fn ini_get(text: &str, section: &str, key: &str) -> Option<String> {
    let mut inside = false;
    text.lines().map(str::trim).find_map(|line| {
        if line.starts_with('[') {
            inside = line == format!("[{section}]");
            return None;
        }
        let (name, value) = line.split_once('=')?;
        (inside && name.trim() == key).then(|| value.trim().to_string())
    })
}

/// `text` with `key` in `[section]` set to `value`, or removed. Every other
/// line stays as it is.
fn ini_set(text: &str, section: &str, key: &str, value: Option<&str>) -> String {
    let header = format!("[{section}]");
    let entry = value.map(|v| format!("{key}={v}"));
    let mut lines: Vec<String> = Vec::new();
    let mut inside = false;
    let mut after_header = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            inside = trimmed == header;
            if inside && after_header.is_none() {
                after_header = Some(lines.len() + 1);
            }
        } else if inside
            && trimmed
                .split_once('=')
                .is_some_and(|(n, _)| n.trim() == key)
        {
            continue;
        }
        lines.push(line.to_string());
    }
    if let Some(entry) = entry {
        match after_header {
            Some(at) => lines.insert(at, entry),
            None => lines.extend([header, entry]),
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

fn read_or_empty(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        other => other.with_context(|| format!("reading {}", path.display())),
    }
}

fn write(path: &Path, text: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
}

fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(error).with_context(|| format!("removing {}", path.display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> (tempfile::TempDir, Dirs) {
        let root = tempfile::tempdir().unwrap();
        let at = |p: &str| root.path().join(p);
        let dirs = Dirs {
            config_home: at("config"),
            data_home: at("data"),
            config_dirs: vec![at("etc")],
            data_dirs: vec![at("share")],
            desktops: vec!["ubuntu".into(), "gnome".into()],
        };
        (root, dirs)
    }

    fn files(root: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    found.push(path);
                }
            }
        }
        found
    }

    #[test]
    fn registering_on_a_clean_profile_leaves_nothing_behind_afterwards() {
        let (root, dirs) = scratch();
        let exe = Path::new("/opt/my apps/filex");
        register_default(&dirs, exe).unwrap();
        register_dialogs(&dirs, exe).unwrap();
        let on = status(&dirs);
        assert!(on.default_explorer && on.dialogs);
        let service = read_or_empty(&dirs.dbus_service(FILE_MANAGER_NAME)).unwrap();
        assert!(service.contains("Exec=\"/opt/my apps/filex\" --file-manager-service\n"));

        unregister_default(&dirs).unwrap();
        unregister_dialogs(&dirs).unwrap();
        assert_eq!(status(&dirs), Status::default());
        assert_eq!(files(root.path()), Vec::<PathBuf>::new());
    }

    #[test]
    fn the_previous_file_manager_and_the_rest_of_the_list_come_back() {
        let (_root, dirs) = scratch();
        let original = "[Added Associations]\ntext/plain=vim.desktop;\n\n\
                        [Default Applications]\ntext/html=firefox.desktop\n\
                        inode/directory=org.gnome.Nautilus.desktop\n";
        write(&dirs.mimeapps(), original).unwrap();
        let exe = Path::new("/usr/bin/filex");
        register_default(&dirs, exe).unwrap();
        // Twice must not back up our own value.
        register_default(&dirs, exe).unwrap();
        let ours = read_or_empty(&dirs.mimeapps()).unwrap();
        assert!(ours.contains("inode/directory=dev.filex.app.folders.desktop\n"));
        assert!(ours.contains("text/html=firefox.desktop\n"));

        unregister_default(&dirs).unwrap();
        let after = read_or_empty(&dirs.mimeapps()).unwrap();
        assert_eq!(
            ini_get(&after, DEFAULT_APPS, DIRECTORY_MIME).as_deref(),
            Some("org.gnome.Nautilus.desktop")
        );
        assert!(after.contains("text/plain=vim.desktop;\n"));
    }

    #[test]
    fn a_choice_made_since_is_not_undone() {
        let (_root, dirs) = scratch();
        register_default(&dirs, Path::new("/usr/bin/filex")).unwrap();
        let chosen = "[Default Applications]\ninode/directory=thunar.desktop\n";
        write(&dirs.mimeapps(), chosen).unwrap();
        unregister_default(&dirs).unwrap();
        assert_eq!(read_or_empty(&dirs.mimeapps()).unwrap(), chosen);
    }

    /// xdg-desktop-portal reads one file only: a user file holding nothing
    /// but our key would switch off every other portal's configuration.
    #[test]
    fn the_portal_file_keeps_the_desktops_other_backends() {
        let (_root, dirs) = scratch();
        let system = dirs.data_dirs[0].join("xdg-desktop-portal/gnome-portals.conf");
        write(
            &system,
            "[preferred]\ndefault=gnome;gtk;\norg.freedesktop.impl.portal.Secret=gnome-keyring;\n",
        )
        .unwrap();
        register_dialogs(&dirs, Path::new("/usr/bin/filex")).unwrap();
        let conf = dirs.portals_conf().unwrap();
        assert!(conf.starts_with(&dirs.config_home));
        let text = read_or_empty(&conf).unwrap();
        let get = |key| ini_get(&text, PORTAL_SECTION, key);
        assert_eq!(get(FILE_CHOOSER).as_deref(), Some("filex;gnome;gtk;"));
        assert_eq!(get("default").as_deref(), Some("gnome;gtk;"));
        assert!(text.contains("Secret=gnome-keyring;"));
        unregister_dialogs(&dirs).unwrap();
        assert_eq!(dirs.portals_conf(), Some(system));
    }

    #[test]
    fn exec_lines_escape_what_the_spec_reserves() {
        assert_eq!(quote_exec(Path::new("/a b/$x\"y")), "\"/a b/\\$x\\\"y\"");
    }

    #[test]
    fn mime_types_become_name_patterns() {
        let globs2 = "# comment\n50:image/png:*.png\n50:image/jpeg:*.jpg\n\
                      50:image/jpeg:*.jpeg\n60:text/x-c:*.C:cs\n";
        assert_eq!(globs_in(globs2, "image/png"), ["*.png"]);
        assert_eq!(globs_in(globs2, "image/*"), ["*.png", "*.jpg", "*.jpeg"]);
        assert_eq!(globs_in(globs2, "text/x-c"), ["*.C"]);
        assert!(globs_in(globs2, "video/mp4").is_empty());
    }
}

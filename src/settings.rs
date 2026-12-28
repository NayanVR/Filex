//! Persisted application settings: one JSON file at
//! `<config_dir>/filex/settings.json`.
//!
//! Pure I/O + serde, no GPUI. The app wraps it in an entity that emits
//! change events; the index daemon reads it directly.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

/// Bumped when a load-time migration becomes necessary. Unknown fields
/// are ignored and missing fields take defaults, so additive changes
/// don't need a bump.
pub const CURRENT_VERSION: u32 = 1;

/// Default location: `<config_dir>/filex/settings.json`.
pub fn default_settings_file() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("filex").join("settings.json"))
}

/// Developer artifact folders `exclude_dev_folders` skips out of the box.
pub const DEFAULT_EXCLUDED_FOLDERS: [&str; 21] = [
    "node_modules",
    ".git",
    ".hg",
    ".svn",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".tox",
    ".mypy_cache",
    ".pytest_cache",
    ".gradle",
    ".next",
    ".nuxt",
    ".turbo",
    ".parcel-cache",
    "dist-newstyle",
    "Pods",
    "DerivedData",
    ".cargo",
    ".rustup",
];

/// A user-typed exclude entry as a bare folder name: trimmed, and `None`
/// when empty, a dot entry, or containing a path separator (on any OS, so
/// a settings file stays valid when synced across platforms).
pub fn folder_name(input: &str) -> Option<String> {
    let name = input.trim();
    (!name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\']))
        .then(|| name.to_owned())
}

/// Everything filex persists about how the app should behave. Fields
/// deliberately cover Phase 2a features that aren't built yet (sort,
/// delete behavior) so the on-disk shape stays stable as they land.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    /// Indexed roots (absolute paths).
    pub roots: Vec<PathBuf>,
    pub show_hidden_files: bool,
    /// Index OS/system folders. Off by default — on Windows they dominate
    /// the index and nobody searches them, so excluding them is a large
    /// memory win, and they stay browsable either way. Takes full effect on
    /// the next index rebuild.
    pub index_system_files: bool,
    /// Skip every folder named in `excluded_folder_names`, at any depth,
    /// when indexing (FIL-28). On by default, including for settings files
    /// written before it existed; the folders stay browsable.
    /// Takes full effect on the next index rebuild.
    pub exclude_dev_folders: bool,
    /// Folder names (not paths or globs) skipped while
    /// `exclude_dev_folders` is on. User-editable; see [`folder_name`].
    pub excluded_folder_names: Vec<String>,
    pub sort: SortSettings,
    pub confirm_delete: bool,
    pub delete_to_trash: bool,
    pub thumbnails_enabled: bool,
    /// Which color theme to render: a fixed light/dark/OLED palette, or
    /// one that follows the OS appearance.
    pub theme: ThemeMode,
    /// The accent color applied over whichever palette is active.
    pub accent: AccentColor,
    /// Per-folder icon choices. An absent path uses the automatic kind.
    pub folder_icons: std::collections::BTreeMap<PathBuf, FolderIcon>,
    /// List density (row height / icon size).
    pub density: Density,
    /// Frosted-glass menus and tooltips (a blur of what's behind them).
    /// Off makes them opaque, for readability or to spare a weak GPU.
    pub transparency_effects: bool,
    /// Browse layout: a detailed list or a card grid.
    pub view: ViewMode,
    /// Grid card size, as an index into the app's fixed size steps
    /// (clamped to a valid step when consumed).
    pub grid_zoom: u8,
    /// Whether the right-hand details/preview panel is shown.
    pub preview_open: bool,
    /// Width of the details panel in logical pixels (clamped when used).
    pub preview_width: f32,
    /// User-pinned folders shown in the sidebar's Favorites section,
    /// in display order.
    pub favorites: Vec<PathBuf>,
    /// Ids of sidebar sections the user has collapsed (e.g. "recents").
    pub collapsed_sections: Vec<String>,
    /// A shortcut that finds files from any app. Off by default: it takes that
    /// shortcut from other apps and keeps Filex running without a window.
    pub find_anywhere: bool,
    /// Consent for anonymous usage data and diagnostics (PostHog): product
    /// events, scrubbed error reports and performance measurements. On by
    /// default (opt-out). Events carry only typed numbers, booleans and fixed
    /// labels, never file names, paths, tags or queries, and nothing sends
    /// without an embedded project key. See `docs/design-telemetry.md`.
    pub share_diagnostics: bool,
    /// Whether the welcome flow still has to run. True only for a brand-new
    /// install ([`Settings::first_run`]); a file written before onboarding
    /// existed lacks the key and so defaults to false — existing users skip it.
    pub onboarding_pending: bool,
    /// App shortcut overrides by stable command id; empty means unassigned.
    pub keyboard_shortcuts: std::collections::BTreeMap<String, String>,
}

/// The two browse layouts (block 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    #[default]
    List,
    Grid,
}

/// The theme choices exposed in settings. `System` follows the window's
/// OS appearance; the app maps this to a concrete palette. `Oled` is a
/// true-black variant of dark for OLED screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
    Oled,
}

/// The accent color the user picked. `Default` keeps each palette's
/// built-in accent (tuned per light/dark); the rest override it, and the
/// app derives the matching ink and selection tints. Named presets rather
/// than raw hex, so the on-disk value is always valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AccentColor {
    #[default]
    Default,
    Blue,
    Purple,
    Pink,
    Red,
    Orange,
    Green,
    Teal,
    /// A user-entered `0xRRGGBB` color from the hex field.
    Custom(u32),
}

/// Symbol drawn on a folder's front face. `Plain` explicitly hides a
/// symbol, even when the folder name would otherwise imply a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderIcon {
    Plain,
    Pictures,
    Music,
    Videos,
    Documents,
    Downloads,
    Code,
    Archives,
    Desktop,
}

/// List density: row heights and icon sizes. `Compact` packs more rows in
/// view; `Comfortable` is the roomier default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Density {
    #[default]
    Comfortable,
    Compact,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            roots: Vec::new(),
            show_hidden_files: false,
            index_system_files: false,
            exclude_dev_folders: true,
            excluded_folder_names: DEFAULT_EXCLUDED_FOLDERS.map(String::from).to_vec(),
            sort: SortSettings::default(),
            confirm_delete: true,
            delete_to_trash: true,
            thumbnails_enabled: true,
            theme: ThemeMode::System,
            accent: AccentColor::Default,
            folder_icons: Default::default(),
            density: Density::Comfortable,
            transparency_effects: true,
            find_anywhere: false,
            view: ViewMode::List,
            grid_zoom: 1,
            preview_open: false,
            preview_width: 280.,
            favorites: Vec::new(),
            collapsed_sections: Vec::new(),
            share_diagnostics: true,
            onboarding_pending: false,
            keyboard_shortcuts: Default::default(),
        }
    }
}

/// How directory listings are ordered (consumed from Phase 2a block 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SortSettings {
    pub by: SortBy,
    pub ascending: bool,
    pub directories_first: bool,
    /// Sections the listing is split into; the sort applies within each.
    pub group: GroupBy,
}

impl Default for SortSettings {
    fn default() -> Self {
        Self {
            by: SortBy::Name,
            ascending: true,
            directories_first: true,
            group: GroupBy::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    #[default]
    Name,
    Size,
    Modified,
    Kind,
}

/// What listings are split into sections by ("Group By").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GroupBy {
    #[default]
    None,
    Name,
    Modified,
    Kind,
    Size,
}

impl Settings {
    /// Add a typed folder name to the exclude list. False when the input
    /// isn't a valid name (see [`folder_name`]) or is already listed.
    pub fn add_excluded_folder(&mut self, input: &str) -> bool {
        let Some(name) = folder_name(input) else {
            return false;
        };
        if self.excluded_folder_names.contains(&name) {
            return false;
        }
        self.excluded_folder_names.push(name);
        true
    }

    /// Carry explicit folder symbols through a move or rename. Copies keep
    /// the source choices and duplicate them for the new path. Descendant
    /// choices follow a moved/copied parent folder too.
    pub fn remap_folder_icons(&mut self, from: &Path, to: &Path, copy: bool) {
        let mapped: Vec<_> = self
            .folder_icons
            .iter()
            .filter_map(|(path, icon)| {
                path.strip_prefix(from).ok().map(|suffix| {
                    let new_path = if suffix.as_os_str().is_empty() {
                        to.to_path_buf()
                    } else {
                        to.join(suffix)
                    };
                    (path.clone(), new_path, *icon)
                })
            })
            .collect();
        for (old, new, icon) in mapped {
            if !copy {
                self.folder_icons.remove(&old);
            }
            self.folder_icons.insert(new, icon);
        }
    }

    /// Remove choices for a deleted copy. A trashed folder's choices are
    /// retained so undo can restore them at the original path.
    pub fn clear_folder_icons_under(&mut self, root: &Path) {
        self.folder_icons.retain(|path, _| !path.starts_with(root));
    }

    /// Pin a folder to the sidebar's Favorites, appending it at the end.
    /// Idempotent: false when it is already pinned.
    pub fn pin_favorite(&mut self, path: PathBuf) -> bool {
        if self.favorites.iter().any(|p| p == &path) {
            return false;
        }
        self.favorites.push(path);
        true
    }

    /// Remove `path` from Favorites. Absent paths are a no-op.
    pub fn unpin_favorite(&mut self, path: &Path) {
        self.favorites.retain(|p| p != path);
    }

    /// Move a favorite up (`delta < 0`) or down, clamped to the ends of
    /// the list. Absent paths are ignored.
    pub fn move_favorite(&mut self, path: &Path, delta: isize) {
        let favorites = &mut self.favorites;
        // `position` only matches in a non-empty list, so the clamp's
        // upper bound is never below 0 (which would panic).
        if let Some(i) = favorites.iter().position(|p| p == path) {
            let last = favorites.len() as isize - 1;
            let j = (i as isize).saturating_add(delta).clamp(0, last) as usize;
            if i != j {
                let item = favorites.remove(i);
                favorites.insert(j, item);
            }
        }
    }

    /// Collapse the sidebar section `id`, or expand it if it is collapsed.
    pub fn toggle_section(&mut self, id: &str) {
        let sections = &mut self.collapsed_sections;
        if let Some(i) = sections.iter().position(|s| s == id) {
            sections.remove(i);
        } else {
            sections.push(id.to_string());
        }
    }

    /// Load settings from `file`. A missing file is first launch, not an
    /// error: first-run defaults.
    /// A file that exists but doesn't parse *is* an error, so the caller
    /// can log and run on defaults rather than silently overwriting a file
    /// the user may want to fix.
    pub fn load(file: &Path) -> Result<Self> {
        let contents = match std::fs::read_to_string(file) {
            Ok(contents) => contents,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::first_run(installer::diagnostics_choice()));
            }
            Err(err) => {
                return Err(err).with_context(|| format!("reading {}", file.display()));
            }
        };
        serde_json::from_str(&contents).with_context(|| format!("parsing {}", file.display()))
    }

    /// Defaults for a machine with no settings file yet, seeded with the
    /// diagnostics choice made in the installer (if any). Only consulted
    /// while the file is missing, so a reinstall or silent update that
    /// rewrites the installer value never overrides the user's later toggle.
    fn first_run(installer_share_diagnostics: Option<bool>) -> Self {
        Self {
            share_diagnostics: installer_share_diagnostics.unwrap_or(true),
            onboarding_pending: true,
            ..Self::default()
        }
    }

    /// Write settings as pretty JSON via a sibling temp file + rename,
    /// so a crash mid-write can't truncate the previous settings.
    /// Creates parent directories as needed. Always writes
    /// [`CURRENT_VERSION`].
    pub fn save(&self, file: &Path) -> Result<()> {
        let parent = file.parent().context("settings file has no parent dir")?;
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
        let on_disk = Self {
            version: CURRENT_VERSION,
            ..self.clone()
        };
        let json = serde_json::to_string_pretty(&on_disk).context("serializing settings")?;
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, json).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, file).with_context(|| format!("replacing {}", file.display()))
    }
}

/// Serializes settings saves and keeps the newest one.
///
/// The app saves on a thread pool, so two quick updates can produce two
/// concurrent [`Settings::save`] calls. Those calls would race on the one
/// temp file, and an older snapshot could be the last one written. The
/// caller takes a sequence number with [`SettingsWriter::next_seq`] when it
/// snapshots (on the UI thread, in update order). [`SettingsWriter::write`]
/// then saves under a lock and skips any snapshot older than the last one
/// written, so the newest update wins and intermediate snapshots may be
/// skipped. Clones share state.
#[derive(Clone, Default)]
pub struct SettingsWriter {
    inner: Arc<WriterState>,
}

#[derive(Default)]
struct WriterState {
    /// Last sequence number handed out. Sequences start at 1.
    issued: AtomicU64,
    /// Sequence number of the snapshot last written to disk (0 = none yet).
    written: Mutex<u64>,
}

impl SettingsWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reserve the sequence number for a snapshot taken now. Call this in
    /// update order, then pass the number to [`Self::write`].
    pub fn next_seq(&self) -> u64 {
        self.inner.issued.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Save `settings` to `file` unless a newer snapshot is already on
    /// disk. Blocks while another save runs, so call it off the UI thread.
    /// Returns `Ok(false)` when the snapshot was skipped as stale. A failed
    /// save leaves the last-written mark unchanged, so the next snapshot
    /// still gets written.
    pub fn write(&self, seq: u64, settings: &Settings, file: &Path) -> Result<bool> {
        // A panic mid-save can only leave the counter stale, never wrong,
        // so a poisoned lock is still safe to use.
        let mut written = self
            .inner
            .written
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if seq <= *written {
            return Ok(false);
        }
        settings.save(file)?;
        *written = seq;
        Ok(true)
    }
}

/// Choices recorded by the platform installer. Only the Windows MSI asks
/// anything today; the macOS cask and Linux tarball have no install UI.
mod installer {
    /// The "Send crash reports" checkbox from the MSI's privacy page,
    /// stored as `HKLM\Software\Filex\CrashReports` (REG_DWORD 0/1) by
    /// `wix/main.wxs`. Assumes a 64-bit process reading the 64-bit view,
    /// which is where the x64 MSI writes. Missing key or value = no choice.
    #[cfg(target_os = "windows")]
    pub fn diagnostics_choice() -> Option<bool> {
        use windows::Win32::System::Registry::{
            HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
        };
        use windows::core::w;
        let mut value = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: `value`/`size` are a valid DWORD buffer and its length.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!("Software\\Filex"),
                w!("CrashReports"),
                RRF_RT_REG_DWORD,
                None,
                Some(std::ptr::from_mut(&mut value).cast()),
                Some(&mut size),
            )
        };
        status.is_ok().then_some(value != 0)
    }

    #[cfg(not(target_os = "windows"))]
    pub fn diagnostics_choice() -> Option<bool> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn favorites(settings: &Settings) -> Vec<&str> {
        settings
            .favorites
            .iter()
            .map(|p| p.to_str().unwrap_or_default())
            .collect()
    }

    fn with_favorites(paths: &[&str]) -> Settings {
        Settings {
            favorites: paths.iter().map(PathBuf::from).collect(),
            ..Settings::default()
        }
    }

    #[test]
    fn pin_favorite_appends_once() {
        let mut settings = with_favorites(&["/a"]);
        assert!(settings.pin_favorite(PathBuf::from("/b")));
        assert!(!settings.pin_favorite(PathBuf::from("/b")));
        assert!(!settings.pin_favorite(PathBuf::from("/a")));
        assert_eq!(favorites(&settings), ["/a", "/b"]);
    }

    #[test]
    fn unpin_favorite_removes_only_that_path() {
        let mut settings = with_favorites(&["/a", "/b", "/c"]);
        settings.unpin_favorite(Path::new("/b"));
        assert_eq!(favorites(&settings), ["/a", "/c"]);
        settings.unpin_favorite(Path::new("/missing"));
        assert_eq!(favorites(&settings), ["/a", "/c"]);
    }

    #[test]
    fn move_favorite_is_a_no_op_at_the_ends() {
        let mut settings = with_favorites(&["/a", "/b", "/c"]);
        settings.move_favorite(Path::new("/a"), -1);
        settings.move_favorite(Path::new("/c"), 1);
        assert_eq!(favorites(&settings), ["/a", "/b", "/c"]);
    }

    #[test]
    fn move_favorite_shifts_a_middle_item_by_one() {
        let mut settings = with_favorites(&["/a", "/b", "/c"]);
        settings.move_favorite(Path::new("/b"), -1);
        assert_eq!(favorites(&settings), ["/b", "/a", "/c"]);
        settings.move_favorite(Path::new("/a"), 1);
        assert_eq!(favorites(&settings), ["/b", "/c", "/a"]);
    }

    #[test]
    fn move_favorite_clamps_large_deltas() {
        let mut settings = with_favorites(&["/a", "/b", "/c", "/d"]);
        settings.move_favorite(Path::new("/b"), 100);
        assert_eq!(favorites(&settings), ["/a", "/c", "/d", "/b"]);
        settings.move_favorite(Path::new("/d"), -100);
        assert_eq!(favorites(&settings), ["/d", "/a", "/c", "/b"]);
        settings.move_favorite(Path::new("/c"), isize::MAX);
        settings.move_favorite(Path::new("/a"), isize::MIN);
        assert_eq!(favorites(&settings), ["/a", "/d", "/b", "/c"]);
    }

    #[test]
    fn move_favorite_ignores_absent_paths_and_empty_lists() {
        let mut settings = with_favorites(&["/a", "/b"]);
        settings.move_favorite(Path::new("/missing"), 1);
        assert_eq!(favorites(&settings), ["/a", "/b"]);

        let mut empty = Settings::default();
        empty.move_favorite(Path::new("/a"), 1);
        empty.move_favorite(Path::new("/a"), -1);
        assert!(empty.favorites.is_empty());
    }

    #[test]
    fn toggle_section_adds_then_removes_only_that_id() {
        let mut settings = Settings {
            collapsed_sections: vec!["recents".into()],
            ..Settings::default()
        };
        settings.toggle_section("favorites");
        assert_eq!(settings.collapsed_sections, ["recents", "favorites"]);
        settings.toggle_section("favorites");
        assert_eq!(settings.collapsed_sections, ["recents"]);
    }

    #[test]
    fn defaults_match_the_documented_shape() {
        let settings = Settings::default();
        assert_eq!(settings.version, CURRENT_VERSION);
        assert!(settings.roots.is_empty());
        assert!(!settings.show_hidden_files);
        assert!(!settings.index_system_files); // OS folders excluded by default
        assert_eq!(settings.sort.by, SortBy::Name);
        assert!(settings.sort.ascending);
        assert!(settings.sort.directories_first);
        assert!(settings.confirm_delete);
        assert!(settings.delete_to_trash);
        assert!(settings.thumbnails_enabled);
        assert_eq!(settings.theme, ThemeMode::System);
        assert!(settings.transparency_effects);
        assert!(settings.folder_icons.is_empty());
        assert_eq!(settings.view, ViewMode::List);
        assert_eq!(settings.grid_zoom, 1);
        assert!(!settings.preview_open);
        assert_eq!(settings.preview_width, 280.);
        assert!(settings.favorites.is_empty());
        assert!(settings.collapsed_sections.is_empty());
        assert!(settings.keyboard_shortcuts.is_empty());
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nested").join("settings.json");
        let mut settings = Settings {
            roots: vec![PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b")],
            show_hidden_files: true,
            ..Default::default()
        };
        settings
            .folder_icons
            .insert(PathBuf::from("/tmp/holiday"), FolderIcon::Pictures);
        settings.sort.by = SortBy::Modified;
        settings.sort.ascending = false;
        settings
            .keyboard_shortcuts
            .insert("search".into(), "ctrl-alt-s".into());
        settings
            .keyboard_shortcuts
            .insert("view".into(), String::new());

        settings.save(&file).unwrap();
        let loaded = Settings::load(&file).unwrap();
        assert_eq!(loaded, settings);
    }

    #[test]
    fn folder_icon_choices_follow_parent_moves_and_copies() {
        let mut settings = Settings::default();
        settings
            .folder_icons
            .insert(PathBuf::from("/old/Photos"), FolderIcon::Pictures);
        settings.remap_folder_icons(Path::new("/old"), Path::new("/new"), false);
        assert!(!settings.folder_icons.contains_key(Path::new("/old/Photos")));
        assert_eq!(
            settings.folder_icons.get(Path::new("/new/Photos")),
            Some(&FolderIcon::Pictures)
        );
        settings.remap_folder_icons(Path::new("/new"), Path::new("/copy"), true);
        assert!(settings.folder_icons.contains_key(Path::new("/new/Photos")));
        settings.clear_folder_icons_under(Path::new("/copy"));
        assert!(
            !settings
                .folder_icons
                .contains_key(Path::new("/copy/Photos"))
        );
    }

    /// A file written before the transparency setting existed keeps the
    /// glass on.
    #[test]
    fn older_files_keep_transparency_on() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, r#"{"theme":"dark"}"#).unwrap();
        assert!(Settings::load(&file).unwrap().transparency_effects);
    }

    #[test]
    fn missing_file_is_plain_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::load(&dir.path().join("settings.json")).unwrap();
        assert_eq!(
            settings,
            Settings {
                onboarding_pending: true,
                ..Settings::default()
            }
        );
    }

    /// Existing users upgrade with a settings file that predates the key;
    /// they must not be sent through onboarding.
    #[test]
    fn a_file_without_the_onboarding_key_skips_onboarding() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, r#"{"show_hidden_files": true}"#).unwrap();
        assert!(!Settings::load(&file).unwrap().onboarding_pending);
    }

    #[test]
    fn first_run_honours_the_installer_crash_report_choice() {
        assert!(!Settings::first_run(Some(false)).share_diagnostics);
        assert!(Settings::first_run(Some(true)).share_diagnostics);
        // No installer choice (macOS/Linux, or a pre-privacy-page MSI) keeps
        // the opt-out default.
        assert_eq!(
            Settings::first_run(None),
            Settings {
                onboarding_pending: true,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn corrupt_file_is_an_error_not_silent_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, "{ not json").unwrap();
        let err = Settings::load(&file).unwrap_err();
        assert!(err.to_string().contains("settings.json"));
    }

    #[test]
    fn sparse_and_unknown_fields_are_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        // A newer filex may write fields this version doesn't know, and
        // an older file may lack fields this version added.
        std::fs::write(
            &file,
            r#"{ "version": 1, "show_hidden_files": true, "future": 42 }"#,
        )
        .unwrap();
        let settings = Settings::load(&file).unwrap();
        assert!(settings.show_hidden_files);
        assert_eq!(settings.sort, SortSettings::default());
        assert!(settings.keyboard_shortcuts.is_empty());
        assert!(settings.folder_icons.is_empty());
    }

    #[test]
    fn excluded_folder_list_defaults_and_round_trips() {
        let settings = Settings::default();
        assert!(settings.exclude_dev_folders);
        assert!(
            settings
                .excluded_folder_names
                .iter()
                .any(|n| n == "node_modules")
        );

        // A file written before FIL-28 gets the default list.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, r#"{ "version": 1 }"#).unwrap();
        let loaded = Settings::load(&file).unwrap();
        assert!(loaded.exclude_dev_folders, "upgrades start excluding too");
        assert_eq!(loaded.excluded_folder_names, settings.excluded_folder_names);

        // An edited list (including an emptied one) survives a save.
        for names in [vec!["build".to_owned()], Vec::new()] {
            let edited = Settings {
                exclude_dev_folders: true,
                excluded_folder_names: names,
                ..Default::default()
            };
            edited.save(&file).unwrap();
            assert_eq!(Settings::load(&file).unwrap(), edited);
        }
    }

    #[test]
    fn excluded_folder_input_is_validated() {
        assert_eq!(folder_name("  build \n").as_deref(), Some("build"));
        for bad in ["", "   ", ".", "..", "a/b", "a\\b", "/abs"] {
            assert_eq!(folder_name(bad), None, "{bad:?}");
        }
        let mut settings = Settings {
            excluded_folder_names: Vec::new(),
            ..Default::default()
        };
        assert!(settings.add_excluded_folder(" build "));
        assert!(
            !settings.add_excluded_folder("build"),
            "duplicates are dropped"
        );
        assert!(!settings.add_excluded_folder("src/build"));
        assert_eq!(settings.excluded_folder_names, ["build"]);
    }

    #[test]
    fn save_is_atomic_enough_to_leave_no_temp_behind() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        Settings::default().save(&file).unwrap();
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["settings.json"]);
    }

    /// A snapshot whose `preview_width` encodes its sequence number.
    fn tagged(seq: u64) -> Settings {
        Settings {
            preview_width: seq as f32,
            ..Default::default()
        }
    }

    #[test]
    fn writer_skips_a_snapshot_older_than_the_one_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let writer = SettingsWriter::new();
        let older = writer.next_seq();
        let newer = writer.next_seq();
        assert!(older < newer);

        assert!(writer.write(newer, &tagged(newer), &file).unwrap());
        assert!(!writer.write(older, &tagged(older), &file).unwrap());
        assert!(
            !writer.write(newer, &tagged(newer), &file).unwrap(),
            "an already written sequence is not written again"
        );
        assert_eq!(Settings::load(&file).unwrap().preview_width, newer as f32);
    }

    #[test]
    fn writer_retries_after_a_failed_save() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the file should be makes the rename fail.
        let file = dir.path().join("settings.json");
        std::fs::create_dir(&file).unwrap();
        let writer = SettingsWriter::new();
        let first = writer.next_seq();
        assert!(writer.write(first, &tagged(first), &file).is_err());

        std::fs::remove_dir(&file).unwrap();
        // The failed save did not count as written, so a retry of the same
        // snapshot still goes through.
        assert!(writer.write(first, &tagged(first), &file).unwrap());
        assert_eq!(Settings::load(&file).unwrap().preview_width, first as f32);
    }

    /// Regression for FIL-78: concurrent saves raced on one temp file, and
    /// an older snapshot could land last.
    #[test]
    fn concurrent_writes_keep_the_newest_snapshot_and_no_temp_file() {
        const N: u64 = 32;
        for round in 0..8u64 {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("settings.json");
            let writer = SettingsWriter::new();
            let mut order: Vec<u64> = (0..N).map(|_| writer.next_seq()).collect();
            // Deterministic shuffle that changes each round, so the newest
            // snapshot is often submitted before older ones.
            order.sort_by_key(|s| (s * 2_654_435_761 + round * 40_503) % 1_000_003);

            let barrier = Arc::new(std::sync::Barrier::new(N as usize));
            let handles: Vec<_> = order
                .into_iter()
                .map(|seq| {
                    let writer = writer.clone();
                    let file = file.clone();
                    let barrier = Arc::clone(&barrier);
                    std::thread::spawn(move || {
                        barrier.wait();
                        writer.write(seq, &tagged(seq), &file).unwrap()
                    })
                })
                .collect();
            let wrote = handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .filter(|&w| w)
                .count();
            assert!(wrote >= 1);

            let on_disk = Settings::load(&file).unwrap();
            assert_eq!(on_disk.preview_width, N as f32, "round {round}");
            let names: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert_eq!(names, vec!["settings.json"], "round {round}");
        }
    }
}

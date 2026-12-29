use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::time::SystemTime;

use anyhow::{Context as _, Result};

use crate::remote::{self, RemotePath};
use crate::settings::{GroupBy, SortBy, SortSettings};

mod badge;
mod date_order;
mod group;
mod platform;
pub mod watch;

pub use badge::Badge;
pub use group::{Groups, Layout, Line};

/// A single directory entry, sorted for display. GUI-free so it can be unit
/// tested and later swapped to be fed from the volume index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    /// Last modification time; `None` when the filesystem couldn't
    /// report one (sorts before every real timestamp).
    pub modified: Option<SystemTime>,
    /// Hidden by the platform's convention; the browse view filters on
    /// this unless the show-hidden-files setting is on.
    pub is_hidden: bool,
    /// What its icon's badge says. Links are known from the first read;
    /// the rest needs metadata, so it lands with [`backfill`].
    pub badge: Option<Badge>,
}

/// Whether an entry counts as hidden. The dotfile convention applies on
/// every platform (macOS Finder hides dotfiles too, and dot-named files
/// on Windows are almost always ported Unix tooling); Windows adds the
/// FILE_ATTRIBUTE_HIDDEN bit and macOS the Finder UF_HIDDEN flag, both
/// read from metadata we already fetched for the size.
fn is_hidden_entry(name: &str, metadata: Option<&std::fs::Metadata>) -> bool {
    if name.starts_with('.') {
        return true;
    }
    metadata.is_some_and(platform::has_hidden_flag)
}

/// Read a directory and return entries ordered by `sort`. Entries whose
/// metadata cannot be read are skipped rather than failing the whole
/// listing. One stat per entry is deliberate: browse directories are
/// small, and the search index never stats (see docs/roadmap.md).
///
/// A server's folder is asked for over its session.
pub fn read_dir_sorted(path: &Path, sort: &SortSettings) -> Result<Vec<Entry>> {
    if remote::is_remote(path) {
        let mut entries = remote::list_dir(path)?;
        sort_entries(&mut entries, sort);
        return Ok(entries);
    }
    let mut entries: Vec<Entry> = open_dir(path)?
        .filter_map(|dirent| {
            let dirent = dirent.ok()?;
            let file_type = dirent.file_type().ok()?;
            Some(entry(
                dirent.file_name().to_string_lossy().into_owned(),
                dirent.path(),
                file_type,
                dirent.metadata().ok().as_ref(),
            ))
        })
        .collect();

    sort_entries(&mut entries, sort);
    Ok(entries)
}

/// A first, fast read of a directory for the two-phase listing (FIL-25).
pub struct Listing {
    pub entries: Vec<Entry>,
    /// Whether size, mtime and the platform hidden flag are already filled
    /// in; if not, [`backfill`] fills them.
    pub complete: bool,
}

/// Whether ordering by `sort` needs the metadata a names-only listing
/// lacks. Such a listing can't be shown before its metadata without its
/// rows moving once it lands, so it is read in one phase.
pub fn sort_needs_metadata(sort: &SortSettings) -> bool {
    matches!(sort.by, SortBy::Size | SortBy::Modified)
        || matches!(sort.group, GroupBy::Size | GroupBy::Modified)
}

/// Phase one of the two-phase listing (FIL-25): names first, ordered by
/// `sort`, which must not [need metadata](sort_needs_metadata).
///
/// Windows: the directory enumeration (`FindNextFileW`) already carries
/// size, times and attributes, so this is the full listing. Elsewhere it
/// reads only names and the directory entry's file type (`d_type`, no
/// `lstat`), which on Linux is ~5x faster at 100k entries; size is 0,
/// mtime unknown, and only dotfiles count as hidden until [`backfill`].
pub fn read_dir_names(path: &Path, sort: &SortSettings) -> Result<Listing> {
    debug_assert!(!sort_needs_metadata(sort));
    if cfg!(windows) || remote::is_remote(path) {
        return Ok(Listing {
            entries: read_dir_sorted(path, sort)?,
            complete: true,
        });
    }
    Ok(Listing {
        entries: read_names(path, sort)?,
        complete: false,
    })
}

/// Names and file types only, no `lstat`; see [`read_dir_names`].
fn read_names(path: &Path, sort: &SortSettings) -> Result<Vec<Entry>> {
    let mut entries: Vec<Entry> = open_dir(path)?
        .filter_map(|dirent| {
            let dirent = dirent.ok()?;
            let file_type = dirent.file_type().ok()?;
            let name = dirent.file_name().to_string_lossy().into_owned();
            Some(entry(name, dirent.path(), file_type, None))
        })
        .collect();
    sort_entries(&mut entries, sort);
    Ok(entries)
}

/// Phase two: fill size, mtime and the platform hidden flag of a
/// [`read_dir_names`] listing from one `lstat` per entry, keeping its
/// order. `None` once `cancel` is set (checked every few hundred entries),
/// so a folder the user has already left stops costing I/O.
pub fn backfill(mut entries: Vec<Entry>, cancel: &AtomicBool) -> Option<Vec<Entry>> {
    for (ix, slot) in entries.iter_mut().enumerate() {
        if ix % 256 == 0 && cancel.load(AtomicOrdering::Relaxed) {
            return None;
        }
        let metadata = std::fs::symlink_metadata(&slot.path).ok();
        let name = std::mem::take(&mut slot.name);
        let path = std::mem::take(&mut slot.path);
        *slot = match &metadata {
            Some(metadata) => entry(name, path, metadata.file_type(), Some(metadata)),
            None => Entry {
                name,
                path,
                ..slot.clone()
            },
        };
    }
    Some(entries)
}

fn open_dir(path: &Path) -> Result<std::fs::ReadDir> {
    std::fs::read_dir(path).with_context(|| format!("reading directory {}", path.display()))
}

/// One listing entry; without `metadata`, size is 0, mtime unknown and
/// only the dotfile convention marks it hidden.
fn entry(
    name: String,
    path: PathBuf,
    file_type: std::fs::FileType,
    metadata: Option<&std::fs::Metadata>,
) -> Entry {
    let is_hidden = is_hidden_entry(&name, metadata);
    let badge = Badge::of(&name, &path, file_type, metadata);
    Entry {
        name,
        path,
        is_dir: file_type.is_dir(),
        size: metadata.map_or(0, |m| m.len()),
        modified: metadata.and_then(|m| m.modified().ok()),
        is_hidden,
        badge,
    }
}

/// Order `entries` per the sort settings. The `ascending` flag reverses
/// only the primary key: directories stay grouped first when
/// `directories_first` is set, and equal keys always tie-break by name
/// ascending so reversed orders don't scramble within groups. With "Group
/// By" on, sections come before everything else.
pub fn sort_entries(entries: &mut [Entry], sort: &SortSettings) {
    if sort.group == GroupBy::None {
        entries.sort_by(|a, b| compare_entries(a, b, sort));
        return;
    }
    let grouper = group::Grouper::new(sort);
    entries.sort_by(|a, b| {
        let sections = grouper.rank(a).cmp(&grouper.rank(b));
        sections.then_with(|| compare_entries(a, b, sort))
    });
}

fn compare_entries(a: &Entry, b: &Entry, sort: &SortSettings) -> Ordering {
    if sort.directories_first {
        let group = b.is_dir.cmp(&a.is_dir);
        if group != Ordering::Equal {
            return group;
        }
    }
    let primary = match sort.by {
        SortBy::Name => name_order(a, b),
        SortBy::Size => a.size.cmp(&b.size),
        // `None < Some(_)`: unknown mtimes sort before every real one.
        SortBy::Modified => a.modified.cmp(&b.modified),
        SortBy::Kind => kind_rank(a).cmp(&kind_rank(b)),
    };
    let primary = if sort.ascending {
        primary
    } else {
        primary.reverse()
    };
    primary.then_with(|| name_order(a, b))
}

/// Case-insensitive name order. ASCII names (nearly all) compare byte by
/// byte without allocating; anything else falls back to full Unicode
/// lowercasing.
fn name_order(a: &Entry, b: &Entry) -> Ordering {
    let (a, b) = (a.name.as_str(), b.name.as_str());
    if a.is_ascii() && b.is_ascii() {
        let a = a.bytes().map(|c| c.to_ascii_lowercase());
        a.cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
    } else {
        a.to_lowercase().cmp(&b.to_lowercase())
    }
}

/// Kind sorting groups by [`FileKind`] (in declaration order), then by
/// extension so e.g. all `.png`s sit together within Image.
fn kind_rank(entry: &Entry) -> (u8, String) {
    let rank = kind_order(FileKind::of(&entry.name, entry.is_dir));
    let ext = entry
        .name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    (rank, ext)
}

/// The order kinds are listed in.
fn kind_order(kind: FileKind) -> u8 {
    match kind {
        FileKind::Directory => 0,
        FileKind::Image => 1,
        FileKind::Video => 2,
        FileKind::Audio => 3,
        FileKind::Archive => 4,
        FileKind::Code => 5,
        FileKind::Document => 6,
        FileKind::Other => 7,
    }
}

/// Broad category of a file, derived from its extension — drives the
/// list icon and decides which files get thumbnails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FileKind {
    Directory,
    Image,
    Video,
    Audio,
    Archive,
    Code,
    Document,
    Other,
}

impl FileKind {
    pub fn of(name: &str, is_dir: bool) -> Self {
        if is_dir {
            return Self::Directory;
        }
        let Some(ext) = name
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
        else {
            return Self::Other;
        };
        Self::of_extension(&ext)
    }

    /// The kind a lowercase extension (no dot) implies.
    pub fn of_extension(ext: &str) -> Self {
        match ext {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tiff" | "tif" | "ico" => Self::Image,
            "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" => Self::Video,
            "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" => Self::Audio,
            "zip" | "tar" | "gz" | "bz2" | "xz" | "zst" | "7z" | "rar" | "dmg" | "iso" => {
                Self::Archive
            }
            "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "c" | "h" | "cpp" | "hpp" | "go"
            | "java" | "rb" | "sh" | "swift" | "kt" | "toml" | "yaml" | "yml" | "json" | "html"
            | "css" | "sql" => Self::Code,
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "rtf" => {
                Self::Document
            }
            _ => Self::Other,
        }
    }

    /// The Kind a list column shows for `name`: Finder-style specific
    /// ("Rust Source", "PNG Image", "Markdown") rather than the bare kind,
    /// which called most of a project "File" or "Code".
    pub fn describe(name: &str, is_dir: bool) -> String {
        if is_dir {
            return "Folder".into();
        }
        let Some(ext) = name
            .rsplit_once('.')
            .map(|(stem, ext)| (stem, ext.to_ascii_lowercase()))
            .filter(|(stem, _)| !stem.is_empty())
            .map(|(_, ext)| ext)
        else {
            // The plain-text files projects ship without an extension.
            let stem = name.split(['-', '_']).next().unwrap_or(name);
            return match stem.to_ascii_uppercase().as_str() {
                "LICENSE" | "LICENCE" | "README" | "CHANGELOG" | "AUTHORS" | "NOTICE"
                | "COPYING" => "Plain Text".into(),
                _ => "File".into(),
            };
        };
        let named = match ext.as_str() {
            "md" => "Markdown",
            "txt" => "Plain Text",
            "rs" => "Rust Source",
            "py" => "Python Source",
            "js" | "jsx" => "JavaScript",
            "ts" | "tsx" => "TypeScript",
            "json" => "JSON",
            "toml" => "TOML",
            "yaml" | "yml" => "YAML",
            "html" => "HTML",
            "css" => "CSS",
            "sh" => "Shell Script",
            "lock" => "Lock File",
            "pdf" => "PDF Document",
            _ => "",
        };
        if !named.is_empty() {
            return named.into();
        }
        let ext = ext.to_ascii_uppercase();
        match Self::of_extension(&ext.to_ascii_lowercase()) {
            Self::Image => format!("{ext} Image"),
            Self::Video => format!("{ext} Video"),
            Self::Audio => format!("{ext} Audio"),
            Self::Archive => format!("{ext} Archive"),
            Self::Code => format!("{ext} Source"),
            Self::Document => format!("{ext} Document"),
            Self::Directory | Self::Other => format!("{ext} File"),
        }
    }

    /// Human-readable kind name for the details panel.
    pub fn label(self) -> &'static str {
        match self {
            Self::Directory => "Folder",
            Self::Image => "Image",
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Archive => "Archive",
            Self::Code => "Code",
            Self::Document => "Document",
            Self::Other => "File",
        }
    }

    /// Emoji glyph shown in list rows (until a real icon set lands).
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Directory => "📁",
            Self::Image => "🖼",
            Self::Video => "🎬",
            Self::Audio => "🎵",
            Self::Archive => "📦",
            Self::Code => "⌨",
            Self::Document => "📄",
            Self::Other => "·",
        }
    }
}

/// A path as the user should see it. On Windows, `canonicalize` returns
/// verbatim paths (`\\?\C:\…`, `\\?\UNC\server\share\…`); this drops the
/// prefix when the plain form names the same file. Display only — keep
/// the `PathBuf` itself verbatim, since `starts_with` treats the two
/// prefix kinds as different.
pub fn display_path(path: &Path) -> String {
    if crate::drives::is_this_pc(path) {
        return crate::drives::THIS_PC_LABEL.to_string();
    }
    if crate::just_in::is_just_in(path) {
        return crate::just_in::LABEL.to_string();
    }
    if let Some(place) = RemotePath::of(path) {
        return place.url();
    }
    plain_path(path).to_string_lossy().into_owned()
}

/// `path` without a verbatim prefix when the plain Win32 form names the
/// same file; otherwise `path` unchanged. For APIs that mishandle `\\?\`,
/// such as Shell preview handlers that open the file by name.
pub fn plain_path(path: &Path) -> std::borrow::Cow<'_, Path> {
    #[cfg(windows)]
    if let Some(plain) = strip_verbatim(&path.to_string_lossy()) {
        return std::borrow::Cow::Owned(PathBuf::from(plain));
    }
    std::borrow::Cow::Borrowed(path)
}

/// A location's short name for tabs, headings and sidebar rows: the
/// folder's own name, or the whole path for a root ("C:\", "/"), which
/// has none. This PC shows by name, not as its reserved spelling.
pub fn location_label(path: &Path) -> String {
    if crate::drives::is_page(path) {
        return display_path(path);
    }
    if let Some(place) = RemotePath::of(path).filter(RemotePath::is_root) {
        return place.server.label();
    }
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| display_path(path))
}

/// The plain Win32 spelling of a verbatim path, or `None` when there is
/// none that means the same thing. Assumes Win32 path normalization:
/// without `\\?\`, paths of `MAX_PATH` (260) or more fail, trailing dots
/// and spaces on a component are trimmed, and DOS device names (`CON`,
/// `NUL.txt`, …) resolve to devices. Volume-GUID and other non-drive
/// verbatim paths are left alone. Pure string logic so it's tested on
/// every platform.
#[cfg_attr(not(windows), allow(dead_code))]
fn strip_verbatim(text: &str) -> Option<String> {
    const MAX_PATH: usize = 260;
    let rest = text.strip_prefix(r"\\?\")?;
    let plain = if let Some(unc) = rest.strip_prefix(r"UNC\") {
        format!(r"\\{unc}")
    } else {
        let bytes = rest.as_bytes();
        let is_drive = bytes.len() >= 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes.len() == 2 || bytes[2] == b'\\');
        if !is_drive {
            return None;
        }
        rest.to_string()
    };
    // Room for the terminating NUL, as MAX_PATH counts it.
    if plain.encode_utf16().count() >= MAX_PATH {
        return None;
    }
    let names = plain.trim_start_matches('\\').split('\\').skip(1);
    if names
        .clone()
        .any(|n| n.contains('/') || n.ends_with(['.', ' ']))
        || names.clone().any(is_dos_device)
    {
        return None;
    }
    Some(plain)
}

/// Whether Win32 would resolve this file name to a legacy DOS device.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_dos_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let upper = stem.to_ascii_uppercase();
    match upper.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        _ => {
            let b = upper.as_bytes();
            b.len() == 4
                && (upper.starts_with("COM") || upper.starts_with("LPT"))
                && b[3].is_ascii_digit()
        }
    }
}

/// Split a path into breadcrumb segments: each is the label to show
/// and the full path clicking it navigates to. The filesystem root
/// comes out as "/" on Unix; on Windows the drive prefix and root fold
/// into a single navigable "C:\" segment (the bare prefix "C:" is a
/// drive-relative path, not a location).
pub fn path_segments(path: &Path) -> Vec<(String, PathBuf)> {
    use std::path::Component;
    let mut segments = Vec::new();
    let mut acc = PathBuf::new();
    for comp in path.components() {
        acc.push(comp.as_os_str());
        match comp {
            Component::Prefix(_) => {}
            Component::RootDir => {
                segments.push((display_path(&acc), acc.clone()));
            }
            _ => segments.push((comp.as_os_str().to_string_lossy().into_owned(), acc.clone())),
        }
    }
    segments
}

/// The Modified column label, in the local time zone: the time for
/// today ("Today at 3:04 PM"), "Yesterday", the weekday within the past week,
/// "Mar 4" earlier this year, else "Mar 4, 2024". "Just now" under a
/// minute and for a future mtime (clock skew, restored backups) rather
/// than a nonsense date; "—" when the mtime is unknown.
pub fn format_modified(modified: Option<SystemTime>, now: SystemTime) -> String {
    format_modified_in(modified, now, &chrono::Local, date_order::day_first())
}

/// [`format_modified`] against an explicit time zone (tests pin UTC).
fn format_modified_in<Tz: chrono::TimeZone>(
    modified: Option<SystemTime>,
    now: SystemTime,
    tz: &Tz,
    day_first: bool,
) -> String
where
    Tz::Offset: std::fmt::Display,
{
    use chrono::{DateTime, Datelike as _, Utc};
    let Some(modified) = modified else {
        return "—".to_string();
    };
    if now
        .duration_since(modified)
        .map_or(true, |age| age.as_secs() < 60)
    {
        return "Just now".to_string();
    }
    let then = DateTime::<Utc>::from(modified).with_timezone(tz);
    let today = DateTime::<Utc>::from(now).with_timezone(tz);
    match (today.date_naive() - then.date_naive()).num_days() {
        // "Today at …": a bare time beside "Nov 1" read as a different
        // kind of value.
        0 => then.format("Today at %-I:%M %p").to_string(),
        1 => "Yesterday".to_string(),
        2..=6 => then.format("%A").to_string(),
        _ if then.year() == today.year() => then
            .format(if day_first { "%-d %b" } else { "%b %-d" })
            .to_string(),
        _ => then
            .format(if day_first { "%-d %b %Y" } else { "%b %-d, %Y" })
            .to_string(),
    }
}

/// A full local timestamp for the details panel ("Mar 4, 2024 at
/// 3:04 PM"), where there's room for the exact moment; "—" if unknown.
pub fn format_timestamp(time: Option<SystemTime>) -> String {
    format_timestamp_in(time, &chrono::Local, date_order::day_first())
}

fn format_timestamp_in<Tz: chrono::TimeZone>(
    time: Option<SystemTime>,
    tz: &Tz,
    day_first: bool,
) -> String
where
    Tz::Offset: std::fmt::Display,
{
    match time {
        Some(time) => chrono::DateTime::<chrono::Utc>::from(time)
            .with_timezone(tz)
            .format(if day_first {
                "%-d %b %Y at %-I:%M %p"
            } else {
                "%b %-d, %Y at %-I:%M %p"
            })
            .to_string(),
        None => "—".to_string(),
    }
}

pub fn format_size(bytes: u64) -> String {
    // Each platform's own convention, so a size here matches the one
    // Finder (decimal) or Explorer (binary) shows for the same file.
    format_size_in(
        bytes,
        if cfg!(target_os = "macos") {
            1000.0
        } else {
            1024.0
        },
    )
}

fn format_size_in(bytes: u64, step: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= step && unit < UNITS.len() - 1 {
        value /= step;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn kinds_are_named_specifically() {
        assert_eq!(FileKind::describe("main.rs", false), "Rust Source");
        assert_eq!(FileKind::describe("Cargo.lock", false), "Lock File");
        assert_eq!(FileKind::describe("shot.PNG", false), "PNG Image");
        assert_eq!(FileKind::describe("data.parquet", false), "PARQUET File");
        assert_eq!(FileKind::describe("LICENSE-MIT", false), "Plain Text");
        assert_eq!(FileKind::describe("Makefile", false), "File");
        assert_eq!(FileKind::describe(".gitignore", false), "File");
        assert_eq!(FileKind::describe("src", true), "Folder");
    }

    use super::*;
    use std::fs;

    #[test]
    fn verbatim_drive_and_unc_paths_lose_their_prefix() {
        let strip = |s: &str| strip_verbatim(s);
        assert_eq!(
            strip(r"\\?\C:\Users\yrvir").as_deref(),
            Some(r"C:\Users\yrvir")
        );
        assert_eq!(strip(r"\\?\D:\").as_deref(), Some(r"D:\"));
        assert_eq!(
            strip(r"\\?\UNC\nas\share\docs").as_deref(),
            Some(r"\\nas\share\docs")
        );
        assert_eq!(
            strip(r"\\?\C:\a.b\c d.txt").as_deref(),
            Some(r"C:\a.b\c d.txt")
        );
    }

    #[test]
    fn verbatim_paths_whose_plain_form_differs_are_kept() {
        let long = format!(r"\\?\C:\{}", "a".repeat(260));
        let unchanged = [
            long.as_str(),
            r"\\?\C:\dir.\file",
            r"\\?\C:\dir \file",
            r"\\?\C:\docs\NUL",
            r"\\?\C:\docs\com1.txt",
            r"\\?\C:\docs\Con .log",
            r"\\?\Volume{0b1c2d3e-0000-0000-0000-100000000000}\x",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1",
            r"\\?\C:foo",
        ];
        for path in unchanged {
            assert_eq!(strip_verbatim(path), None, "{path}");
        }
    }

    #[test]
    fn plain_paths_are_shown_as_is() {
        assert_eq!(strip_verbatim(r"C:\Users"), None);
        assert_eq!(display_path(Path::new("/home/me")), "/home/me");
    }

    #[test]
    fn dos_device_names_are_recognized() {
        for name in ["CON", "nul", "Aux.txt", "COM1", "lpt9.tar.gz", "CONIN$"] {
            assert!(is_dos_device(name), "{name}");
        }
        for name in ["CONSOLE", "com", "COM10", "nullable.txt", "Resume.pdf"] {
            assert!(!is_dos_device(name), "{name}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn canonical_paths_display_without_the_verbatim_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let canonical = dir.path().canonicalize().unwrap();
        assert!(canonical.to_string_lossy().starts_with(r"\\?\"));
        let shown = display_path(&canonical);
        assert!(!shown.starts_with(r"\\?\"), "{shown}");
        assert_eq!(Path::new(&shown).canonicalize().unwrap(), canonical);
        // Breadcrumb root reads "C:\", not "\\?\C:\".
        assert_eq!(path_segments(&canonical)[0].0, shown[..3]);
    }

    /// Regression: Space-bar previews of PDFs stayed blank. Workspace paths
    /// are canonical (`\\?\C:\…`), and handlers that open by file name,
    /// like PDF viewers, can't open the verbatim spelling.
    #[cfg(windows)]
    #[test]
    fn plain_path_drops_the_verbatim_prefix_only_when_safe() {
        assert_eq!(
            plain_path(Path::new(r"\\?\C:\docs\report.pdf")),
            Path::new(r"C:\docs\report.pdf")
        );
        assert_eq!(
            plain_path(Path::new(r"\\?\UNC\nas\share\a.pdf")),
            Path::new(r"\\nas\share\a.pdf")
        );
        let long = format!(r"\\?\C:\{}.pdf", "a".repeat(300));
        assert_eq!(plain_path(Path::new(&long)), Path::new(&long));
        assert_eq!(plain_path(Path::new(r"C:\a.pdf")), Path::new(r"C:\a.pdf"));
    }

    #[test]
    fn this_pc_displays_by_name_not_its_shell_spelling() {
        assert_eq!(display_path(&crate::drives::this_pc()), "This PC");
    }

    /// Regression: the tab and heading took the path's leaf, which for
    /// This PC is the whole `::{20D04FE0-…}` shell spelling.
    #[test]
    fn location_labels_use_the_leaf_and_name_this_pc() {
        assert_eq!(location_label(&crate::drives::this_pc()), "This PC");
        assert_eq!(location_label(Path::new("/home/me/docs")), "docs");
        assert_eq!(location_label(Path::new("/")), "/");
    }

    fn entry(name: &str, is_dir: bool) -> Entry {
        Entry {
            name: name.to_string(),
            path: PathBuf::from(name),
            is_dir,
            size: 0,
            modified: None,
            is_hidden: false,
            badge: None,
        }
    }

    fn sized(name: &str, size: u64) -> Entry {
        Entry {
            size,
            ..entry(name, false)
        }
    }

    fn names(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn sorts_directories_before_files() {
        let mut entries = vec![
            entry("aaa.txt", false),
            entry("zzz", true),
            entry("bbb.txt", false),
        ];
        sort_entries(&mut entries, &SortSettings::default());
        assert_eq!(names(&entries), ["zzz", "aaa.txt", "bbb.txt"]);
    }

    #[test]
    fn name_order_matches_lowercased_string_order() {
        let names = [
            "Beta",
            "alpha",
            "ÉCOLE",
            "ecole",
            "Zebra",
            "äpfel",
            "Straße",
            "STRASSE",
            "İstanbul",
            "a",
            "A",
            "ab",
            "",
            "10",
            "9",
        ];
        for a in names {
            for b in names {
                assert_eq!(
                    name_order(&entry(a, false), &entry(b, false)),
                    a.to_lowercase().cmp(&b.to_lowercase()),
                    "{a:?} vs {b:?}"
                );
            }
        }
    }

    #[test]
    fn sorts_names_case_insensitively() {
        let mut entries = vec![
            entry("Beta", false),
            entry("alpha", false),
            entry("GAMMA", false),
        ];
        sort_entries(&mut entries, &SortSettings::default());
        assert_eq!(names(&entries), ["alpha", "Beta", "GAMMA"]);
    }

    #[test]
    fn descending_keeps_directories_first_and_name_ties_ascending() {
        let sort = SortSettings {
            by: SortBy::Size,
            ascending: false,
            directories_first: true,
            group: GroupBy::None,
        };
        let mut entries = vec![
            sized("small.txt", 1),
            sized("big.txt", 100),
            entry("dir", true),
            sized("tie-b.txt", 5),
            sized("tie-a.txt", 5),
        ];
        sort_entries(&mut entries, &sort);
        // Directory stays on top despite descending; equal sizes keep
        // ascending name order.
        assert_eq!(
            names(&entries),
            ["dir", "big.txt", "tie-a.txt", "tie-b.txt", "small.txt"]
        );
    }

    #[test]
    fn directories_mix_in_when_grouping_is_off() {
        let sort = SortSettings {
            by: SortBy::Name,
            ascending: true,
            directories_first: false,
            group: GroupBy::None,
        };
        let mut entries = vec![entry("zeta", true), entry("alpha.txt", false)];
        sort_entries(&mut entries, &sort);
        assert_eq!(names(&entries), ["alpha.txt", "zeta"]);
    }

    #[test]
    fn sorts_by_modified_with_unknown_first() {
        let sort = SortSettings {
            by: SortBy::Modified,
            ascending: true,
            directories_first: true,
            group: GroupBy::None,
        };
        let epoch = SystemTime::UNIX_EPOCH;
        let mut old = entry("old.txt", false);
        old.modified = Some(epoch);
        let mut new = entry("new.txt", false);
        new.modified = Some(epoch + std::time::Duration::from_secs(1000));
        let unknown = entry("unknown.txt", false);
        let mut entries = vec![new.clone(), old.clone(), unknown.clone()];
        sort_entries(&mut entries, &sort);
        assert_eq!(names(&entries), ["unknown.txt", "old.txt", "new.txt"]);

        let sort = SortSettings {
            ascending: false,
            ..sort
        };
        let mut entries = vec![old, unknown, new];
        sort_entries(&mut entries, &sort);
        assert_eq!(names(&entries), ["new.txt", "old.txt", "unknown.txt"]);
    }

    #[test]
    fn sorts_by_kind_grouping_extensions_together() {
        let sort = SortSettings {
            by: SortBy::Kind,
            ascending: true,
            directories_first: true,
            group: GroupBy::None,
        };
        let mut entries = vec![
            entry("b.txt", false),
            entry("a.png", false),
            entry("c.rs", false),
            entry("z.jpg", false),
            entry("folder", true),
        ];
        sort_entries(&mut entries, &sort);
        // Directory first, then Image (.jpg before .png by extension),
        // then Code, then Document.
        assert_eq!(
            names(&entries),
            ["folder", "z.jpg", "a.png", "c.rs", "b.txt"]
        );
    }

    #[test]
    fn reads_real_directory_with_metadata() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("subdir")).unwrap();
        fs::write(dir.path().join("file.txt"), b"hello").unwrap();

        let entries = read_dir_sorted(dir.path(), &SortSettings::default()).unwrap();

        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "subdir");
        assert!(entries[0].is_dir);
        assert_eq!(entries[1].name, "file.txt");
        assert!(!entries[1].is_dir);
        assert_eq!(entries[1].size, 5);
        assert_eq!(entries[1].path, dir.path().join("file.txt"));
    }

    /// FIL-25: names first, then the backfill, ends where the one-phase
    /// listing does, in the same order.
    #[test]
    fn backfilled_names_match_the_full_listing() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("Sub")).unwrap();
        fs::write(dir.path().join("b.txt"), b"hello").unwrap();
        fs::write(dir.path().join("A.png"), vec![0; 4096]).unwrap();
        fs::write(dir.path().join(".hidden"), b"x").unwrap();
        for by in [SortBy::Name, SortBy::Kind] {
            let sort = SortSettings {
                by,
                ..SortSettings::default()
            };
            let names = read_names(dir.path(), &sort).unwrap();
            assert!(names.iter().all(|e| e.size == 0 && e.modified.is_none()));
            assert!(
                names
                    .iter()
                    .find(|e| e.name == ".hidden")
                    .unwrap()
                    .is_hidden
            );
            let filled = backfill(names, &AtomicBool::new(false)).unwrap();
            assert_eq!(
                filled,
                read_dir_sorted(dir.path(), &sort).unwrap(),
                "{by:?}"
            );
        }
    }

    #[test]
    fn a_cancelled_backfill_gives_up() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), b"a").unwrap();
        let names = read_names(dir.path(), &SortSettings::default()).unwrap();
        assert_eq!(backfill(names, &AtomicBool::new(true)), None);
    }

    /// Only orders that read size or mtime wait for the backfill.
    #[test]
    fn only_size_and_modified_sorts_need_metadata() {
        let needs = |by| {
            sort_needs_metadata(&SortSettings {
                by,
                ..SortSettings::default()
            })
        };
        assert!(!needs(SortBy::Name));
        assert!(!needs(SortBy::Kind));
        assert!(needs(SortBy::Size));
        assert!(needs(SortBy::Modified));
        for (group, needed) in [
            (GroupBy::Name, false),
            (GroupBy::Kind, false),
            (GroupBy::Modified, true),
            (GroupBy::Size, true),
        ] {
            let sort = SortSettings {
                group,
                ..SortSettings::default()
            };
            assert_eq!(sort_needs_metadata(&sort), needed, "{group:?}");
        }
    }

    /// On Windows the enumeration carries the metadata, so the first read
    /// is already complete; elsewhere it leaves the metadata to backfill.
    #[test]
    fn names_listing_is_complete_only_where_enumeration_has_metadata() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), b"abc").unwrap();
        let listing = read_dir_names(dir.path(), &SortSettings::default()).unwrap();
        assert_eq!(listing.complete, cfg!(windows));
        assert_eq!(listing.entries[0].size, if cfg!(windows) { 3 } else { 0 });
    }

    #[test]
    fn dotfiles_are_flagged_hidden_but_still_listed() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".dotfile"), b"").unwrap();
        fs::write(dir.path().join("visible.txt"), b"").unwrap();

        let entries = read_dir_sorted(dir.path(), &SortSettings::default()).unwrap();
        let flags: Vec<(&str, bool)> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.is_hidden))
            .collect();
        assert_eq!(flags, [(".dotfile", true), ("visible.txt", false)]);
    }

    #[test]
    fn hidden_classification_is_name_based_without_metadata() {
        assert!(is_hidden_entry(".git", None));
        assert!(!is_hidden_entry("src", None));
        assert!(!is_hidden_entry("a.txt", None));
    }

    #[test]
    fn empty_directory_yields_no_entries() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            read_dir_sorted(dir.path(), &SortSettings::default())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn missing_directory_reports_path_in_error() {
        let err = read_dir_sorted(
            Path::new("/nonexistent/filex-test"),
            &SortSettings::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("/nonexistent/filex-test"));
    }

    /// Non-UTF-8 filenames must browse correctly: lossy name for display,
    /// but the untouched OS path for navigation/opening. (The search
    /// index deliberately skips them — see index::walker.) Linux-only:
    /// APFS rejects such names outright (EILSEQ), which is exactly why
    /// the limitation is acceptable — CI's ubuntu runner executes this.
    #[cfg(target_os = "linux")]
    #[test]
    fn non_utf8_names_are_displayed_lossily_but_openable() {
        use std::os::unix::ffi::OsStrExt as _;
        let dir = tempfile::tempdir().unwrap();
        let raw = std::ffi::OsStr::from_bytes(b"caf\xE9.txt"); // latin-1 é
        let real_path = dir.path().join(raw);
        fs::write(&real_path, b"x").unwrap();

        let entries = read_dir_sorted(dir.path(), &SortSettings::default()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "caf\u{FFFD}.txt"); // replacement char
        assert_eq!(entries[0].path, real_path); // raw bytes preserved
        assert!(entries[0].path.exists());
    }

    #[test]
    fn file_kinds_classify_by_extension_case_insensitively() {
        assert_eq!(FileKind::of("x", true), FileKind::Directory);
        assert_eq!(FileKind::of("photo.JPG", false), FileKind::Image);
        assert_eq!(FileKind::of("song.flac", false), FileKind::Audio);
        assert_eq!(FileKind::of("clip.mkv", false), FileKind::Video);
        assert_eq!(FileKind::of("main.rs", false), FileKind::Code);
        assert_eq!(FileKind::of("notes.md", false), FileKind::Document);
        assert_eq!(FileKind::of("backup.tar.gz", false), FileKind::Archive);
        assert_eq!(FileKind::of("Makefile", false), FileKind::Other);
        assert_eq!(FileKind::of("weird.xyz", false), FileKind::Other);
    }

    #[test]
    #[cfg(not(target_os = "windows"))]
    fn path_segments_walk_from_root() {
        assert_eq!(
            path_segments(Path::new("/")),
            [("/".to_string(), PathBuf::from("/"))]
        );
        assert_eq!(
            path_segments(Path::new("/Users/nayan/code")),
            [
                ("/".to_string(), PathBuf::from("/")),
                ("Users".to_string(), PathBuf::from("/Users")),
                ("nayan".to_string(), PathBuf::from("/Users/nayan")),
                ("code".to_string(), PathBuf::from("/Users/nayan/code")),
            ]
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn path_segments_fold_drive_prefix_into_root() {
        assert_eq!(
            path_segments(Path::new(r"C:\Users\nayan")),
            [
                (r"C:\".to_string(), PathBuf::from(r"C:\")),
                ("Users".to_string(), PathBuf::from(r"C:\Users")),
                ("nayan".to_string(), PathBuf::from(r"C:\Users\nayan")),
            ]
        );
    }

    #[test]
    fn formats_modified_as_calendar_labels() {
        use chrono::{TimeZone as _, Utc};
        let at = |y, mo, d, h, mi| {
            Some(SystemTime::from(
                Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap(),
            ))
        };
        // Thursday 2026-10-22, 15:30 UTC.
        let now = at(2026, 10, 22, 15, 30).unwrap();
        let label = |t| format_modified_in(t, now, &Utc, false);
        assert_eq!(label(None), "—");
        assert_eq!(label(at(2026, 10, 22, 15, 30)), "Just now");
        assert_eq!(label(at(2026, 10, 22, 9, 5)), "Today at 9:05 AM");
        assert_eq!(label(at(2026, 10, 22, 0, 0)), "Today at 12:00 AM");
        assert_eq!(label(at(2026, 10, 21, 23, 59)), "Yesterday");
        assert_eq!(label(at(2026, 10, 19, 8, 0)), "Monday");
        // Six days back is still "this week"; seven falls to a date.
        assert_eq!(label(at(2026, 10, 16, 8, 0)), "Friday");
        assert_eq!(label(at(2026, 10, 15, 8, 0)), "Oct 15");
        assert_eq!(label(at(2026, 3, 4, 8, 0)), "Mar 4");
        assert_eq!(label(at(2025, 12, 31, 8, 0)), "Dec 31, 2025");
        // Future mtime (clock skew) degrades gracefully.
        assert_eq!(label(at(2026, 10, 23, 8, 0)), "Just now");
    }

    #[test]
    fn calendar_days_follow_the_time_zone() {
        use chrono::{FixedOffset, TimeZone as _, Utc};
        // 01:00 UTC on the 22nd is still the 21st five hours west.
        let now = SystemTime::from(Utc.with_ymd_and_hms(2026, 10, 22, 3, 0, 0).unwrap());
        let then = Some(SystemTime::from(
            Utc.with_ymd_and_hms(2026, 10, 22, 1, 0, 0).unwrap(),
        ));
        let west = FixedOffset::west_opt(5 * 3600).unwrap();
        assert_eq!(
            format_modified_in(then, now, &Utc, false),
            "Today at 1:00 AM"
        );
        assert_eq!(
            format_modified_in(then, now, &west, false),
            "Today at 8:00 PM"
        );
    }

    #[test]
    fn formats_full_timestamps() {
        use chrono::{TimeZone as _, Utc};
        let t = SystemTime::from(Utc.with_ymd_and_hms(2024, 3, 4, 15, 4, 0).unwrap());
        assert_eq!(
            format_timestamp_in(Some(t), &Utc, false),
            "Mar 4, 2024 at 3:04 PM"
        );
        assert_eq!(format_timestamp_in(None, &Utc, false), "—");
        // Regression: Filex wrote "Nov 1" where Quick Look, in a day-first
        // locale, wrote "1 Nov".
        assert_eq!(
            format_timestamp_in(Some(t), &Utc, true),
            "4 Mar 2024 at 3:04 PM"
        );
        let now = SystemTime::from(Utc.with_ymd_and_hms(2024, 10, 22, 15, 0, 0).unwrap());
        assert_eq!(format_modified_in(Some(t), now, &Utc, true), "4 Mar");
    }

    #[test]
    fn formats_sizes_across_units() {
        let binary = |b| format_size_in(b, 1024.0);
        assert_eq!(binary(0), "0 B");
        assert_eq!(binary(1023), "1023 B");
        assert_eq!(binary(1024), "1.0 KB");
        assert_eq!(binary(1536), "1.5 KB");
        assert_eq!(binary(1024 * 1024), "1.0 MB");
        assert_eq!(binary(5 * 1024 * 1024 * 1024), "5.0 GB");
        assert_eq!(binary(u64::MAX), "16777216.0 TB");
    }

    /// Regression: Filex said 215.4 KB where Finder's Quick Look said
    /// 221 KB for the same file.
    #[test]
    fn decimal_sizes_match_finder() {
        let decimal = |b| format_size_in(b, 1000.0);
        assert_eq!(decimal(999), "999 B");
        assert_eq!(decimal(220_571), "220.6 KB");
        assert_eq!(decimal(7_500_000_000), "7.5 GB");
    }
}

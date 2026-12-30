//! The app's asset source: bundled SVG icons (Phosphor Regular, MIT — see
//! `assets/icons/LICENSE`).
//!
//! gpui's `svg()` element loads an icon by path through the
//! [`gpui::AssetSource`] registered on the [`gpui::Application`]. As with
//! the bundled font, the SVGs are embedded into the binary
//! (`include_bytes!`) rather than read from a data directory, so the app
//! stays a single self-contained artifact and an icon can never fail to
//! load because of a missing file at runtime.
//!
//! Symbols (`assets/symbols/`, Phosphor Duotone) are the icon system's
//! two-tone set; see docs/design-icons.md.
//!
//! Icons are single-color: gpui rasterizes the SVG to a coverage mask
//! and fills it with the element's `text_color`, so the shape geometry
//! is what matters and every glyph is tinted from the active theme.

use std::borrow::Cow;

use anyhow::Result;
use gpui::{AssetSource, SharedString};

/// One embedded icon: its lookup path (`icons/<name>.svg`) and bytes.
macro_rules! icon {
    ($name:literal) => {
        (
            concat!("icons/", $name, ".svg"),
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/icons/",
                $name,
                ".svg"
            )) as &'static [u8],
        )
    };
}

/// One embedded symbol (`symbols/<name>.svg`): the icon system's two-tone
/// set, also embedded into file and folder artwork by `ui::icon_art`.
macro_rules! symbol {
    ($name:literal) => {
        (
            concat!("symbols/", $name, ".svg"),
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/symbols/",
                $name,
                ".svg"
            )) as &'static [u8],
        )
    };
}

/// Every bundled icon, keyed by the path callers pass to `svg().path()`.
const ICONS: &[(&str, &[u8])] = &[
    // File-type marks.
    icon!("folder"),
    icon!("tag"),
    icon!("feedback"),
    icon!("arrow-right"),
    icon!("image"),
    icon!("film"),
    icon!("music"),
    icon!("archive"),
    icon!("file-code"),
    icon!("file-text"),
    icon!("file"),
    icon!("code"),
    icon!("text"),
    icon!("video"),
    // UI glyphs.
    icon!("arrow-up"),
    icon!("download"),
    icon!("settings"),
    icon!("shield"),
    icon!("stack"),
    icon!("search"),
    icon!("chevron-left"),
    icon!("chevron-right"),
    icon!("chevron-up"),
    icon!("chevron-down"),
    icon!("list"),
    icon!("layout-grid"),
    icon!("minus"),
    icon!("plus"),
    icon!("panel-right"),
    icon!("house"),
    icon!("hard-drive"),
    icon!("server"),
    icon!("x"),
    icon!("refresh-cw"),
    icon!("loader-circle"),
    icon!("triangle-alert"),
    icon!("dot"),
    icon!("star"),
    icon!("clock"),
    icon!("trash-2"),
    icon!("sparkles"),
    icon!("keyboard"),
    icon!("check"),
    icon!("info"),
    // Context-menu verbs.
    icon!("scissors"),
    icon!("copy"),
    icon!("pencil"),
    icon!("share"),
    icon!("link"),
    icon!("terminal"),
    icon!("arrow-up-down"),
    icon!("clipboard"),
    icon!("external-link"),
    icon!("app-window"),
    icon!("folder-search"),
    icon!("palette"),
    // Window caption buttons (Windows): hairline 10px glyphs drawn for
    // filex in the Fluent caption style, not Phosphor.
    icon!("caption-minimize"),
    icon!("caption-maximize"),
    icon!("caption-restore"),
    icon!("caption-close"),
    // Icon-system symbols (two-tone: the secondary layer is 20% coverage,
    // so a tinted mask still shows both tones).
    symbol!("text"),
    symbol!("pdf"),
    symbol!("sheet"),
    symbol!("slides"),
    symbol!("image"),
    symbol!("video"),
    symbol!("audio"),
    symbol!("archive"),
    symbol!("code"),
    symbol!("font"),
    symbol!("app"),
    symbol!("home"),
    symbol!("desktop"),
    symbol!("download"),
    symbol!("drive"),
    symbol!("clock"),
    symbol!("star"),
    symbol!("trash"),
    symbol!("tray"),
];

/// Serves the embedded [`ICONS`]. Registered via
/// `Application::with_assets(Assets)`.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(p, _)| p.starts_with(path))
            .map(|(p, _)| SharedString::from(*p))
            .collect())
    }
}

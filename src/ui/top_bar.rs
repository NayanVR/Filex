//! The navigation bar (second row): the back/forward/refresh controls,
//! the editable current path, and the search box frame (the input
//! entity itself lives in the workspace).
//!
//! The traffic lights and the tab strip live one row *above* this now
//! (see [`super::tabs`]), so this bar no longer insets for them.

use gpui::{Div, ElementId, Rgba, SharedString, Stateful, div, prelude::*, px};

use super::button::IconSize;
use super::icon;
use super::theme::{Theme, fixed};

/// Bar height.
pub const TOP_BAR_HEIGHT: f32 = 48.;

/// Height of the path and search fields.
pub const FIELD_HEIGHT: f32 = 34.;

/// The bar container; children flow left-to-right. Borderless and
/// unfilled on the shell (the root paints it), continuous with the tab
/// bar above and the sidebar below.
pub fn top_bar() -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .h(px(TOP_BAR_HEIGHT))
        .flex_none()
        .px_3()
}

/// The shared text-field frame (path and search): a filled, outline-free
/// recess at rest; focus lifts it onto the canvas colour with an accent
/// ring, and `error` rings it in the warn colour instead. Callers set
/// the width and add the leading icon and input.
pub fn field(theme: &Theme, focused: bool, error: bool) -> Div {
    let ring = if error {
        Some(theme.warn)
    } else if focused {
        Some(theme.accent)
    } else {
        None
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .h(px(FIELD_HEIGHT))
        .px_3()
        .rounded_lg()
        // A transparent border at rest keeps the box the same size when
        // the ring appears.
        .border_1()
        .border_color(ring.unwrap_or(fixed::with_alpha(theme.border, 0.)))
        .bg(if focused { theme.bg } else { theme.field })
        .when(focused, |s| s.shadow(super::raised(theme)))
        .text_sm()
        .text_color(theme.text)
}

/// A small icon button (`icon` is an asset path like
/// `"icons/settings.svg"`). `color` tints the glyph explicitly — gpui's
/// `svg()` does not inherit an ancestor's text color, so pass
/// `theme.accent` here (not via a chained `.text_color`) to mark it
/// active. Callers chain `.on_click`.
pub fn toolbar_button(
    theme: &Theme,
    id: impl Into<ElementId>,
    icon: &'static str,
    color: Rgba,
) -> Stateful<Div> {
    super::button::icon_button(theme, id, icon, color, IconSize::Large)
}

/// The removable-search-chip strip, shown under the nav bar while a query
/// has recognized `key:value` filters. A wrapping row of pills, led by a
/// small "Filters" label so the strip reads as a distinct affordance
/// rather than a stray row of buttons.
pub fn filter_chip_strip(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1p5()
        .px_5()
        .pb(px(8.))
        .child(
            div()
                .flex_none()
                .mr_1()
                .text_xs()
                .text_color(theme.text_dim)
                .child("Filters"),
        )
}

/// One removable filter pill: an optional color dot (for `tag:`), the
/// label, and a trailing ✕ that reads as a close affordance (it lights up
/// on hover). The whole pill is the click target — callers chain
/// `.on_click` to remove the filter.
pub fn filter_chip(
    theme: &Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    dot: Option<Rgba>,
) -> Stateful<Div> {
    let (accent, hover, text) = (theme.accent, theme.hover, theme.text);
    let mut chip = div()
        .id(id)
        .group("filter-chip")
        .flex()
        .items_center()
        .gap_1p5()
        .h(px(22.))
        .pl_2()
        .pr_1p5()
        .rounded_full()
        // A tinted fill plus a hairline border reads as a discrete token,
        // not a flat highlight; the border warms to the accent on hover so
        // the whole pill signals "click to remove".
        .bg(theme.accent_selection)
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .text_xs()
        .text_color(text)
        .hover(move |s| s.border_color(accent));
    if let Some(dot) = dot {
        chip = chip.child(div().flex_none().size(px(7.)).rounded_full().bg(dot));
    }
    chip.child(label.into()).child(
        // A rounded hit-slug for the ✕ so it reads as its own close
        // control; it fills in on hover of the surrounding chip group.
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(15.))
            .rounded_full()
            .group_hover("filter-chip", move |s| s.bg(hover))
            .child(icon::ui_icon("icons/x.svg", theme.text_dim).size(px(11.))),
    )
}

/// Part of what a command matched that isn't a removable filter — the
/// words it looks for in file names. Same pill, no ✕, not a button.
pub fn plain_chip(theme: &Theme, label: impl Into<SharedString>) -> Div {
    // A pill like the others, outlined instead of filled and without an
    // ×: the term the sentence searched for, not a filter laid on it.
    div()
        .flex()
        .items_center()
        .h(px(22.))
        .px_2()
        .rounded_full()
        .border_1()
        .border_color(theme.control_border)
        .text_xs()
        .text_color(theme.text)
        .child(label.into())
}

/// An offered filter the search is *not* applying: an outlined pill with
/// a leading `+` instead of a fill and ✕, so it reads as "add this", not
/// "remove this". Used when names matched the query literally and its
/// phrases became suggestions. Callers chain `.on_click` to apply it.
pub fn suggestion_chip(
    theme: &Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let (accent, dim) = (theme.accent, theme.text_dim);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_1()
        .h(px(22.))
        .px_2()
        .rounded_full()
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .text_xs()
        .text_color(dim)
        .hover(move |s| s.border_color(accent).text_color(accent))
        .child("+")
        .child(label.into())
}

/// The magic toggle's edge, and the inset that leaves the same gap on its
/// right as above and below it inside a bordered [`field`].
const MAGIC_TOGGLE: f32 = 24.;
pub const MAGIC_TOGGLE_INSET: f32 = (FIELD_HEIGHT - 2. - MAGIC_TOGGLE) / 2.;

/// The magic-mode toggle that lives at the trailing edge of the search
/// box. `active` lights it in the accent colour and gives it a filled
/// background so the mode reads at a glance. The whole pill is the click
/// target; callers chain `.on_click`.
pub fn magic_toggle(theme: &Theme, active: bool) -> Stateful<Div> {
    let hover = theme.hover;
    let (bg, tint) = if active {
        (theme.selected, theme.accent)
    } else {
        (gpui::Rgba::from(gpui::transparent_black()), theme.text_dim)
    };
    div()
        .id("magic-toggle")
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(MAGIC_TOGGLE))
        .rounded_md()
        .bg(bg)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(icon::ui_icon("icons/sparkles.svg", tint).size(px(16.)))
}

/// The scope dropdown at the search box's left edge: the current scope
/// label and a chevron. `open` tints it accent so it reads as active
/// while its menu is up. Callers chain `.on_mouse_down` to open the menu.
pub fn scope_selector(theme: &Theme, label: impl Into<SharedString>, open: bool) -> Stateful<Div> {
    let hover = theme.hover;
    let text = if open { theme.accent } else { theme.text_dim };
    div()
        .id("scope-selector")
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .pl_1()
        .pr_1p5()
        .py_0p5()
        // A hairline after it, so "Anywhere" and the placeholder don't
        // read as one phrase.
        .border_r_1()
        .border_color(theme.border)
        .rounded_l_md()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .text_xs()
        .text_color(text)
        .child(label.into())
        .child(icon::ui_icon("icons/chevron-down.svg", text).size(px(12.)))
}

pub fn search_box(theme: &Theme, active: bool) -> Div {
    field(theme, active, false)
        // Fills its (centered) column but never gets absurdly wide, and
        // stays usable when the window is narrow.
        .w_full()
        .min_w(px(160.))
        .max_w(px(480.))
        // Belt-and-suspenders: the input scrolls its own text, but this
        // guarantees a long query can never paint past the box edge.
        .overflow_hidden()
        .child(icon::ui_icon("icons/search.svg", theme.text_dim).size(px(15.)))
}

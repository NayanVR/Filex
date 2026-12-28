//! Settings form controls: the categorized pane, choice controls, and toggle rows.
//!
//! Hand-rolled after checking the references (gpui ships no form
//! widgets; gpui-component's Switch is the pattern followed here, but
//! taking it as a dependency for one control isn't worth it). Rows are
//! presentation-only: the caller supplies current values and chains
//! `.on_click` to mutate the settings store.

use gpui::{
    AnyElement, App, BoxShadow, Div, ElementId, FontWeight, Rgba, SharedString, Stateful, Window,
    div, prelude::*, px, transparent_black,
};

use super::motion;
use super::theme::{Theme, fixed, mix};

/// Height of the strip holding "Settings" over the navigation and the
/// page's title and close button over the page.
const HEADER_HEIGHT: f32 = 56.;

/// The settings card: a centred modal panel floating over the browse
/// view, navigation on the left and the open page on the right. Callers
/// chain `.on_click` (to stop the backdrop's click-through).
/// Solid: its columns and groups paint their own fills.
pub fn settings_card(theme: &Theme, id: impl Into<ElementId>) -> Stateful<Div> {
    super::solid_card(theme)
        .id(id)
        .flex_row()
        .w(px(820.))
        .overflow_hidden()
}

/// The label + explanation stack shared by every settings row.
fn row_label(
    theme: &Theme,
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
) -> Div {
    let description = description.into();
    div()
        // Take the row's free space and allow shrinking below content width
        // (`min_w(0)`) so a long description wraps here instead of
        // overflowing the row and the modal.
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_0p5()
        .child(div().text_sm().text_color(theme.text).child(label.into()))
        .when(!description.is_empty(), |s| {
            s.child(note(theme, description))
        })
}

/// The shell of a settings row: label on the left, a control on the
/// right. Every row builds on it, so rows line up across pages.
fn row_shell() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap_4()
        .min_h(px(52.))
        .px_4()
        .py_2p5()
}

/// One toggleable setting: label + explanation on the left, a switch
/// showing `on` on the right. The whole row is the click target.
pub fn toggle_row(
    theme: &Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    on: bool,
) -> Stateful<Div> {
    row_shell()
        .id(id)
        .cursor_pointer()
        .child(row_label(theme, label, description))
        .child(Switch { theme: *theme, on })
}

/// A row with any control on the right: a button, segments, swatches.
/// An empty `description` leaves just the label.
pub fn action_row(
    theme: &Theme,
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    control: impl IntoElement,
) -> Div {
    row_shell()
        .child(row_label(theme, label, description))
        .child(control)
}

/// An [`action_row`] led by an icon, for entries that are things (folders)
/// rather than settings. `path` stays on one line, losing its middle.
pub fn item_row(
    theme: &Theme,
    icon: AnyElement,
    label: impl Into<SharedString>,
    path: impl Into<SharedString>,
    control: impl IntoElement,
) -> Div {
    row_shell()
        .gap_3()
        .child(icon)
        .child(
            row_label(theme, label, "").child(
                super::middle_truncated(path)
                    .w_full()
                    .text_xs()
                    .text_color(theme.text_dim),
            ),
        )
        .child(control)
}

/// The container for a segmented control (a pill split into [`segment`]s).
pub fn segmented(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .p(px(2.))
        .rounded_lg()
        .bg(theme.field)
}

/// One choice in a [`segmented`] control; `selected` raises it out of the
/// track (elevated fill + soft shadow), matching the list/grid toggle.
/// Callers chain `.on_click`.
pub fn segment(
    theme: &Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    let text = theme.text;
    let base = div()
        .id(id)
        .px_2p5()
        .py(px(3.))
        .rounded_md()
        .cursor_pointer()
        .text_xs()
        .child(label.into());
    if selected {
        // Same as the plan header's segments: an accent-tinted fill.
        base.bg(theme.selected)
            .text_color(theme.text)
            .font_weight(FontWeight::MEDIUM)
    } else {
        base.text_color(theme.text_dim)
            .hover(move |s| s.text_color(text))
    }
}

/// The container for a row of accent [`swatch`]es. Wraps
/// so the swatches + hex field never overflow the settings row.
pub fn swatch_row() -> Div {
    div().flex().flex_none().items_center().gap_1()
}

/// One accent-color swatch: a filled dot, ringed in its own colour when
/// selected. Callers
/// chain `.on_click`.
pub fn swatch(id: impl Into<ElementId>, color: Rgba, selected: bool) -> Stateful<Div> {
    let ring = if selected {
        color
    } else {
        gpui::Rgba::from(transparent_black())
    };
    div()
        .id(id)
        .size(px(24.))
        .rounded_full()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .border_2()
        .border_color(ring)
        .child(div().size(px(14.)).rounded_full().bg(color))
}

/// The switch pill: accent track with the knob at the end when on, grey
/// track with the knob at the start when off. The knob slides on a change,
/// and only then: opening a page draws every switch already settled.
#[derive(IntoElement)]
struct Switch {
    theme: Theme,
    on: bool,
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { theme, on } = self;
        // Keyed under the row's own id, so one key serves every switch.
        let state = window.use_keyed_state("switch", cx, |_, _| (on, motion::Toggle::default()));
        let t = state.update(cx, |(shown, toggle), _| {
            if *shown != on {
                *shown = on;
                toggle.start(on);
            }
            toggle.fraction(on, window)
        });
        const TRAVEL: f32 = 16.;
        div()
            .flex_none()
            .w(px(36.))
            .h(px(20.))
            .rounded_full()
            .p(px(2.))
            .bg(mix(theme.control_border, theme.accent, t))
            .child(
                div()
                    .size(px(16.))
                    .ml(px(TRAVEL * t))
                    .rounded_full()
                    .bg(fixed::white())
                    .shadow(vec![
                        BoxShadow::new(px(0.), px(1.), gpui::Hsla::from(theme.float_shadow))
                            .blur_radius(px(2.)),
                    ]),
            )
    }
}

/// The left column: the window's title over the page list.
pub fn navigation(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(200.))
        .h_full()
        .px_3()
        .gap_0p5()
        // gpui clips children to the card's box but not its radius, so the
        // tinted column rounds its own outer corners to match the card.
        .rounded_l_xl()
        .bg(theme.dialog_footer)
        .border_r_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(HEADER_HEIGHT))
                .px_2()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .child("Settings"),
        )
}

/// One page in the [`navigation`]. The open one is raised out of the
/// column, like the active tab.
pub fn navigation_item(
    theme: &Theme,
    label: &'static str,
    icon: &'static str,
    active: bool,
) -> Stateful<Div> {
    let (hover, text) = (theme.hover, theme.text);
    let base = div()
        .id(label)
        .flex()
        .flex_none()
        .items_center()
        .h(px(32.))
        .px_2()
        .gap_2p5()
        .rounded_lg()
        .text_sm()
        .cursor_pointer();
    let (base, ink) = if active {
        let base = base
            .bg(theme.control)
            .shadow(super::raised(theme))
            .text_color(text)
            .font_weight(FontWeight::MEDIUM);
        (base, theme.accent)
    } else {
        let base = base
            .text_color(theme.text_dim)
            .hover(move |s| s.bg(hover).text_color(text));
        (base, theme.text_dim)
    };
    base.child(super::icon::ui_icon(icon, ink).size(px(16.)))
        .child(label)
}

/// The right column: a pinned strip with the page's title and `close`,
/// above the scrolling `body` (a [`page`]).
pub fn content(
    theme: &Theme,
    title: &'static str,
    close: impl IntoElement,
    body: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .rounded_r_xl()
        .bg(theme.bg)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .h(px(HEADER_HEIGHT))
                .pl_6()
                .pr_3()
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(close),
        )
        .child(body)
}

/// The scrolling part of a page, wrapping `body` so its bottom padding is
/// scrolled into reach too (see `sidebar::scroll_area`).
pub fn page(id: &'static str, body: Div) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("settings-page-{id}")))
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        // Scrolled by the workspace's `motion::SmoothScroll` (tracked
        // handle + wheel listener), not gpui's instant line jumps.
        .overflow_hidden()
        .child(
            body.flex()
                .flex_col()
                .flex_none()
                .gap_6()
                .px_6()
                .pt_1()
                .pb_6(),
        )
}

/// A titled part of a page: a heading and, unless empty, one line of
/// explanation above the caller's groups and notes.
pub fn section(theme: &Theme, title: &'static str, description: &'static str) -> Div {
    div().flex().flex_col().flex_none().gap_2().child(
        div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(title),
            )
            .when(!description.is_empty(), |s| {
                s.child(note(theme, description))
            }),
    )
}

/// Rows that belong together, on one raised surface with a hairline
/// between each pair.
pub fn group(theme: &Theme, rows: impl IntoIterator<Item = AnyElement>) -> Div {
    let mut group = div()
        .flex()
        .flex_col()
        .flex_none()
        .rounded_xl()
        .border_1()
        .border_color(theme.border)
        .bg(theme.stripe);
    for (ix, row) in rows.into_iter().enumerate() {
        if ix > 0 {
            group = group.child(div().flex_none().h(px(1.)).mx_4().bg(theme.border));
        }
        group = group.child(row);
    }
    group
}

/// A theme choice: a miniature Filex window painted with that theme's own
/// colours, above its name. `previews` holds one palette, or two for the
/// theme that follows the system (split down the middle).
pub fn theme_card(
    theme: &Theme,
    id: &'static str,
    label: &'static str,
    previews: &[Theme],
    selected: bool,
) -> Stateful<Div> {
    let hover = theme.control_border;
    let last = previews.len().saturating_sub(1);
    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .child(
            div()
                .flex()
                .w_full()
                .h(px(88.))
                .p(px(3.))
                .rounded_xl()
                .border_2()
                .border_color(if selected { theme.accent } else { theme.border })
                .when(!selected, |s| s.hover(move |s| s.border_color(hover)))
                .children(previews.iter().enumerate().map(|(ix, preview)| {
                    mini_window(preview)
                        .when(ix == 0, |s| s.rounded_l_lg())
                        .when(ix == last, |s| s.rounded_r_lg())
                })),
        )
        .child(
            div()
                .text_xs()
                .text_color(if selected { theme.text } else { theme.text_dim })
                .when(selected, |s| s.font_weight(FontWeight::MEDIUM))
                .child(label),
        )
}

/// The picture inside a [`theme_card`]: shell, sidebar lines, and a canvas
/// with three file rows, the middle one selected.
fn mini_window(theme: &Theme) -> Div {
    let line = |color: Rgba| div().h(px(3.)).rounded_full().bg(color);
    let faint = fixed::with_alpha(theme.text_dim, 0.5);
    let row = |selected: bool| {
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .p(px(4.))
            .rounded(px(3.))
            .when(selected, |s| s.bg(theme.selected))
            .child(
                div()
                    .flex_none()
                    .size(px(6.))
                    .rounded(px(2.))
                    .bg(theme.accent),
            )
            .child(line(if selected { theme.text } else { faint }).flex_1())
    };
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .gap(px(6.))
        .p(px(6.))
        .bg(theme.panel)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(16.))
                .pt(px(6.))
                .gap(px(6.))
                .children((0..4).map(|_| line(faint))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .p(px(4.))
                .gap(px(4.))
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg)
                .children([false, true, false].map(row)),
        )
}

/// A short list of facts under a heading, each led by the same icon.
pub fn fact_list(
    theme: &Theme,
    title: &'static str,
    icon: &'static str,
    ink: Rgba,
    facts: &[&'static str],
) -> Div {
    section(theme, title, "")
        .flex_1()
        .min_w_0()
        .children(facts.iter().map(|fact| {
            div()
                .flex()
                .items_start()
                .gap_2()
                // Centred on the first line of a fact that wraps.
                .child(super::icon::ui_icon(icon, ink).size(px(14.)).mt(px(2.)))
                .child(note(theme, *fact))
        }))
}

pub fn note(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .text_xs()
        .text_color(theme.text_dim)
        .child(text.into())
}

pub fn shortcut_row(theme: &Theme, label: &'static str, aliases: String) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .px_4()
        .py_1p5()
        .min_h(px(40.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().child(label))
                .when(!aliases.is_empty(), |s| {
                    s.child(note(theme, format!("Also {aliases}")))
                }),
        )
}

pub fn shortcut_button(
    theme: &Theme,
    id: &'static str,
    label: String,
    recording: bool,
) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("shortcut-{id}")))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .min_w(px(40.))
        .h(px(24.))
        .px_2()
        .rounded_md()
        .border_1()
        .border_color(if recording {
            theme.accent
        } else {
            theme.control_border
        })
        .bg(if recording {
            theme.selected
        } else {
            theme.control
        })
        .text_xs()
        .text_color(if recording { theme.accent } else { theme.text })
        .cursor_pointer()
        .hover(|s| s.border_color(theme.accent))
        .child(label)
}

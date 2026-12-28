//! The right-hand details / preview panel (block 5).
//!
//! Presentation only: a fixed-width column with a large preview area
//! over the selected item's name and a stack of "label — value"
//! metadata rows. The workspace supplies the values (and fetches the
//! lazy ones — created time, image dimensions — off-thread).

use gpui::{
    Context, Div, ElementId, Render, Rgba, SharedString, Stateful, Window, div, prelude::*, px,
};

use filex::tags::TagColor;

use super::theme::{Theme, fixed};

/// Narrowest the panel may be persisted/resized to.
pub const MIN_WIDTH: f32 = 220.;
/// Widest the panel may be persisted/resized to.
pub const MAX_WIDTH: f32 = 480.;
/// Space kept for the file list and its layout controls beside the preview.
pub const MIN_CONTENT_WIDTH: f32 = 360.;

/// Clamp a persisted/requested width into the allowed range.
pub fn clamp_width(width: f32) -> f32 {
    width.clamp(MIN_WIDTH, MAX_WIDTH)
}

/// Fit a saved width into the workspace without squeezing the file list.
/// `available` excludes the sidebar. The preference itself remains unchanged.
pub fn fitted_width(requested: f32, available: f32) -> f32 {
    clamp_width(requested).min((available - MIN_CONTENT_WIDTH).max(MIN_WIDTH))
}

/// The width a drag of the panel's left edge to `pointer_x` asks for. The
/// panel ends at the canvas's right edge, [`CANVAS_INSET`] inside the window.
pub fn dragged_width(viewport_width: f32, pointer_x: f32) -> f32 {
    clamp_width(viewport_width - CANVAS_INSET - pointer_x)
}

/// The content canvas's right margin (`mr_2`) and border.
const CANVAS_INSET: f32 = 9.;

/// Marks a drag of the panel's divider. Draws nothing under the pointer:
/// the panel itself follows it.
#[derive(Clone, Copy)]
pub struct ResizeDrag;

impl Render for ResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// The grab strip along the panel's left edge. The window root watches for
/// [`ResizeDrag`] moves and sets the width.
pub fn resize_handle(theme: &Theme) -> Stateful<Div> {
    div()
        .id("details-resize")
        .absolute()
        .left_0()
        .top_0()
        .h_full()
        .w(px(6.))
        .cursor_col_resize()
        .hover(|s| s.bg(theme.border))
        .on_drag(ResizeDrag, |drag, _, _, cx| cx.new(|_| *drag))
}

/// A scrollable details column with a quiet heading. No fill of its own:
/// it sits on the canvas, and painting one would square off the canvas's
/// rounded right corners (gpui clips children to a box, not a radius).
pub fn panel(theme: &Theme, width: f32) -> Stateful<Div> {
    div()
        .id("details-panel")
        .flex()
        .flex_col()
        .flex_none()
        .w(px(clamp_width(width)))
        .h_full()
        .p_4()
        .gap_3()
        .border_l_1()
        .border_color(theme.border)
        .overflow_y_scroll()
        .child(section_label(theme, "Details"))
}

/// The large preview area holding an image or a big file icon, centered.
/// `well` is false for an item with nothing to preview (a folder): its
/// icon sits on the panel itself, half as tall, rather than in an empty
/// dark tile that looked like a preview that failed to load.
pub fn preview_box(theme: &Theme, well: bool) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .w_full()
        .h(px(if well { 180. } else { 104. }))
        .flex_none()
        .rounded_xl()
        .when(well, |b| b.bg(theme.panel))
        .overflow_hidden()
}

/// The item name heading (wraps onto a second line if needed).
pub fn title(theme: &Theme, name: impl Into<SharedString>) -> Stateful<Div> {
    let name = name.into();
    div()
        .id("details-title")
        .tooltip(super::tooltip::text_tooltip(name.clone(), *theme))
        .flex_none()
        .w_full()
        .line_clamp(2)
        .text_ellipsis()
        // Under the centred icon, as Finder's inspector has it.
        .text_center()
        .text_base()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child(name)
}

/// A "label — value" metadata row: dim label left, value right.
pub fn meta_row(
    theme: &Theme,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
) -> Stateful<Div> {
    let label = label.into();
    let value = value.into();
    div()
        .id(label.clone())
        .tooltip(super::tooltip::text_tooltip(value.clone(), *theme))
        .flex()
        .flex_none()
        .justify_between()
        .items_start()
        .gap_4()
        .text_xs()
        .child(div().flex_none().text_color(theme.text_dim).child(label))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_right()
                .text_color(theme.text)
                .child(div().w_full().line_clamp(3).text_ellipsis().child(value)),
        )
}

/// A metadata row for long values (a folder path): the dim label above,
/// the value below at full width and left-aligned, so it wraps as one
/// readable block instead of ragged right-aligned fragments.
pub fn meta_block(
    theme: &Theme,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
) -> Stateful<Div> {
    let label = label.into();
    let value = value.into();
    div()
        .id(label.clone())
        .tooltip(super::tooltip::text_tooltip(value.clone(), *theme))
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .text_xs()
        .child(div().text_color(theme.text_dim).child(label))
        .child(
            div()
                .w_full()
                .text_color(theme.text)
                .line_clamp(3)
                .text_ellipsis()
                .child(value),
        )
}

/// A thin section divider.
pub fn divider(theme: &Theme) -> Div {
    div().flex_none().h(px(1.)).bg(theme.border)
}

/// A dim section label (e.g. the "Tags" heading above the chips).
pub fn section_label(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .text_xs()
        .text_color(theme.text_dim)
        .child(text.into())
}

/// The solid dot color for a tag (dim grey when it has no color).
pub fn tag_dot_color(theme: &Theme, color: Option<TagColor>) -> Rgba {
    color.map(fixed::tag).unwrap_or(theme.text_dim)
}

/// A small filled circle — the color dot inside chips and swatches.
fn dot(color: Rgba, diameter: f32) -> Div {
    div()
        .flex_none()
        .size(px(diameter))
        .rounded_full()
        .bg(color)
}

/// A tag chip: a rounded pill with a color dot and the tag name, tinted
/// by the tag's color. The whole chip is one click target (opens the
/// editor for that tag); callers chain `.on_click`.
pub fn tag_chip(
    theme: &Theme,
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    color: Option<TagColor>,
) -> Stateful<Div> {
    // A faint wash of the tag color behind the pill (theme hover when
    // uncolored), lifting a touch on hover.
    let (bg, hover_bg) = match color {
        Some(c) => {
            let solid = fixed::tag(c);
            (
                Rgba {
                    a: 0x1f as f32 / 255.,
                    ..solid
                },
                Rgba {
                    a: 0x33 as f32 / 255.,
                    ..solid
                },
            )
        }
        None => (theme.hover, theme.selected),
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .py_1()
        .rounded_full()
        .bg(bg)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .child(dot(tag_dot_color(theme, color), 7.))
        .child(div().text_xs().text_color(theme.text).child(name.into()))
}

/// The "add a tag" affordance: a bordered pill with a plus. Callers chain
/// `.on_click` to open the editor for a new tag.
pub fn add_tag_chip(theme: &Theme, id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .px_2()
        .py_1()
        .rounded_full()
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .text_xs()
        .text_color(theme.text_dim)
        .hover(|s| s.bg(theme.hover))
        .child("+ Tag")
}

/// A color swatch in the picker: a filled dot for a color, or a hollow
/// ring for "no color". `selected` rings it in the accent color. Callers
/// chain `.on_click`.
pub fn tag_swatch(
    theme: &Theme,
    id: impl Into<ElementId>,
    color: Option<TagColor>,
    selected: bool,
) -> Stateful<Div> {
    let ring = if selected { theme.accent } else { theme.border };
    let base = div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded_full()
        .border_1()
        .border_color(ring)
        .cursor_pointer();
    match color {
        Some(c) => base.child(dot(fixed::tag(c), 12.)),
        // "No color": an empty ring, dim-filled so it reads as a target.
        None => base.bg(theme.hover),
    }
}

/// The inline tag editor container (input + swatches + buttons), a
/// bordered card that appears under the chips while editing.
pub fn tag_editor_box(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .mt_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.bg)
}

/// A row that wraps its children (the chip strip and the swatch strip).
pub fn wrap_row() -> Div {
    div().flex().flex_wrap().items_center().gap_1()
}

/// Centered dim message when nothing is selected.
pub fn empty(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .items_center()
        .justify_center()
        .gap_3()
        .child(super::icon::ui_icon("icons/panel-right.svg", theme.text_dim).size(px(28.)))
        .child(
            div()
                .w(px(180.))
                .text_center()
                .text_sm()
                .text_color(theme.text_dim)
                .child(text.into()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_saved_preview_leaves_room_for_files_in_a_small_window() {
        let available = 860. - crate::ui::sidebar::SIDEBAR_WIDTH;
        let preview = fitted_width(MAX_WIDTH, available);
        assert!(preview >= MIN_WIDTH);
        assert!(available - preview >= MIN_CONTENT_WIDTH);
    }

    #[test]
    fn preview_recovers_its_saved_width_when_the_window_grows() {
        let requested = 440.;
        assert!(fitted_width(requested, 644.) < requested);
        assert_eq!(fitted_width(requested, 1100.), requested);
    }

    #[test]
    fn fitted_preview_clamps_out_of_range_preferences() {
        assert_eq!(fitted_width(10., 1100.), MIN_WIDTH);
        assert_eq!(fitted_width(1000., 1100.), MAX_WIDTH);
    }
}

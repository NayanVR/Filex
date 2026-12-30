//! The multi-line form of the input: wrapped rows, vertical scrolling and
//! row-wise caret movement. Every row is its own shaped line, so an offset
//! where a line wraps always belongs to the row it starts.

use super::*;

/// One row on screen, covering `range` of the content (no line break).
pub(super) struct Row {
    range: Range<usize>,
    line: ShapedLine,
}

/// What the last frame drew, for mouse, caret and IME positions.
#[derive(Default)]
pub(super) struct AreaLayout {
    rows: Vec<Row>,
    line_height: Pixels,
    /// The caret and text length last scrolled to. The view follows the
    /// caret only when these change, so the wheel can leave it behind.
    followed: (usize, usize),
}

/// The row `offset` is on: the last one starting at or before it.
fn row_at(starts: impl Iterator<Item = usize>, offset: usize) -> usize {
    starts
        .take_while(|&start| start <= offset)
        .count()
        .saturating_sub(1)
}

impl AreaLayout {
    fn row_of(&self, offset: usize) -> usize {
        row_at(self.rows.iter().map(|row| row.range.start), offset)
    }

    /// Top left of the caret at `offset`, from the top of the text.
    fn position(&self, offset: usize) -> Point<Pixels> {
        let row = self.row_of(offset);
        let x = self.rows.get(row).map_or(px(0.), |r| {
            r.line.x_for_index(offset.saturating_sub(r.range.start))
        });
        point(x, self.line_height * row as f32)
    }
}

impl SearchInput {
    /// Make this a text area: it wraps, Enter starts a new line and
    /// Cmd/Ctrl+Enter is left for the owner to submit with.
    pub fn set_multiline(&mut self) {
        self.area = Some(AreaLayout::default());
        self.propagate_empty = false;
    }

    /// The offsets where the caret can sit on `row`. The end of a wrapped
    /// row is the next row's start, so the last stop is one short of it.
    fn row_stops(&self, area: &AreaLayout, row: usize) -> Range<usize> {
        let range = area.rows[row].range.clone();
        let wraps = (area.rows.get(row + 1)).is_some_and(|next| next.range.start == range.end);
        if wraps {
            range.start..self.previous_boundary(range.end).max(range.start)
        } else {
            range
        }
    }

    fn index_on_row(&self, area: &AreaLayout, row: usize, x: Pixels) -> usize {
        let stops = self.row_stops(area, row);
        (stops.start + area.rows[row].line.closest_index_for_x(x)).min(stops.end)
    }

    /// The offset nearest a window position, or `None` in a one-line input.
    pub(super) fn area_index_at(&self, position: Point<Pixels>) -> Option<usize> {
        let area = self.area.as_ref()?;
        let bounds = self.last_bounds?;
        if self.content.is_empty() || area.rows.is_empty() {
            return Some(0);
        }
        let y = (position.y - bounds.top() + self.scroll_offset).max(px(0.));
        let row = ((y / area.line_height) as usize).min(area.rows.len() - 1);
        Some(self.index_on_row(area, row, position.x - bounds.left()))
    }

    /// Where `range` starts, in window coordinates, for the IME popup.
    pub(super) fn area_bounds(
        &self,
        range: &Range<usize>,
        bounds: Bounds<Pixels>,
    ) -> Option<Bounds<Pixels>> {
        let area = self.area.as_ref()?;
        let at = area.position(range.start);
        let origin = bounds.origin + point(at.x, at.y - self.scroll_offset);
        Some(Bounds::new(origin, size(px(2.), area.line_height)))
    }

    /// The first and last caret stops of the caret's row; the whole text in
    /// a one-line input.
    pub(super) fn line_stops(&self) -> Range<usize> {
        match &self.area {
            Some(area) if !area.rows.is_empty() && !self.content.is_empty() => {
                self.row_stops(area, area.row_of(self.cursor_offset()))
            }
            _ => 0..self.content.len(),
        }
    }

    /// The offset one row above or below the caret, or the text's edge.
    /// ponytail: keeps no goal column, so crossing a short line loses it.
    fn vertical(&self, down: bool) -> usize {
        let edge = if down { self.content.len() } else { 0 };
        let Some(area) = self.area.as_ref().filter(|_| !self.content.is_empty()) else {
            return edge;
        };
        let caret = self.cursor_offset();
        let row = area.row_of(caret);
        let target = if down {
            row.checked_add(1).filter(|&row| row < area.rows.len())
        } else {
            row.checked_sub(1)
        };
        target.map_or(edge, |row| {
            self.index_on_row(area, row, area.position(caret).x)
        })
    }

    pub(super) fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(None, "\n", window, cx);
    }

    pub(super) fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.vertical(false), cx);
    }

    pub(super) fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.vertical(true), cx);
    }

    pub(super) fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.vertical(false), cx);
    }

    pub(super) fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.vertical(true), cx);
    }

    pub(super) fn on_scroll(
        &mut self,
        event: &gpui::ScrollEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(area) = &self.area {
            // Clamped to the text when it is next drawn.
            self.scroll_offset -= event.delta.pixel_delta(area.line_height).y;
            cx.stop_propagation();
            cx.notify();
        }
    }
}

/// Fills its parent and paints the wrapped text.
pub(super) struct AreaElement {
    pub(super) input: Entity<SearchInput>,
}

pub(super) struct AreaPrepaint {
    layout: AreaLayout,
    scroll: Pixels,
}

/// Wrap `text` to `width`, one shaped line per row.
fn shape_rows(
    text: &SharedString,
    run: &TextRun,
    marked: Option<Range<usize>>,
    font_size: Pixels,
    width: Pixels,
    window: &Window,
) -> Vec<Row> {
    let system = window.text_system();
    let wrapped = system
        .shape_text(
            text.clone(),
            font_size,
            std::slice::from_ref(run),
            Some(width),
            None,
        )
        .unwrap_or_default();
    let mut ranges = Vec::new();
    let mut start = 0;
    for line in &wrapped {
        let mut from = start;
        for wrap in line.wrap_boundaries() {
            let at = start + line.runs()[wrap.run_ix].glyphs[wrap.glyph_ix].index;
            ranges.push(from..at);
            from = at;
        }
        ranges.push(from..start + line.len());
        start += line.len() + 1;
    }
    let marked = marked.unwrap_or(0..0);
    ranges
        .into_iter()
        .map(|range| {
            let clamp = |at: usize| at.clamp(range.start, range.end);
            let (from, to) = (clamp(marked.start), clamp(marked.end));
            let part = |len, underline| TextRun {
                len,
                underline,
                ..run.clone()
            };
            let underline = UnderlineStyle {
                color: Some(run.color),
                thickness: px(1.),
                wavy: false,
            };
            let runs: Vec<_> = [
                part(from - range.start, None),
                part(to - from, Some(underline)),
                part(range.end - to, None),
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect();
            let shown = SharedString::from(text[range.clone()].to_string());
            Row {
                line: system.shape_line(shown, font_size, &runs, None),
                range,
            }
        })
        .collect()
}

impl Element for AreaElement {
    type RequestLayoutState = ();
    type PrepaintState = AreaPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let theme = *cx.theme();
        let input = self.input.read(cx);
        let style = window.text_style();
        let (text, color) = if input.content.is_empty() {
            (input.placeholder.clone(), gpui::Hsla::from(theme.text_dim))
        } else {
            (input.content.clone(), style.color)
        };
        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        // Room for the caret after the last character of a full row.
        let width = bounds.size.width - px(2.);
        let marked = input.marked_range.clone();
        let caret = input.cursor_offset();
        let layout = AreaLayout {
            rows: shape_rows(&text, &run, marked, font_size, width, window),
            line_height,
            followed: (caret, input.content.len()),
        };

        let mut scroll = input.scroll_offset;
        if (input.area.as_ref()).is_none_or(|last| last.followed != layout.followed) {
            let top = layout.position(caret).y;
            scroll = scroll.min(top).max(top + line_height - bounds.size.height);
        }
        let text_height = line_height * layout.rows.len() as f32;
        let max = (text_height - bounds.size.height).max(px(0.));
        AreaPrepaint {
            layout,
            scroll: scroll.clamp(px(0.), max),
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let theme = *cx.theme();
        let input = self.input.read(cx);
        let focus_handle = input.focus_handle.clone();
        let selected = input.selected_range.clone();
        let caret = input.cursor_offset();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        let focused = focus_handle.is_focused(window);
        let AreaPrepaint { layout, scroll } = prepaint;
        let line_height = layout.line_height;
        let top = bounds.origin - point(px(0.), *scroll);
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            for (nth, row) in layout.rows.iter().enumerate() {
                let origin = top + point(px(0.), line_height * nth as f32);
                if origin.y + line_height < bounds.top() || origin.y > bounds.bottom() {
                    continue;
                }
                let (from, to) = (
                    selected.start.max(row.range.start),
                    selected.end.min(row.range.end),
                );
                if focused && !selected.is_empty() && from <= to {
                    let x = |at: usize| row.line.x_for_index(at - row.range.start);
                    // A selected line break shows as a sliver past the text.
                    let past = if selected.end > row.range.end {
                        px(4.)
                    } else {
                        px(0.)
                    };
                    window.paint_quad(fill(
                        Bounds::new(
                            origin + point(x(from), px(0.)),
                            size(x(to) - x(from) + past, line_height),
                        ),
                        theme.accent_selection,
                    ));
                }
                row.line
                    .paint(origin, line_height, gpui::TextAlign::Left, None, window, cx)
                    .ok();
            }
            if focused && selected.is_empty() {
                window.paint_quad(fill(
                    Bounds::new(top + layout.position(caret), size(px(2.), line_height)),
                    theme.accent,
                ));
            }
        });
        let (layout, scroll) = (std::mem::take(layout), *scroll);
        self.input.update(cx, |input, _| {
            input.area = Some(layout);
            input.last_bounds = Some(bounds);
            input.scroll_offset = scroll;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::row_at;

    /// Rows "ab ", "cd" (wrapped at 3) and, after a line break, "" at 6.
    #[test]
    fn a_wrap_offset_belongs_to_the_row_it_starts() {
        let row = |offset| row_at([0, 3, 6].into_iter(), offset);
        assert_eq!([0, 2, 3, 5, 6].map(row), [0, 0, 1, 1, 2]);
    }
}

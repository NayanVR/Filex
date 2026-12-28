//! The shelf: files gathered from any folder, kept at the bottom of the
//! window while browsing on, then moved, copied, zipped, shared or dragged
//! out together. It holds paths, not files: nothing on disk changes until
//! one of its actions runs.

use super::*;

const HEIGHT: f32 = 44.;
const CHIP_MAX: f32 = 180.;
/// The archive made from several items, in Finder's words.
const ARCHIVE_NAME: &str = "Archive.zip";

#[derive(Debug, Clone, PartialEq)]
pub(super) struct ShelfItem {
    pub path: PathBuf,
    pub is_dir: bool,
}

impl Workspace {
    /// Put items on the shelf. What each one is gets read off the UI thread;
    /// one that is gone is left out.
    pub(super) fn add_to_shelf(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() || self.picker.is_some() {
            return;
        }
        fa::track(ev::FeatureUsed {
            feature: ev::Feature::Shelf,
            items: Some(paths.len()),
        });
        cx.spawn(async move |this, cx| {
            let items: Vec<ShelfItem> = cx
                .background_executor()
                .spawn(async move {
                    (paths.into_iter())
                        .filter_map(|path| {
                            let is_dir = if is_remote(&path) {
                                matches!(
                                    remote::stat(&path).ok()?.kind,
                                    remote::fs::Kind::Dir | remote::fs::Kind::Link { to_dir: true }
                                )
                            } else {
                                std::fs::metadata(&path).ok()?.is_dir()
                            };
                            Some(ShelfItem { path, is_dir })
                        })
                        .collect()
                })
                .await;
            this.update(cx, |this, cx| {
                for item in items {
                    if !this.shelf.iter().any(|known| known.path == item.path) {
                        this.shelf.push(item);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn add_selected_to_shelf(&mut self, cx: &mut Context<Self>) {
        let paths = self.selected_paths().into_iter().map(|(p, _)| p).collect();
        self.add_to_shelf(paths, cx);
    }

    /// Files are over the window: offer the shelf as a place to drop them.
    pub(super) fn files_dragged(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.dragging_files, true) {
            cx.notify();
        }
    }

    fn shelf_paths(&self) -> Vec<PathBuf> {
        self.shelf.iter().map(|item| item.path.clone()).collect()
    }

    /// The folder on screen, when there is one to put the shelf's items in.
    fn shelf_destination(&self) -> Option<PathBuf> {
        (!self.at_page() && self.query.is_empty()).then(|| self.cwd.clone())
    }

    /// Bring everything on the shelf to the folder on screen. Moved items
    /// leave the shelf as they land; copied ones stay for the next folder.
    pub(super) fn shelf_to_here(&mut self, mode: ClipMode, cx: &mut Context<Self>) {
        let Some(folder) = self.shelf_destination() else {
            return;
        };
        self.drop_onto(folder.clone(), self.shelf_paths(), mode, cx);
        if mode == ClipMode::Cut {
            // Already where they were wanted.
            self.shelf
                .retain(|item| item.path.parent() != Some(folder.as_path()));
        }
        cx.notify();
    }

    fn compress_shelf(&mut self, cx: &mut Context<Self>) {
        let paths = self.shelf_paths();
        if self.refuse_on_server(&paths, "Compressing", cx) {
            return;
        }
        let here = (self.shelf_destination()).filter(|folder| !is_remote(folder));
        let dest = here
            .filter(|_| paths.len() > 1)
            .map(|folder| folder.join(ARCHIVE_NAME));
        self.spawn_compress(paths, dest, cx);
    }

    /// A drag that takes everything on the shelf, or just one item of it.
    fn shelf_drag(&self, only: Option<usize>, theme: Theme) -> Option<DragItems> {
        let items = match only {
            Some(ix) => std::slice::from_ref(self.shelf.get(ix)?),
            None => &self.shelf[..],
        };
        let lead = items.first()?;
        DragItems::new(
            items.iter().map(|item| item.path.clone()).collect(),
            items.iter().map(|item| item.is_dir).collect(),
            (leaf(&lead.path), lead.is_dir),
            theme,
        )
    }

    /// Take drops of files from Filex or another app.
    fn shelf_drop_target(
        &self,
        el: gpui::Stateful<gpui::Div>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let highlight = theme.accent_selection;
        el.drag_over::<DragItems>(move |s, _, _, _| s.bg(highlight))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(highlight))
            .on_drop(cx.listener(|this, items: &DragItems, _window, cx| {
                this.add_to_shelf(items.paths.clone(), cx);
            }))
            .on_drop(cx.listener(|this, files: &ExternalPaths, _window, cx| {
                this.add_to_shelf(files.paths().to_vec(), cx);
            }))
    }

    /// The shelf, or while files are dragged and it is empty, a place over
    /// the list to drop them: a bar would move the drop targets under the
    /// pointer.
    pub(super) fn render_shelf(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.dragging_files &= cx.has_active_drag();
        if self.picker.is_some() {
            return None;
        }
        let theme = *cx.theme();
        if !self.shelf.is_empty() {
            return Some(self.render_shelf_bar(cx));
        }
        if !self.dragging_files {
            return None;
        }
        let hint = div()
            .id("shelf-hint")
            .debug_selector(|| "shelf-hint".into())
            .flex()
            .items_center()
            .gap_2()
            .h(px(HEIGHT))
            .px_4()
            .rounded_xl()
            .border_1()
            .border_dashed()
            .border_color(theme.accent)
            .bg(theme.elevated)
            .shadow_lg()
            .text_sm()
            .child(ui::icon::ui_icon("icons/stack.svg", theme.accent).size(px(18.)))
            .child("Drop here to keep on the shelf");
        Some(
            div()
                .absolute()
                .bottom(px(44.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(self.shelf_drop_target(hint, &theme, cx))
                .into_any_element(),
        )
    }

    fn render_shelf_bar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *cx.theme();
        let count = self.shelf.len();
        let handle = div()
            .id("shelf-all")
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h_full()
            .pl_3()
            .pr_2()
            .cursor_grab()
            .child(ui::icon::ui_icon("icons/stack.svg", theme.accent).size(px(18.)))
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child("Shelf"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.text_dim)
                    .child(count.to_string()),
            )
            .tooltip(ui::tooltip::text_tooltip(
                "Drag to take everything on the shelf",
                theme,
            ));
        let handle = drag_source(handle, self.shelf_drag(None, theme));
        let mut chips = div()
            .id("shelf-items")
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_1()
            .overflow_x_scroll();
        for (ix, item) in self.shelf.iter().enumerate() {
            let name = leaf(&item.path);
            let hover = theme.hover;
            let icon = if item.is_dir {
                ui::icon::folder_icon(&theme, filex::settings::FolderIcon::Plain, 18.)
            } else {
                ui::icon::file_icon(&theme, &name, 18.)
            };
            let chip = div()
                .id(("shelf-item", ix))
                .flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .h(px(28.))
                .max_w(px(CHIP_MAX))
                .pl_2()
                .pr_1()
                .rounded_md()
                .text_xs()
                .hover(move |s| s.bg(hover))
                .child(icon)
                .child(div().min_w_0().truncate().child(name))
                .child(
                    ui::button::icon_button(
                        &theme,
                        ("shelf-remove", ix),
                        "icons/x.svg",
                        theme.text_dim,
                        ui::button::IconSize::Small,
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _window, cx| {
                            if ix < this.shelf.len() {
                                this.shelf.remove(ix);
                            }
                            cx.notify();
                        },
                    )),
                )
                .tooltip(ui::tooltip::text_tooltip(display_path(&item.path), theme));
            chips = chips.child(drag_source(chip, self.shelf_drag(Some(ix), theme)));
        }
        let action = |id: &'static str, label: &'static str, variant| {
            ui::button::button(&theme, id, label, variant, ui::button::Size::Small)
        };
        let icon = |id: &'static str, icon: &'static str, tip: &'static str| {
            ui::button::icon_button(
                &theme,
                id,
                icon,
                theme.text_dim,
                ui::button::IconSize::Medium,
            )
            .tooltip(ui::tooltip::text_tooltip(tip, theme))
        };
        let here = self.shelf_destination().is_some();
        let share =
            menu_model::Capabilities::current().share && self.shelf.iter().any(|item| !item.is_dir);
        let actions = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .pr_2()
            .when(here, |row| {
                row.child(
                    action("shelf-copy", "Copy Here", ui::button::Variant::Secondary).on_click(
                        cx.listener(|this, _: &ClickEvent, _window, cx| {
                            this.shelf_to_here(ClipMode::Copy, cx);
                        }),
                    ),
                )
                .child(
                    action("shelf-move", "Move Here", ui::button::Variant::Primary).on_click(
                        cx.listener(|this, _: &ClickEvent, _window, cx| {
                            this.shelf_to_here(ClipMode::Cut, cx);
                        }),
                    ),
                )
            })
            .child(
                icon("shelf-zip", "icons/archive.svg", "Compress to ZIP").on_click(
                    cx.listener(|this, _: &ClickEvent, _window, cx| this.compress_shelf(cx)),
                ),
            )
            .children(share.then(|| {
                icon("shelf-share", "icons/share.svg", "Share").on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| {
                        this.share_paths(this.shelf_paths(), window, cx);
                    },
                ))
            }))
            .child(
                icon(
                    "shelf-clear",
                    "icons/x.svg",
                    "Clear the shelf. The files stay where they are.",
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                    this.shelf.clear();
                    cx.notify();
                })),
            );
        let bar = ui::job::jobs_bar(&theme)
            .id("shelf")
            .debug_selector(|| "shelf".into())
            .flex_row()
            .flex_none()
            .items_center()
            .h(px(HEIGHT))
            .child(handle)
            .child(chips)
            .child(actions);
        self.shelf_drop_target(bar, &theme, cx).into_any_element()
    }
}

/// Make `el` draggable, inside Filex and out to other apps.
fn drag_source(
    el: gpui::Stateful<gpui::Div>,
    items: Option<DragItems>,
) -> gpui::Stateful<gpui::Div> {
    let Some(items) = items else {
        return el;
    };
    el.on_drag(items, |items, position, _window, cx| {
        cx.new(|_| items.clone().at(position))
    })
    .external_drag_payload(|items: &DragItems, _, _| items.external_payload())
}

/// Keep the shelf in step with something Filex did. An item that was moved
/// or deleted has been dealt with and leaves; one that got a new name, or is
/// in a folder that did, is followed.
pub(super) fn follow(shelf: &mut Vec<ShelfItem>, op: &ops::AppliedOp, undo: bool) {
    let (from, to) = match op {
        ops::AppliedOp::Moved { from, to } | ops::AppliedOp::Renamed { from, to } => {
            if undo {
                (to, from)
            } else {
                (from, to)
            }
        }
        ops::AppliedOp::Deleted { original: gone, .. } if !undo => {
            shelf.retain(|item| !item.path.starts_with(gone));
            return;
        }
        // What undo takes away again.
        ops::AppliedOp::Copied { to: gone, .. } | ops::AppliedOp::Created { path: gone }
            if undo =>
        {
            shelf.retain(|item| !item.path.starts_with(gone));
            return;
        }
        _ => return,
    };
    if matches!(op, ops::AppliedOp::Moved { .. }) && !undo {
        shelf.retain(|item| item.path != *from);
    }
    for item in shelf {
        if item.path == *from {
            item.path = to.clone();
        } else if let Ok(rest) = item.path.strip_prefix(from) {
            item.path = to.join(rest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shelf(paths: &[&str]) -> Vec<ShelfItem> {
        (paths.iter())
            .map(|path| ShelfItem {
                path: path.into(),
                is_dir: false,
            })
            .collect()
    }

    #[test]
    fn items_leave_once_dealt_with_and_are_followed_when_renamed() {
        let mut items = shelf(&["/in/a.txt", "/in/sub/b.txt", "/other/c.txt"]);
        let moved = |from: &str, to: &str| ops::AppliedOp::Moved {
            from: from.into(),
            to: to.into(),
        };
        follow(&mut items, &moved("/in/a.txt", "/docs/a.txt"), false);
        assert_eq!(items, shelf(&["/in/sub/b.txt", "/other/c.txt"]));
        // Its folder went somewhere else; the item wasn't what was moved.
        follow(&mut items, &moved("/in/sub", "/docs/sub"), false);
        assert_eq!(items, shelf(&["/docs/sub/b.txt", "/other/c.txt"]));
        follow(&mut items, &moved("/in/sub", "/docs/sub"), true);
        assert_eq!(items, shelf(&["/in/sub/b.txt", "/other/c.txt"]));
        let renamed = ops::AppliedOp::Renamed {
            from: "/other/c.txt".into(),
            to: "/other/d.txt".into(),
        };
        follow(&mut items, &renamed, false);
        assert_eq!(items, shelf(&["/in/sub/b.txt", "/other/d.txt"]));
        let copied = ops::AppliedOp::Copied {
            from: "/x/d.txt".into(),
            to: "/other/d.txt".into(),
        };
        follow(&mut items, &copied, false);
        assert_eq!(items.len(), 2);
        follow(&mut items, &copied, true);
        assert_eq!(items, shelf(&["/in/sub/b.txt"]));
    }
}

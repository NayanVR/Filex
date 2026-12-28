//! The "Just in" page: files that turned up lately, anywhere, waiting to be
//! put away. Like This PC it is a location (tabs, history and the path field
//! carry it) that isn't a folder. Its rows are the index's answer
//! ([`filex::just_in`]), kept in `Workspace::arrivals` so the page opens at
//! once and the sidebar can count them.

use super::*;
use crate::ui::icon_art::Symbol;
use filex::just_in;

/// Two lines of text beside a preview big enough to tell screenshots apart.
const ROW_HEIGHT: f32 = 56.;
const PREVIEW: f32 = 36.;

/// How soon after an index change the list is asked for again: on screen,
/// and when only the sidebar's count shows it.
// ponytail: asks the index for a week of changes each time (~150 ms of the
// daemon's time on a large disk); have the daemon push arrivals if that shows.
const REFRESH_SHOWN: std::time::Duration = std::time::Duration::from_secs(1);
const REFRESH_HIDDEN: std::time::Duration = std::time::Duration::from_secs(60);

impl Workspace {
    pub(super) fn at_just_in(&self) -> bool {
        just_in::is_just_in(&self.cwd)
    }

    /// Whether the active tab shows one of Filex's own pages, not a folder.
    pub(super) fn at_page(&self) -> bool {
        filex::drives::is_page(&self.cwd)
    }

    /// Put the page on screen from what is already known, then ask again.
    pub(super) fn show_just_in(&mut self, cx: &mut Context<Self>) {
        self.path_request = self.path_request.wrapping_add(1);
        self.path_loading = false;
        self.nav_pending = None;
        self.restart_backfill();
        self.install_arrivals(cx);
        self.arrivals_epoch = None;
        self.poll_arrivals(cx);
    }

    fn install_arrivals(&mut self, cx: &mut Context<Self>) {
        self.folder_stale = false;
        let page = just_in::location();
        let lead = self
            .selection
            .lead()
            .filter(|_| self.listed_dir == page && self.at_just_in());
        let rows = self.arrivals.clone().unwrap_or_default();
        self.install_listing(&page, rows, true, cx);
        // A filed row leaves; the next one takes its place, so a pile can be
        // worked through from the keyboard.
        if let Some(lead) = lead
            && self.selection.is_empty()
            && !self.entries.is_empty()
        {
            self.selection.select_one(lead.min(self.entries.len() - 1));
        }
        self.refresh_preview(cx);
        cx.notify();
    }

    /// Ask the index for the list again if it has changed since. Called with
    /// every service poll, so the common case must cost nothing.
    pub(super) fn poll_arrivals(&mut self, cx: &mut Context<Self>) {
        // A list held back by an open menu or dialog goes up once that closes.
        if self.at_just_in() {
            self.refresh_if_stale(cx);
        }
        let epoch = Some(self.daemon_status.epoch);
        let wait = if self.at_just_in() {
            REFRESH_SHOWN
        } else {
            REFRESH_HIDDEN
        };
        if self.arrivals_task.is_some()
            || self.arrivals_epoch == epoch
            || (self.arrivals_epoch.is_some() && self.arrivals_at.elapsed() < wait)
        {
            return;
        }
        let Some(client) = self.service.clone() else {
            return;
        };
        self.arrivals_epoch = epoch;
        self.arrivals_at = std::time::Instant::now();
        let (filed, habits) = (self.filed.clone(), self.habits.clone());
        self.arrivals_task = Some(cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let found = just_in::find(&client, &filed, &Default::default())?;
                    let suggested = suggest_folders(&habits, &found);
                    anyhow::Ok((found, suggested))
                })
                .await;
            this.update(cx, |this, cx| {
                this.arrivals_task = None;
                match found {
                    Ok((found, suggested)) => {
                        if this.suggested != suggested {
                            this.suggested = suggested;
                            cx.notify();
                        }
                        this.set_arrivals(found, cx);
                    }
                    Err(err) => tracing::debug!("just in: {err:#}"),
                }
            })
            .ok();
        }));
    }

    pub(super) fn set_arrivals(&mut self, found: Vec<Entry>, cx: &mut Context<Self>) {
        let paths = |entries: &[Entry]| -> Vec<PathBuf> {
            entries.iter().map(|entry| entry.path.clone()).collect()
        };
        if self
            .arrivals
            .as_deref()
            .is_some_and(|known| paths(known) == paths(&found))
        {
            return;
        }
        self.arrivals = Some(found);
        if self.at_just_in() {
            if self.refresh_blocked() {
                self.folder_stale = true;
            } else {
                self.install_arrivals(cx);
            }
        }
        cx.notify();
    }

    /// Keep the list in step with what Filex itself just did, before the
    /// index hears of it.
    pub(super) fn follow_filing(
        &mut self,
        applied: &[ops::AppliedOp],
        undo: bool,
        cx: &mut Context<Self>,
    ) {
        let now = std::time::SystemTime::now();
        for op in applied {
            self.filed.follow(op, undo, now);
            if let (ops::AppliedOp::Moved { from: gone, .. }, false)
            | (ops::AppliedOp::Deleted { original: gone, .. }, false) = (op, undo)
                && let Some(arrivals) = &mut self.arrivals
            {
                arrivals.retain(|entry| !entry.path.starts_with(gone));
            }
        }
        self.habits.follow(applied, undo, &just_in::inboxes());
        self.filing_changed(cx);
    }

    /// Leave files where they are and off the list.
    fn keep_here(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let now = std::time::SystemTime::now();
        if let Some(arrivals) = &mut self.arrivals {
            arrivals.retain(|entry| !paths.contains(&entry.path));
        }
        for path in paths {
            self.filed.add(path, now);
        }
        self.filing_changed(cx);
        self.install_arrivals(cx);
    }

    fn filing_changed(&mut self, cx: &mut Context<Self>) {
        // An answer on its way was asked before this; ask again.
        self.arrivals_task = None;
        self.arrivals_epoch = None;
        let (Some(filed_file), Some(habits_file)) =
            (self.filed_file.clone(), self.habits_file.clone())
        else {
            return;
        };
        let (filed, habits) = (self.filed.clone(), self.habits.clone());
        cx.background_executor()
            .spawn(async move {
                let saved = filed
                    .save(&filed_file)
                    .and_then(|()| habits.save(&habits_file));
                if let Err(err) = saved {
                    tracing::error!("failed to save what was filed where: {err:#}");
                }
            })
            .detach();
    }

    /// Where files are likely to go: folders filed to lately, then the
    /// sidebar's own. Never the folder they are all in already.
    fn filing_folders(&self, paths: &[PathBuf], cx: &App) -> Vec<PathBuf> {
        const LATEST: usize = 4;
        let known = |name: &str| self.user_dirs.get(name).map(Path::to_path_buf);
        let mut folders: Vec<PathBuf> = Vec::new();
        for folder in self
            .filed
            .folders()
            .into_iter()
            .take(LATEST)
            .chain(self.settings.read(cx).settings().favorites.iter().cloned())
            .chain(
                ["documents", "pictures", "videos", "music", "desktop"]
                    .into_iter()
                    .filter_map(known),
            )
        {
            if !folders.contains(&folder)
                && !paths
                    .iter()
                    .all(|path| path.parent() == Some(folder.as_path()))
            {
                folders.push(folder);
            }
        }
        folders
    }

    /// The "Move to" choices for `paths`, opened at `position`.
    fn open_filing_menu(
        &mut self,
        paths: Vec<PathBuf>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let folders = self.filing_folders(&paths, cx);
        let labels: Vec<String> = folders
            .iter()
            .map(|folder| {
                let label = filex::listing::location_label(folder);
                let twin = folders
                    .iter()
                    .any(|other| other != folder && filex::listing::location_label(other) == label);
                match folder.parent().and_then(Path::file_name) {
                    Some(parent) if twin => format!("{}/{label}", parent.to_string_lossy()),
                    _ => label,
                }
            })
            .collect();
        let rows = menu_model::filing_menu(paths.len(), labels);
        self.show_menu(
            position,
            MenuTarget::Filing { paths, folders },
            rows,
            window,
            cx,
        );
    }

    /// Enter on the page: put the selection in its suggested folders, or
    /// choose one when any of it has none.
    pub(super) fn file_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = self.selected_paths().into_iter().map(|(p, _)| p).collect();
        if !paths.is_empty() && paths.iter().all(|path| self.suggested.contains_key(path)) {
            self.put_away(paths, cx);
        } else {
            self.choose_folder_for_selected(window, cx);
        }
    }

    /// Move each of `paths` to its suggested folder, as one action.
    pub(super) fn put_away(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let transfers: Vec<(PathBuf, PathBuf)> = paths
            .into_iter()
            .filter_map(|path| {
                let folder = self.suggested.get(&path)?.clone();
                Some((path, folder))
            })
            .collect();
        if let [(path, folder)] = &transfers[..] {
            self.file_into(folder.clone(), vec![path.clone()], cx);
        } else if !transfers.is_empty() {
            self.spawn_transfers(transfers, ClipMode::Cut, ev::OpSource::Drop, cx);
        }
    }

    /// The listed files that have a suggested folder.
    pub(super) fn suggested_arrivals(&self) -> Vec<PathBuf> {
        (self.entries.iter())
            .filter(|entry| self.suggested.contains_key(&entry.path))
            .map(|entry| entry.path.clone())
            .collect()
    }

    /// Open the "Move to" choices for the selection, with the likeliest
    /// folder already highlighted.
    pub(super) fn choose_folder_for_selected(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(lead) = self.selection.lead() else {
            return;
        };
        let paths = self.selected_paths().into_iter().map(|(p, _)| p).collect();
        let position = {
            let list = &self.browse_scroll.0.borrow().base_handle;
            let bounds = list.bounds();
            let row = bounds.top() + list.offset().y + px(ROW_HEIGHT * (lead + 1) as f32);
            gpui::point(
                bounds.right() - px(ui::menu::MENU_WIDTH + 12.),
                row.clamp(bounds.top(), bounds.bottom()),
            )
        };
        self.open_filing_menu(paths, position, window, cx);
        self.menu_key(menus::MenuKey::Next, window, cx);
    }

    /// Run a choice from the "Move to" menu.
    pub(super) fn run_filing(
        &mut self,
        command: menu_model::Command,
        paths: Vec<PathBuf>,
        folders: &[PathBuf],
        cx: &mut Context<Self>,
    ) {
        match command {
            menu_model::Command::MoveTo(ix) => {
                if let Some(folder) = folders.get(ix) {
                    self.file_into(folder.clone(), paths, cx);
                }
            }
            menu_model::Command::KeepHere => self.keep_here(paths, cx),
            menu_model::Command::MoveToOther => self.pick_filing_folder(paths, cx),
            _ => {}
        }
    }

    /// Move files into `folder`. One file asks about a taken name, as a
    /// paste does; several keep both.
    pub(super) fn file_into(
        &mut self,
        folder: PathBuf,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if let [from] = &paths[..]
            && let Some(name) = from.file_name()
        {
            let to = folder.join(name);
            if to == *from {
                self.keep_here(paths, cx);
                return;
            }
            let from = from.clone();
            self.run_op(FileOp::Move { from, to }, cx);
            return;
        }
        self.spawn_transfer_batch(paths, ClipMode::Cut, folder, ev::OpSource::Drop, cx);
    }

    pub(super) fn render_just_in(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *cx.theme();
        self.browse_layout = Layout::LIST;
        let body = if !self.entries.is_empty() {
            self.render_arrivals(cx).into_any_element()
        } else if self.arrivals.is_some() {
            ui::pane::message_state(
                &theme,
                Symbol::Tray.path(),
                "All put away",
                "New files show up here, wherever they land.",
            )
        } else {
            ui::pane::message_state(
                &theme,
                Symbol::Tray.path(),
                "Looking for new files",
                self.index_status_text(),
            )
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .px_3()
                    .child(body)
                    .child(ui::pane::bottom_fade(&theme)),
            )
            .child(self.render_just_in_footer(cx))
            .into_any_element()
    }

    fn render_arrivals(&self, cx: &mut Context<Self>) -> impl IntoElement {
        uniform_list(
            "just-in",
            self.entries.len(),
            cx.processor(|this, range: Range<usize>, window, cx| {
                let now = std::time::SystemTime::now();
                let focused = this.focus_handle.is_focused(window) || this.context_menu.is_some();
                range
                    .filter_map(|ix| this.render_arrival(ix, now, focused, cx))
                    .collect()
            }),
        )
        .track_scroll(&self.browse_scroll)
        .pr(px(ui::scrollbar::GUTTER))
        .pb(px(24.))
        .with_decoration(
            ui::scrollbar::scrollbar(
                self.browse_scroll.clone(),
                self.browse_scrollbar.clone(),
                cx.theme(),
            )
            .outset(ui::scrollbar::GUTTER),
        )
        .flex_1()
    }

    fn render_arrival(
        &mut self,
        ix: usize,
        now: std::time::SystemTime,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let theme = *cx.theme();
        let entry = self.entries.get(ix)?;
        let (name, path) = (entry.name.clone(), entry.path.clone());
        let folder = path.parent().unwrap_or(Path::new(""));
        let facts = format!(
            "{} · {} · {}",
            filex::listing::location_label(folder),
            format_modified(entry.modified, now),
            format_size(entry.size)
        );
        let tip = display_path(&path);
        let selected = self.selection.contains(ix);
        let icon = self.render_icon_cell(&name, &path, false, None, PREVIEW, 1., cx);
        let line = || div().w_full().truncate();
        let suggested = self.suggested.get(&path).cloned();
        let choose = if suggested.is_some() {
            ui::button::icon_button(
                &theme,
                ("move-to", ix),
                "icons/chevron-down.svg",
                theme.text_dim,
                ui::button::IconSize::Medium,
            )
            .tooltip(ui::tooltip::text_tooltip("Another folder", theme))
        } else {
            ui::button::button(
                &theme,
                ("move-to", ix),
                "Move to…",
                ui::button::Variant::Secondary,
                ui::button::Size::Small,
            )
        };
        let row = ui::list_row::list_row(&theme, ix, selected)
            .h(px(ROW_HEIGHT))
            .gap_3()
            .when(selected && !focused, |row| row.bg(theme.control))
            .when(self.context_menu.is_none(), |row| {
                row.tooltip(ui::tooltip::text_tooltip(tip, theme))
            })
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(line().text_sm().child(name))
                    .child(line().text_xs().text_color(theme.text_dim).child(facts)),
            )
            .children(selected.then(|| {
                ui::button::button(
                    &theme,
                    ("keep-here", ix),
                    "Keep Here",
                    ui::button::Variant::Subtle,
                    ui::button::Size::Small,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    this.keep_here(this.drag_source_paths(ix), cx);
                }))
            }))
            .children(suggested.map(|folder| {
                let path = path.clone();
                ui::button::button(
                    &theme,
                    ("put-away", ix),
                    format!("Move to {}", short_label(&folder)),
                    if selected {
                        ui::button::Variant::Primary
                    } else {
                        ui::button::Variant::Secondary
                    },
                    ui::button::Size::Small,
                )
                .tooltip(ui::tooltip::text_tooltip(
                    format!(
                        "{} · Files like this went here before",
                        display_path(&folder)
                    ),
                    theme,
                ))
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    this.put_away(vec![path.clone()], cx);
                }))
            }))
            .child(
                choose.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    if !this.selection.contains(ix) {
                        this.select_click(ix, Default::default(), cx);
                    }
                    let paths = this.drag_source_paths(ix);
                    this.open_filing_menu(paths, event.position(), window, cx);
                })),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _window, cx| {
                if event.click_count() >= 2 {
                    this.activate(ix, cx);
                } else {
                    this.select_click(ix, event.modifiers(), cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.open_entry_menu(ix, false, event.position, window, cx);
                }),
            );
        Some(self.drag_source(row, ix, theme).into_any_element())
    }

    /// The last move with its Undo, or how to file from the keyboard.
    fn render_just_in_footer(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = *cx.theme();
        let moved = self.journal.last().and_then(moved_line);
        let suggested = self.suggested_arrivals();
        let lead = self.selection.lead().and_then(|ix| self.entries.get(ix));
        let hint: SharedString = if self.entries.is_empty() {
            "".into()
        } else if let Some(folder) = lead.and_then(|entry| self.suggested.get(&entry.path)) {
            let enter = shortcuts::label("shift-enter");
            format!(
                "Press Enter to move it to {}, or {enter} for another folder.",
                short_label(folder)
            )
            .into()
        } else {
            "Press Enter to move the selected file, or drag it to a folder in the sidebar.".into()
        };
        let undo = moved.is_some();
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_3()
            .h(px(40.))
            .px_5()
            .text_xs()
            .text_color(theme.text_dim)
            .child(
                div().flex_1().min_w_0().child(
                    div()
                        .w_full()
                        .truncate()
                        .child(moved.map_or(hint, SharedString::from)),
                ),
            )
            .children(undo.then(|| {
                ui::button::button(
                    &theme,
                    "just-in-undo",
                    "Undo",
                    ui::button::Variant::Subtle,
                    ui::button::Size::Small,
                )
                .tooltip(self.action_tip("Undo", "undo", cx))
                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| this.undo_last(cx)))
            }))
            .children((suggested.len() > 1).then(|| {
                ui::button::button(
                    &theme,
                    "put-all-away",
                    format!("Put {} Away", suggested.len()),
                    ui::button::Variant::Primary,
                    ui::button::Size::Small,
                )
                .tooltip(ui::tooltip::text_tooltip(
                    "Move every file that has a suggested folder",
                    theme,
                ))
                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                    this.put_away(this.suggested_arrivals(), cx);
                }))
            }))
    }
}

/// The folder each of `found` most likely goes in: one that still exists and
/// that the file isn't in already. Blocks on the disk.
pub(super) fn suggest_folders(
    habits: &filex::habits::Habits,
    found: &[Entry],
) -> std::collections::HashMap<PathBuf, PathBuf> {
    let mut exists = std::collections::HashMap::new();
    found
        .iter()
        .filter_map(|entry| {
            let folder = habits.suggest(&entry.name)?;
            let there = *exists
                .entry(folder.to_path_buf())
                .or_insert_with(|| folder.is_dir());
            (there && entry.path.parent() != Some(folder))
                .then(|| (entry.path.clone(), folder.to_path_buf()))
        })
        .collect()
}

/// A folder's name, short enough for a button.
fn short_label(folder: &Path) -> String {
    const MOST: usize = 22;
    let label = filex::listing::location_label(folder);
    if label.chars().count() <= MOST {
        return label;
    }
    let start: String = label.chars().take(MOST - 1).collect();
    format!("{}…", start.trim_end())
}

/// "report.pdf moved to Invoices", when that is what the action was.
fn moved_line(batch: &[ops::AppliedOp]) -> Option<String> {
    let [ops::AppliedOp::Moved { to, .. }, rest @ ..] = batch else {
        return None;
    };
    let what = if rest.is_empty() {
        to.file_name()?.to_string_lossy().into_owned()
    } else {
        format!("{} files", batch.len())
    };
    let folder = to.parent()?;
    let elsewhere = |op: &ops::AppliedOp| !matches!(op, ops::AppliedOp::Moved { to, .. } if to.parent() == Some(folder));
    if rest.iter().any(elsewhere) {
        return Some(format!("{what} put away"));
    }
    let folder = filex::listing::location_label(folder);
    Some(format!("{what} moved to {folder}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_footer_names_only_moves() {
        let moved = |name: &str| ops::AppliedOp::Moved {
            from: Path::new("/in").join(name),
            to: Path::new("/docs/Invoices").join(name),
        };
        assert_eq!(
            moved_line(&[moved("a.pdf")]).as_deref(),
            Some("a.pdf moved to Invoices")
        );
        assert_eq!(
            moved_line(&[moved("a.pdf"), moved("b.pdf")]).as_deref(),
            Some("2 files moved to Invoices")
        );
        let elsewhere = ops::AppliedOp::Moved {
            from: "/in/c.jpg".into(),
            to: "/photos/c.jpg".into(),
        };
        assert_eq!(
            moved_line(&[moved("a.pdf"), elsewhere]).as_deref(),
            Some("2 files put away")
        );
        let made = ops::AppliedOp::Created { path: "/x".into() };
        assert_eq!(moved_line(&[made]), None);
    }
}

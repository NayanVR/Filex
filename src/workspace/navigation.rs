//! Moving through the tree: loading a directory, opening/revealing
//! items, history (up/back/forward), and list selection.

use super::*;

/// How long a names-first load waits for its backfill before showing the
/// names alone (FIL-25). Warm local folders of a few thousand entries
/// finish inside it, so they land in one paint with no blank size and
/// date columns flashing.
const BACKFILL_BUDGET: std::time::Duration = std::time::Duration::from_millis(50);

/// A replaced listing at least this long is freed off the UI thread and its
/// pages handed back to the OS.
const LARGE_LISTING: usize = 10_000;

/// Drops a listing no longer shown. A large one is several allocations per
/// entry: freeing it here would stall a frame, and the allocator then keeps
/// the pages, so the footprint never fell after leaving a 100k-item folder
/// (FIL-57).
fn free_listing(entries: Vec<Entry>, cx: &gpui::App) {
    if entries.len() >= LARGE_LISTING {
        cx.background_executor()
            .spawn(async move {
                drop(entries);
                filex::catalog::storage::release_unused_memory();
            })
            .detach();
    }
}

impl Workspace {
    /// Reload or load without a navigation cause (after a file op, a
    /// settings change). Reported as `NavVia::Other` only if it lands on a
    /// different folder.
    pub(super) fn load_dir(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.load_dir_selecting(path, None, None, cx);
    }

    /// Load `path` because of user navigation `via` (reported as
    /// `folder_opened`).
    pub(super) fn load_dir_via(&mut self, path: &Path, via: NavVia, cx: &mut Context<Self>) {
        self.load_dir_selecting(path, None, Some(via), cx);
    }

    /// Read `path` on the background executor, then install it and
    /// select the entry named `select` (if any). `cwd` moves now; the
    /// previous rows stay on screen until the listing lands. A newer
    /// load, tab switch, or typed path bumps `path_request` and the
    /// stale result is dropped.
    ///
    /// Two phases where the platform needs them (FIL-25): names first,
    /// then size, mtime and hidden flags backfilled. A backfill that beats
    /// [`BACKFILL_BUDGET`] lands with the names in one paint; a refresh of
    /// the folder on screen always waits for it rather than blanking
    /// columns it already shows.
    pub(super) fn load_dir_selecting(
        &mut self,
        path: &Path,
        select: Option<String>,
        via: Option<NavVia>,
        cx: &mut Context<Self>,
    ) {
        self.load_listing(path, select, false, via, cx).detach();
    }

    /// [`load_dir_selecting`](Self::load_dir_selecting), returning the
    /// load's task. `keep` is the auto-refresh mode: the selection follows
    /// its paths and Quick Look stays open. `via` is the navigation cause
    /// for analytics; `None` is a reload.
    pub(super) fn load_listing(
        &mut self,
        path: &Path,
        select: Option<String>,
        keep: bool,
        via: Option<NavVia>,
        cx: &mut Context<Self>,
    ) -> gpui::Task<()> {
        if filex::drives::is_this_pc(path) {
            self.show_this_pc(cx);
            return gpui::Task::ready(());
        }
        if filex::just_in::is_just_in(path) {
            self.show_just_in(cx);
            return gpui::Task::ready(());
        }
        self.last_load_start = std::time::Instant::now();
        self.path_request = self.path_request.wrapping_add(1);
        let request = self.path_request;
        self.path_loading = false;
        let refresh = self.listed_dir == path;
        // Report user navigation, not the reloads file ops and the watcher
        // trigger on the folder already shown. A superseded load never
        // reports: `nav_pending` belongs to the latest request.
        self.nav_pending = match via {
            _ if keep => None,
            Some(via) => Some((request, via)),
            None if !refresh => Some((request, NavVia::Other)),
            None => None,
        };
        self.cwd = path.to_path_buf();
        self.sync_path(cx);
        let sort = self.settings.read(cx).settings().sort;
        let cancel = self.restart_backfill();
        let path = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            // Taken by whichever phase first puts this folder's rows up.
            let mut select = select;
            let executor = cx.background_executor().clone();
            let read = executor
                .spawn({
                    let path = path.clone();
                    async move {
                        if sort_needs_metadata(&sort) {
                            read_dir_sorted(&path, &sort).map(|entries| Listing {
                                entries,
                                complete: true,
                            })
                        } else {
                            read_dir_names(&path, &sort)
                        }
                    }
                })
                .await;
            let names = match read {
                Ok(listing) if !listing.complete => listing.entries,
                read => {
                    let read = read.map(|listing| listing.entries);
                    this.update(cx, |this, cx| {
                        this.finish_load(request, &path, read, select, keep, cx)
                    })
                    .ok();
                    return;
                }
            };
            let mut filling = executor.spawn({
                let names = names.clone();
                async move { backfill(names, &cancel) }
            });
            if !refresh {
                let budget = executor.timer(BACKFILL_BUDGET);
                match futures::future::select(filling, budget).await {
                    futures::future::Either::Left((filled, _)) => {
                        if let Some(filled) = filled {
                            this.update(cx, |this, cx| {
                                this.finish_load(request, &path, Ok(filled), select, keep, cx)
                            })
                            .ok();
                        }
                        return;
                    }
                    futures::future::Either::Right((_, rest)) => filling = rest,
                }
                let shown = this.update(cx, |this, cx| {
                    let shown =
                        this.finish_load(request, &path, Ok(names), select.take(), keep, cx);
                    this.meta_pending = shown;
                    shown
                });
                if !shown.unwrap_or(false) {
                    return;
                }
            }
            let Some(filled) = filling.await else {
                return;
            };
            this.update(cx, |this, cx| {
                if refresh {
                    this.finish_load(request, &path, Ok(filled), select, keep, cx);
                } else {
                    this.apply_metadata(request, &path, filled, cx);
                }
            })
            .ok();
        })
    }

    /// Stop any backfill still running for a folder being left, and hand
    /// out the flag for the next one.
    pub(super) fn restart_backfill(&mut self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.backfill_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.backfill_cancel = Default::default();
        self.backfill_cancel.clone()
    }

    /// Install a finished read of `path` (or its error) unless a newer
    /// load superseded it; `false` when it was dropped.
    fn finish_load(
        &mut self,
        request: u64,
        path: &Path,
        read: anyhow::Result<Vec<Entry>>,
        select: Option<String>,
        keep: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.path_request != request {
            return false;
        }
        let report = self.nav_pending.take_if(|(pending, _)| *pending == request);
        if let Some((_, via)) = report {
            self.track_folder_opened(path, via, &read);
        }
        match read {
            Ok(entries) => {
                self.install_listing(path, entries, keep, cx);
                if let Some(name) = select {
                    self.select_named(&name);
                }
                self.refresh_preview(cx);
            }
            Err(err) => self.show_load_error(path, format!("{err:#}"), cx),
        }
        cx.notify();
        true
    }

    /// Phase two of a names-first load (FIL-25): the same rows with size,
    /// mtime and hidden flags filled in. They keep their order, so the
    /// selection, an open rename and the scroll position stay, unless the
    /// platform hidden flag (macOS `UF_HIDDEN`) now hides some rows.
    fn apply_metadata(
        &mut self,
        request: u64,
        path: &Path,
        mut entries: Vec<Entry>,
        cx: &mut Context<Self>,
    ) {
        if self.path_request != request || self.listed_dir != path || !self.meta_pending {
            return;
        }
        if !self.settings.read(cx).settings().show_hidden_files {
            entries.retain(|entry| !entry.is_hidden);
        }
        self.picker_filter_entries(&mut entries);
        let same_rows = entries.len() == self.entries.len()
            && entries
                .iter()
                .zip(&self.entries)
                .all(|(a, b)| a.path == b.path);
        if !same_rows {
            self.selection.clear();
            self.renaming = None;
        }
        self.entries = entries;
        self.regroup(cx);
        self.meta_pending = false;
        self.refresh_preview(cx);
        cx.notify();
    }

    /// A failed load: drop the previous rows so nothing on screen (or in
    /// the selection) points into a folder the user has left.
    fn show_load_error(&mut self, path: &Path, err: String, cx: &mut Context<Self>) {
        self.listed_dir = path.to_path_buf();
        free_listing(std::mem::take(&mut self.entries), cx);
        self.groups = Groups::default();
        self.selection.clear();
        self.load_error = Some(err.into());
        self.sync_folder_watch();
    }

    /// Select and scroll to the browse row named `name`, if present.
    fn select_named(&mut self, name: &str) {
        if let Some(ix) = self.entries.iter().position(|entry| entry.name == name) {
            self.selection.select_one(ix);
            self.scroll_browse_to(ix);
        }
    }

    /// Center browse entry `ix`. Rows can be card strips or section
    /// headings, so an entry index must become its row index first.
    fn scroll_browse_to(&self, ix: usize) {
        self.browse_scroll.scroll_to_item(
            self.groups.row_of(ix, self.browse_layout),
            ScrollStrategy::Center,
        );
    }

    /// Find the sections of the listing just installed. It was sorted with
    /// the current settings: a change to them drops loads in flight.
    fn regroup(&mut self, cx: &gpui::App) {
        let mut sort = self.settings.read(cx).settings().sort;
        if self.at_just_in() {
            // Always newest first, so the user's grouping doesn't fit.
            sort.group = filex::settings::GroupBy::None;
        }
        self.groups = Groups::new(&self.entries, &sort);
    }

    /// After a tab switch: re-issue the load that was in flight when the
    /// tab was left (its result was dropped by the switch), or else quietly
    /// re-read the folder, which wasn't watched while in the background.
    pub(super) fn resume_tab_load(&mut self, cx: &mut Context<Self>) {
        if self.listed_dir != self.cwd || self.meta_pending {
            let cwd = self.cwd.clone();
            self.load_dir(&cwd, cx);
        } else if !filex::drives::is_this_pc(&self.cwd) {
            self.folder_stale = true;
            self.refresh_if_stale(cx);
        }
    }

    /// Install an already-read listing; typed paths do all filesystem work off-thread.
    pub(super) fn apply_directory(
        &mut self,
        path: &Path,
        entries: Vec<Entry>,
        cx: &mut Context<Self>,
    ) {
        self.install_listing(path, entries, false, cx);
    }

    /// [`apply_directory`](Self::apply_directory); `keep` (auto-refresh)
    /// carries the selection over by path and leaves Quick Look open.
    pub(super) fn install_listing(
        &mut self,
        path: &Path,
        mut entries: Vec<Entry>,
        keep: bool,
        cx: &mut Context<Self>,
    ) {
        if !keep {
            self.close_quick_look();
        }
        let show_hidden = self.settings.read(cx).settings().show_hidden_files;
        if !show_hidden {
            entries.retain(|entry| !entry.is_hidden);
        }
        self.picker_filter_entries(&mut entries);
        // Compare against what was on screen, not `cwd`: a load sets
        // `cwd` up front, so it already equals `path` here.
        let changed = self.listed_dir != path;
        self.cwd = path.to_path_buf();
        self.listed_dir = path.to_path_buf();
        let old = std::mem::replace(&mut self.entries, entries);
        self.regroup(cx);
        self.meta_pending = false;
        self.load_error = None;
        if keep && !changed {
            self.selection.remap(
                |ix| old.get(ix).map(|e| e.path.as_path()),
                self.entries.iter().map(|e| e.path.as_path()),
            );
        } else {
            self.selection.clear();
        }
        free_listing(old, cx);
        // Any in-flight rename points at rows that no longer exist, and
        // an open delete prompt belongs to the folder being left.
        self.renaming = None;
        self.delete_prompt = None;
        // Only jump to the top when this is a real navigation. A
        // same-directory refresh (after a delete, paste, or rename)
        // must keep the user's scroll position — yanking back to
        // row 0 after every file op was jarring.
        if changed {
            self.browse_scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        // A "Current Dir" search follows the folder you're in, so
        // navigating with a scoped query live must re-scope it to
        // the new directory. "Anywhere" is cwd-independent, so it
        // is left untouched.
        if changed && self.search_scope == SearchScope::CurrentDir && !self.query.is_empty() {
            self.update_search(cx);
        }
        self.sync_path(cx);
        self.sync_folder_watch();
    }

    /// Save the details panel's width once its divider is let go, wherever
    /// that was (gpui only reports drops that land on a drop target).
    pub(super) fn finish_preview_drag(&mut self, cx: &mut Context<Self>) {
        if cx.has_active_drag() {
            return;
        }
        if let Some(width) = self.preview_drag.take() {
            self.settings.update(cx, |store, cx| {
                store.update(cx, |settings| settings.preview_width = width);
            });
        }
    }

    /// Schedule a thumbnail decode for a visible image row (no-op if
    /// cached or in flight). Called from the list processor, so only
    /// rows that actually render ever spawn work.
    pub(super) fn request_thumbnail(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        // One download at a time, and only for rows on screen now: finishing
        // one repaints, and the repaint asks for the next.
        let from_server = is_remote(&path);
        if from_server && self.remote_thumbnail || !self.thumbnails.start(&path) {
            return;
        }
        self.remote_thumbnail |= from_server;
        cx.spawn(async move |this, cx| {
            let decoded = cx
                .background_executor()
                .spawn({
                    let path = path.clone();
                    async move { thumbnails::load(&servers::readable(&path)?) }
                })
                .await;
            this.update(cx, |this, cx| {
                if from_server {
                    this.remote_thumbnail = false;
                }
                this.thumbnails.finish(&path, decoded);
                if this.thumbnails.is_idle() {
                    this.purge_after_thumbnails(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Return freed decode buffers to the OS once no decode has run for a
    /// moment. A photo's full-size pixels are 10–100 MB, and the allocator
    /// keeps such blocks: a photo folder left the app at 367 MB, 30 of it live.
    fn purge_after_thumbnails(&mut self, cx: &mut Context<Self>) {
        self.thumbnail_purge = cx.background_spawn({
            let timer = cx
                .background_executor()
                .timer(std::time::Duration::from_millis(500));
            async move {
                timer.await;
                filex::catalog::storage::release_unused_memory();
            }
        });
    }

    /// Length of whichever list selection currently applies to.
    pub(super) fn active_list_len(&self) -> usize {
        if self.query.is_empty() {
            self.entries.len()
        } else {
            self.results.len()
        }
    }

    /// The selection for the active list: the global search selection
    /// while a query is live, otherwise the (per-tab) browse selection.
    pub(super) fn active_selection(&self) -> &Selection {
        if self.query.is_empty() {
            &self.selection
        } else {
            &self.search_selection
        }
    }

    pub(super) fn active_selection_mut(&mut self) -> &mut Selection {
        if self.query.is_empty() {
            &mut self.selection
        } else {
            &mut self.search_selection
        }
    }

    /// Arrow-key navigation. `extend` (shift held) grows the range from
    /// the anchor instead of moving a single selection.
    pub(super) fn move_selection(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        if self.in_magic_view() {
            self.move_magic_cursor(delta, cx);
            return;
        }
        if self.renaming.is_some()
            || self.tag_editor.is_some()
            || self.feedback.is_some()
            || self.conflict.is_some()
            || self.settings_open
        {
            return;
        }
        let len = self.active_list_len();
        let next = if extend {
            self.active_selection_mut().extend_lead(delta, len)
        } else {
            self.active_selection_mut().move_lead(delta, len)
        };
        if let Some(next) = next {
            if self.query.is_empty() {
                self.scroll_browse_to(next);
            } else {
                self.results_scroll
                    .scroll_to_item(next, ScrollStrategy::Center);
            }
        }
        self.refresh_preview(cx);
        cx.notify();
    }

    /// PageUp / PageDown (`direction` ±1): move by one screen of rows, in
    /// both the list and the grid.
    pub(super) fn page_selection(&mut self, direction: isize, cx: &mut Context<Self>) {
        let (handle, rows, cols) = if self.query.is_empty() {
            let layout = self.browse_layout;
            (&self.browse_scroll, self.groups.rows(layout), layout.cols)
        } else {
            (&self.results_scroll, self.results.len(), 1)
        };
        let step = match handle.0.borrow().last_item_size {
            Some(size) => page_items(
                f32::from(size.item.height),
                f32::from(size.contents.height),
                rows,
                cols,
            ),
            None => 1,
        };
        self.move_selection(direction * step as isize, false, cx);
    }

    /// Enter / double-click: directories navigate, files open with the
    /// platform's default application.
    pub(super) fn activate(&mut self, ix: usize, cx: &mut Context<Self>) {
        let (path, is_dir, from_search) = if self.query.is_empty() {
            let Some(entry) = self.entries.get(ix) else {
                return;
            };
            (entry.path.clone(), entry.is_dir, false)
        } else {
            let Some(row) = self.results.get(ix) else {
                return;
            };
            (row.target.clone(), row.is_dir, true)
        };
        if from_search {
            self.end_search_session(ev::SearchOutcome::Opened, Some(ix));
        }
        self.open_target(path, is_dir, from_search, cx);
    }

    pub(super) fn open_target(
        &mut self,
        path: PathBuf,
        is_dir: bool,
        from_search: bool,
        cx: &mut Context<Self>,
    ) {
        if from_search && !self.validate_search_paths(std::slice::from_ref(&path), cx) {
            return;
        }
        if is_dir {
            let via = if from_search {
                NavVia::SearchResult
            } else {
                NavVia::Open
            };
            self.navigate(path, via, cx);
            if from_search {
                self.clear_search(cx);
            }
        } else {
            if self.picker_activate_file(&path, None, cx) {
                return;
            }
            if is_remote(&path) {
                self.open_from_server(path, cx);
                return;
            }
            let opened = open_with_default_app(&path);
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default();
            fa::track(ev::FileOpened {
                kind: ev::FileKind::of(&name, false),
                source: if from_search {
                    ev::OpenSource::Search
                } else {
                    ev::OpenSource::Browse
                },
                app: ev::OpenApp::Default,
                ok: Some(opened.is_ok()),
            });
            if let Err(err) = opened {
                self.notice = Some(format!("couldn't open {}: {err}", path.display()).into());
            }
            self.record_recent(path, cx);
            if from_search {
                self.clear_search(cx);
            }
            cx.notify();
        }
    }

    /// Launch `path` in a chosen app from the "Open With…" list. Off the
    /// UI thread: on Windows the Shell's hand-off can take a moment.
    pub(super) fn open_in_app(&mut self, path: PathBuf, app: PathBuf, cx: &mut Context<Self>) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        fa::track(ev::FileOpened {
            kind: ev::FileKind::of(&name, false),
            source: ev::OpenSource::OpenWith,
            app: ev::OpenApp::Chosen,
            ok: None,
        });
        cx.spawn(async move |this, cx| {
            let launched = cx
                .background_executor()
                .spawn({
                    let path = path.clone();
                    async move { open_with_app(&path, &app) }
                })
                .await;
            this.update(cx, |this, cx| match launched {
                Ok(()) => this.record_recent(path, cx),
                Err(err) => {
                    this.notice = Some(format!("couldn't open {}: {err}", path.display()).into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Close the menu and show the OS "Open with" chooser for `path`
    /// (Windows' "Choose another app…", and the fallback when no list can
    /// be built).
    pub(super) fn choose_other_app(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.close_menu(cx);
        if let Err(err) = open_with_dialog(&path) {
            self.notice =
                Some(format!("couldn't open {} with another app: {err}", path.display()).into());
            cx.notify();
        }
    }

    /// Jump to a file's parent directory and select it there (context
    /// menu "Reveal in Folder" on search results).
    pub(super) fn reveal(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(parent) = path.parent().map(Path::to_path_buf) else {
            return;
        };
        let rank = self.results.iter().position(|row| row.target == path);
        self.end_search_session(ev::SearchOutcome::Revealed, rank);
        self.clear_search(cx);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        self.navigate_selecting(parent, name, NavVia::Reveal, cx);
    }

    pub(super) fn activate_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.in_magic_view() {
            self.magic_enter(window, cx);
            return;
        }
        if self.query.is_empty() && self.at_just_in() {
            self.file_selected(window, cx);
        } else if let Some(ix) = self.active_selection().lead() {
            self.activate(ix, cx);
        } else if self.picker.is_some() {
            // Picking with nothing selected: Enter accepts the current
            // folder (Select Folder), as the confirm button does.
            self.picker_confirm(None, cx);
        }
    }

    /// A left click on row `ix`, dispatched by its keyboard modifiers:
    /// cmd/ctrl toggles, shift ranges from the anchor, plain click
    /// selects only it.
    pub(super) fn select_click(
        &mut self,
        ix: usize,
        modifiers: gpui::Modifiers,
        cx: &mut Context<Self>,
    ) {
        if modifiers.secondary(cx) {
            self.active_selection_mut().toggle(ix);
        } else if modifiers.shift {
            self.active_selection_mut().range_to(ix);
        } else {
            self.active_selection_mut().select_one(ix);
            if let Some(path) = self.picker_clicked_file(ix) {
                self.picker_set_name(&path, cx);
            }
        }
        self.refresh_preview(cx);
        cx.notify();
    }

    pub(super) fn select_all(&mut self, cx: &mut Context<Self>) {
        if self.in_magic_view() {
            self.set_all_magic_ops(true, cx);
            return;
        }
        if self.renaming.is_some() || self.settings_open {
            return;
        }
        let len = self.active_list_len();
        self.active_selection_mut().select_all(len);
        self.refresh_preview(cx);
        cx.notify();
    }

    /// Go to `path` as user navigation `via` (pushes history).
    pub(super) fn navigate(&mut self, path: PathBuf, via: NavVia, cx: &mut Context<Self>) {
        self.navigate_selecting(path, None, via, cx);
    }

    /// Navigate to `path`, selecting the entry named `select` once the
    /// listing lands.
    fn navigate_selecting(
        &mut self,
        path: PathBuf,
        select: Option<String>,
        via: NavVia,
        cx: &mut Context<Self>,
    ) {
        if path == self.cwd {
            // Already here (or loading here): re-list so the selection
            // lands on fresh rows rather than racing the load.
            if select.is_some() {
                self.load_dir_selecting(&path, select, Some(via), cx);
            }
            self.sync_path(cx);
            cx.notify();
            return;
        }
        // A new destination severs the forward history (the tab owns
        // both stacks).
        self.history_back.push(self.cwd.clone());
        self.history_forward.clear();
        self.load_dir_selecting(&path, select, Some(via), cx);
        self.record_recent(path, cx);
        cx.notify();
    }

    pub(super) fn go_up(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = filex::drives::parent_location(&self.cwd) {
            self.navigate(parent, NavVia::Up, cx);
        }
    }

    /// Back/forward through the active tab's history.
    pub(super) fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.history_back.pop() {
            self.history_forward.push(self.cwd.clone());
            self.load_dir_via(&prev, NavVia::Back, cx);
            cx.notify();
        }
    }

    pub(super) fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.history_forward.pop() {
            self.history_back.push(self.cwd.clone());
            self.load_dir_via(&next, NavVia::Forward, cx);
            cx.notify();
        }
    }

    /// The (path, name) at a list index in whichever list is active
    /// (browse entries, or search results while a query is live).
    pub(super) fn path_at(&self, ix: usize) -> Option<(PathBuf, String)> {
        if self.query.is_empty() {
            let entry = self.entries.get(ix)?;
            Some((entry.path.clone(), entry.name.clone()))
        } else {
            let row = self.results.get(ix)?;
            Some((row.target.clone(), row.name.to_string()))
        }
    }

    /// Whether row `ix` of the active list is a directory (from the
    /// listing — never a disk stat).
    pub(super) fn is_dir_at(&self, ix: usize) -> bool {
        if self.query.is_empty() {
            self.entries.get(ix).is_some_and(|entry| entry.is_dir)
        } else {
            self.results.get(ix).is_some_and(|row| row.is_dir)
        }
    }

    /// Every selected item's (path, name), in list order.
    pub(super) fn selected_paths(&self) -> Vec<(PathBuf, String)> {
        self.active_selection()
            .iter()
            .filter_map(|ix| self.path_at(ix))
            .collect()
    }

    /// The lead item (path, name, is_dir) — the details panel's subject
    /// and the natural single target.
    pub(super) fn lead_item(&self) -> Option<(PathBuf, String, bool)> {
        let ix = self.active_selection().lead()?;
        if self.query.is_empty() {
            let entry = self.entries.get(ix)?;
            Some((entry.path.clone(), entry.name.clone(), entry.is_dir))
        } else {
            let row = self.results.get(ix)?;
            Some((row.target.clone(), row.name.to_string(), row.is_dir))
        }
    }

    /// Toggle the details panel (top-bar button / cmd-i). Opening it
    /// kicks off the metadata fetch for the current item.
    pub(super) fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        let open = !self.settings.read(cx).settings().preview_open;
        self.settings.update(cx, |store, cx| {
            store.update(cx, |settings| settings.preview_open = open);
        });
        self.preview_motion.start(open);
        // Closing keeps the current details so the panel slides out with
        // its content intact; they're dropped on the next selection change.
        if open {
            self.refresh_preview(cx);
        }
        cx.notify();
    }

    /// Ensure `preview_meta` describes the current lead item, fetching it
    /// off-thread when the selection moved (or clearing it when the panel
    /// is closed / nothing is selected). Called after selection changes.
    pub(super) fn refresh_preview(&mut self, cx: &mut Context<Self>) {
        self.sync_quick_look(cx);
        if !self.settings.read(cx).settings().preview_open {
            self.preview_meta = None;
            self.clear_tag_state();
            return;
        }
        let Some((path, _, _)) = self.lead_item() else {
            self.preview_meta = None;
            self.clear_tag_state();
            return;
        };
        if self.preview_meta.as_ref().map(|m| m.path.as_path()) == Some(path.as_path()) {
            return; // already have this item's metadata (and tags)
        }
        // A new item is selected: drop stale tag state and reload its tags.
        self.clear_tag_state();
        self.spawn_refresh_tags(path.clone(), cx);
        self.preview_meta = None; // drop stale while the fetch is in flight
        cx.spawn(async move |this, cx| {
            let meta = cx
                .background_executor()
                .spawn({
                    let path = path.clone();
                    async move { fetch_preview_meta(&path) }
                })
                .await;
            this.update(cx, |this, cx| {
                // Apply only if the lead still points at the same item.
                if this.lead_item().map(|(p, _, _)| p).as_deref() == Some(path.as_path()) {
                    this.preview_meta = Some(meta);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

/// Entries in one screen: whole rows visible in `viewport_h`, given the
/// list's `content_h` spread over `rows` uniform rows of `cols` entries.
fn page_items(viewport_h: f32, content_h: f32, rows: usize, cols: usize) -> usize {
    if rows == 0 || content_h <= 0. {
        return 1;
    }
    let row_h = content_h / rows as f32;
    ((viewport_h / row_h).floor() as usize).max(1) * cols.max(1)
}

#[cfg(test)]
mod tests {
    use super::page_items;

    /// Regression (FIL-27 §3): PageDown did nothing; a page is the rows that
    /// fit on screen, times the grid's columns.
    #[test]
    fn page_is_visible_rows_times_columns() {
        assert_eq!(page_items(500., 2800., 100, 1), 17); // 28 px rows
        assert_eq!(page_items(500., 2000., 10, 6), 12); // 200 px cards, 2.5 rows
        assert_eq!(page_items(100., 2000., 10, 6), 6); // card taller than view
        assert_eq!(page_items(500., 0., 0, 1), 1);
    }
}

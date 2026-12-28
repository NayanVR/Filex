//! File operations: copy/paste/trash/delete/rename, drag-and-drop, the
//! job queue, conflict resolution, and undo.

use super::*;

fn apply_folder_icon_op(settings: &mut filex::settings::Settings, op: &ops::AppliedOp, undo: bool) {
    match op {
        ops::AppliedOp::Moved { from, to } | ops::AppliedOp::Renamed { from, to } => {
            if undo {
                settings.remap_folder_icons(to, from, false);
            } else {
                settings.remap_folder_icons(from, to, false);
            }
        }
        ops::AppliedOp::Copied { from, to } => {
            if undo {
                settings.clear_folder_icons_under(to);
            } else {
                settings.remap_folder_icons(from, to, true);
            }
        }
        ops::AppliedOp::Deleted { .. } | ops::AppliedOp::Created { .. } => {}
    }
}

/// Re-check the filesystem identity of every search hit among `paths`.
/// lstats each one, which can block on a network path, so call it off the
/// UI thread where the flow allows.
pub(super) fn verify_search_hits(
    hits: &std::collections::HashMap<PathBuf, filex::daemon::ipc::Hit>,
    paths: &[PathBuf],
) -> Result<(), String> {
    for hit in paths.iter().filter_map(|path| hits.get(path)) {
        filex::daemon::query::verify(hit)
            .map_err(|e| format!("Search target changed: {e}. Search again."))?;
    }
    Ok(())
}

impl Workspace {
    /// Carry folder icons and the Just in page along with successful Filex
    /// operations, including undo. An icon choice remains path-based when changes come from outside Filex.
    pub(super) fn follow_applied(
        &mut self,
        applied: &[ops::AppliedOp],
        undo: bool,
        cx: &mut Context<Self>,
    ) {
        self.follow_filing(applied, undo, cx);
        if self.settings.read(cx).settings().folder_icons.is_empty() {
            return;
        }
        self.settings.update(cx, |store, cx| {
            store.update(cx, |settings| {
                if undo {
                    for op in applied.iter().rev() {
                        apply_folder_icon_op(settings, op, true);
                    }
                } else {
                    for op in applied {
                        apply_folder_icon_op(settings, op, false);
                    }
                }
            });
        });
    }

    /// Validate search row identities at the action boundary. Browse rows use
    /// the normal operation checks; a stale search selection is never retargeted.
    pub(super) fn validate_search_paths(
        &mut self,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) -> bool {
        let checked = self
            .check_search_expiry(paths)
            .and_then(|()| verify_search_hits(&self.search_hits, paths));
        self.report_search_check(checked, cx)
    }

    /// The I/O-free half of [`validate_search_paths`](Self::validate_search_paths):
    /// fails when a path is a search row whose identity has expired. Pair
    /// it with [`verify_search_hits`] on the background executor.
    pub(super) fn check_search_expiry(&self, paths: &[PathBuf]) -> Result<(), String> {
        let expired = paths.iter().any(|path| {
            !self.search_hits.contains_key(path)
                // Found in the listing itself, not in the index.
                && !is_remote(path)
                && !self.query.is_empty()
                && self.results.iter().any(|r| &r.target == path)
        });
        if expired {
            Err("Search target expired; search again".into())
        } else {
            Ok(())
        }
    }

    /// Show a failed search check as the notice; true when it passed.
    pub(super) fn report_search_check(
        &mut self,
        checked: Result<(), String>,
        cx: &mut Context<Self>,
    ) -> bool {
        match checked {
            Ok(()) => true,
            Err(notice) => {
                self.notice = Some(notice.into());
                cx.notify();
                false
            }
        }
    }

    /// Bring the browse view back in sync after a file op has landed:
    /// re-read the current directory and refresh the sidebar's distinct-tag
    /// list, since an op may have migrated tag keys (moved/copied/dropped).
    /// Every apply/undo path ends here, so they can't drift apart.
    pub(super) fn refresh_after_op(&mut self, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        self.load_dir(&cwd, cx);
        self.refresh_sidebar_tags(cx);
        cx.notify();
    }

    /// Write every selected item's path to the OS clipboard (one per
    /// line), for pasting into a terminal or another app.
    pub(super) fn copy_selected_paths(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<String> = self
            .selected_paths()
            .iter()
            .map(|(path, _)| display_path(path))
            .collect();
        if paths.is_empty() {
            return;
        }
        let notice = if paths.len() == 1 {
            "path copied".to_string()
        } else {
            format!("{} paths copied", paths.len())
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(paths.join("\n")));
        self.notice = Some(notice.into());
        cx.notify();
    }

    /// Trash every selected item (the context menu's Delete / Move to
    /// Trash), asking first as the keyboard does.
    pub(super) fn trash_selected(&mut self, cx: &mut Context<Self>) {
        let items = self.selected_paths();
        let Some(label) = describe_items(&items) else {
            return;
        };
        let paths = items.into_iter().map(|(path, _)| path).collect();
        self.request_delete(paths, label, false, cx);
    }

    /// Begin renaming the selected browse entry (F2): the row's name
    /// cell becomes an input prefilled with the current name, content
    /// preselected so typing replaces it.
    pub(super) fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.query.is_empty() || self.settings_open || self.at_just_in() {
            return;
        }
        let Some(ix) = self.active_selection().lead() else {
            return;
        };
        let Some(entry) = self.entries.get(ix) else {
            return;
        };
        let name = entry.name.clone();
        let input = cx.new(SearchInput::new);
        input.update(cx, |input, cx| {
            input.set_placeholder("new name", cx);
            input.set_text(name, cx);
            input.select_all_text(cx);
        });
        let subscription = cx.subscribe_in(&input, window, |this, _input, event, window, cx| {
            if matches!(event, SearchInputEvent::Dismissed) {
                this.cancel_rename(window, cx);
            }
        });
        window.focus(&input.focus_handle(cx), cx);
        self.renaming = Some(RenameState {
            ix,
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(super) fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() {
            window.focus(&self.search_input.focus_handle(cx), cx);
            cx.notify();
        }
    }

    pub(super) fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(RenameState { ix, input, .. }) = self.renaming.take() else {
            return;
        };
        window.focus(&self.search_input.focus_handle(cx), cx);
        cx.notify();
        let Some(entry) = self.entries.get(ix) else {
            return;
        };
        let new_name = input.read(cx).text().trim().to_string();
        if new_name.is_empty() || new_name == entry.name {
            return; // nothing to do — treated as cancel
        }
        self.run_op(
            FileOp::Rename {
                path: entry.path.clone(),
                new_name,
            },
            cx,
        );
    }

    /// cmd-c / cmd-x (reaches us only while the search input is empty —
    /// otherwise the keys edit query text). Captures every selected item.
    pub(super) fn clip_selected(&mut self, mode: ClipMode, cx: &mut Context<Self>) {
        if self.renaming.is_some() || self.settings_open {
            return;
        }
        let items = self.selected_paths();
        let Some(label) = describe_items(&items) else {
            return;
        };
        self.notice = Some(
            match mode {
                ClipMode::Copy => format!("copied {label} — paste into a folder"),
                ClipMode::Cut => format!("cut {label} — paste to move"),
            }
            .into(),
        );
        self.clipboard = Some((items.into_iter().map(|(path, _)| path).collect(), mode));
        cx.notify();
    }

    /// cmd-v: paste the file clipboard into the current directory; with
    /// no file on it, fall back to pasting clipboard text into the
    /// search box (the input bubbled the action because it was empty).
    pub(super) fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if self.renaming.is_some() || self.settings_open {
            return;
        }
        let Some((sources, mode)) = self.clipboard.clone() else {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.search_input.update(cx, |input, cx| {
                    input.set_text(text.replace('\n', " "), cx);
                });
            }
            return;
        };
        if self.at_page() {
            self.notice = Some("open a folder to paste into it".into());
            cx.notify();
            return;
        }
        // One item keeps the interactive conflict dialog; a multi-paste
        // auto-resolves conflicts (keep-both) and lands as one undo.
        if let [source] = &sources[..] {
            let source = source.clone();
            let Some(file_name) = source.file_name() else {
                return;
            };
            let dest = self.cwd.join(file_name);
            if dest == source {
                self.notice = Some(match mode {
                    ClipMode::Copy => "already here — copy conflicts get options soon".into(),
                    ClipMode::Cut => "already here".into(),
                });
                if mode == ClipMode::Cut {
                    self.clipboard = None;
                }
                cx.notify();
                return;
            }
            let op = match mode {
                ClipMode::Copy => FileOp::Copy {
                    from: source,
                    to: dest,
                },
                ClipMode::Cut => FileOp::Move {
                    from: source,
                    to: dest,
                },
            };
            if mode == ClipMode::Cut {
                self.clipboard = None; // a move can only happen once
            }
            self.run_op(op, cx);
            return;
        }
        if mode == ClipMode::Cut {
            self.clipboard = None;
        }
        let dest = self.cwd.clone();
        self.spawn_transfer_batch(sources, mode, dest, ev::OpSource::Paste, cx);
    }

    /// Paths carried by a drag that starts on row/card `ix`: the whole
    /// current selection when the dragged item is part of it (so a
    /// multi-select drags as a group), otherwise just that one item.
    pub(super) fn drag_source_paths(&self, ix: usize) -> Vec<PathBuf> {
        self.drag_source_indices(ix)
            .into_iter()
            .filter_map(|i| self.path_at(i).map(|(p, _)| p))
            .collect()
    }

    /// The rows a drag starting on `ix` carries: the whole selection when
    /// `ix` is part of a multi-selection, else just `ix`.
    fn drag_source_indices(&self, ix: usize) -> Vec<usize> {
        if self.active_selection().contains(ix) && self.active_selection().iter().count() > 1 {
            self.active_selection().iter().collect()
        } else {
            vec![ix]
        }
    }

    /// Make `el` (a list row, grid card or search result) a drag source for
    /// row `ix` of the active list — the whole selection when `ix` is part
    /// of it. In-app it's a gpui drag; leaving filex it becomes an OS file
    /// drag. Rows with no path are returned untouched.
    pub(super) fn drag_source(
        &self,
        el: gpui::Stateful<gpui::Div>,
        ix: usize,
        theme: Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let Some(items) = self.drag_items(ix, theme) else {
            return el;
        };
        el.on_drag(items, |items, position, _window, cx| {
            cx.new(|_| items.clone().at(position))
        })
        .external_drag_payload(|items: &DragItems, _, _| items.external_payload())
    }

    /// Build the drag payload for row `ix` of the active list (browse or
    /// search), or `None` when the index has no path. `theme` rides along
    /// so the drag preview can paint itself without a context.
    fn drag_items(&self, ix: usize, theme: Theme) -> Option<DragItems> {
        let paths = self.drag_source_paths(ix);
        if paths.is_empty() {
            return None;
        }
        let dirs: Vec<bool> = self
            .drag_source_indices(ix)
            .into_iter()
            .map(|i| self.is_dir_at(i))
            .collect();
        let (name, lead_dir) = self
            .path_at(ix)
            .map(|(_, name)| (name, self.is_dir_at(ix)))
            .unwrap_or_default();
        let label: SharedString = match paths.as_slice() {
            [one] => one
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
                .into(),
            many => format!("{} items", many.len()).into(),
        };
        Some(DragItems {
            paths,
            dirs,
            label,
            is_dir: lead_dir,
            name,
            theme,
            position: Point::default(),
        })
    }

    /// A filex drag left for another app: end the in-app drag and hand
    /// its files to the OS so they can be dropped there (Windows — see
    /// `platform::hands_off_drags`). The OS drag starts once this handler
    /// has returned (`platform::start_os_drag`).
    ///
    /// The target may have *moved* the files, and the browse listing has
    /// no live watcher, so the folder is reloaded once the drag is over —
    /// whatever the reported effect, since Explorer reports an optimized
    /// same-volume move as "none".
    pub(super) fn hand_off_drag(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Other apps can't read a server's paths; the drag stays in Filex.
        if paths.is_empty() || paths.iter().any(|path| is_remote(path)) {
            return;
        }
        tracing::info!(items = paths.len(), "drag left filex; handing it to the OS");
        fa::track(ev::FeatureUsed {
            feature: ev::Feature::DragOut,
            items: Some(paths.len()),
        });
        self.drag_in_flight = None;
        cx.stop_active_drag(window);
        let finished = platform::start_os_drag(paths);
        cx.spawn(async move |this, cx| {
            if finished.await.is_ok() {
                this.update(cx, |this, cx| this.reload_dir(cx)).ok();
            }
        })
        .detach();
    }

    /// The window lost focus. Mid-drag (Alt+Tab with the button held),
    /// filex stops receiving mouse moves — Windows takes capture away — so
    /// the move-driven hand-off never fires and the drag would be stranded
    /// in a background window. Hand it to the OS now instead: its drag loop
    /// tracks the mouse itself, so the user can drop into the app they
    /// switched to, as with Explorer.
    pub(super) fn deactivated_mid_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !platform::hands_off_drags() || !cx.has_active_drag() {
            return;
        }
        if !platform::primary_button_down() {
            return;
        }
        if let Some(paths) = self.drag_in_flight.take() {
            tracing::info!("filex lost focus mid-drag");
            self.hand_off_drag(paths, window, cx);
        }
    }

    /// Handle a drop of in-app items or OS files onto `dest_dir`. Internal
    /// drags move; OS-file drops (`ExternalPaths`) copy. Sources whose
    /// parent is already `dest_dir`, and any attempt to drop a directory
    /// into itself or a descendant, are filtered out first.
    pub(super) fn drop_onto(
        &mut self,
        dest_dir: PathBuf,
        sources: Vec<PathBuf>,
        mode: ClipMode,
        cx: &mut Context<Self>,
    ) {
        if filex::drives::is_page(&dest_dir) || !(is_remote(&dest_dir) || dest_dir.is_dir()) {
            return;
        }
        // As between disks in Finder and Explorer: a drop on another
        // machine copies.
        let mode = match sources.first() {
            Some(source) if !remote::same_machine(source, &dest_dir) => ClipMode::Copy,
            _ => mode,
        };
        let sources: Vec<PathBuf> = sources
            .into_iter()
            .filter(|src| is_valid_drop(&dest_dir, src))
            .collect();
        if sources.is_empty() {
            return;
        }
        self.spawn_transfer_batch(sources, mode, dest_dir, ev::OpSource::Drop, cx);
    }

    /// Decorate a folder row/card so it accepts drops: an in-app drag of
    /// items ([`DragItems`], moved) or OS files ([`ExternalPaths`],
    /// copied). Highlights while a compatible drag hovers, and refuses a
    /// drag made entirely of items already living in `dest`.
    pub(super) fn folder_drop_target(
        &self,
        row: gpui::Stateful<gpui::Div>,
        dest: PathBuf,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let highlight = theme.accent_selection;
        let can_dest = dest.clone();
        row.drag_over::<DragItems>(move |s, _dragged, _window, _cx| s.bg(highlight))
            .drag_over::<ExternalPaths>(move |s, _dragged, _window, _cx| s.bg(highlight))
            .can_drop(move |dragged, _window, _cx| {
                // OS-file drops are always welcome; an in-app drag is
                // rejected only when every item is already in `dest` or is
                // `dest` (or an ancestor of it).
                match dragged.downcast_ref::<DragItems>() {
                    Some(items) => items.paths.iter().any(|src| is_valid_drop(&can_dest, src)),
                    None => true,
                }
            })
            .on_drop(cx.listener({
                let dest = dest.clone();
                move |this, items: &DragItems, _window, cx| {
                    this.drop_onto(dest.clone(), items.paths.clone(), ClipMode::Cut, cx);
                }
            }))
            .on_drop(cx.listener(move |this, ext: &ExternalPaths, _window, cx| {
                this.drop_onto(dest.clone(), ext.paths().to_vec(), ClipMode::Copy, cx);
            }))
    }

    /// Reload the active directory (refresh button / cmd-r / F5). A no-op
    /// while a search is active — the results are recomputed live.
    pub(super) fn reload_dir(&mut self, cx: &mut Context<Self>) {
        if self.in_magic_view() && !self.query.is_empty() {
            self.update_search(cx);
            return;
        }
        if !self.query.is_empty() || self.settings_open {
            return;
        }
        let cwd = self.cwd.clone();
        self.load_dir_via(&cwd, NavVia::Refresh, cx);
        self.notice = Some("refreshed".into());
        cx.notify();
    }

    /// Move or copy many items into `dest_dir` as one undo batch. Runs
    /// sequentially off-thread; an occupied destination auto-resolves to
    /// the next free "name 2" variant (no per-item prompt), and items
    /// already in `dest_dir` are skipped. One job tracks the run; byte
    /// progress reflects the item currently copying. Shared by clipboard
    /// paste (dest = cwd) and drag-and-drop (dest = the dropped-on folder).
    pub(super) fn spawn_transfer_batch(
        &mut self,
        sources: Vec<PathBuf>,
        mode: ClipMode,
        dest_dir: PathBuf,
        source: ev::OpSource,
        cx: &mut Context<Self>,
    ) {
        let transfers = (sources.into_iter())
            .map(|path| (path, dest_dir.clone()))
            .collect();
        self.spawn_transfers(transfers, mode, source, cx);
    }

    /// [`Self::spawn_transfer_batch`] with a folder for each item: still one
    /// job and one undo.
    pub(super) fn spawn_transfers(
        &mut self,
        transfers: Vec<(PathBuf, PathBuf)>,
        mode: ClipMode,
        source: ev::OpSource,
        cx: &mut Context<Self>,
    ) {
        let (sources, folders): (Vec<PathBuf>, Vec<PathBuf>) = transfers.iter().cloned().unzip();
        if !self.validate_search_paths(&sources, cx) {
            return;
        }
        let requested = sources.len();
        let started = std::time::Instant::now();
        let progress = std::sync::Arc::new(ops::OpProgress::default());
        let job_id = self.next_job_id;
        self.next_job_id += 1;
        let verb = if mode == ClipMode::Copy {
            "copying"
        } else {
            "moving"
        };
        self.jobs.push(Job {
            id: job_id,
            label: format!("{verb} {requested} {}", plural_items(requested)).into(),
            progress: progress.clone(),
            paths: sources.into_iter().chain(folders).collect(),
        });
        self.spawn_job_ticker(job_id, cx);
        cx.notify();
        let identities = self.search_hits.clone();
        let tags = self.tags.clone();
        cx.spawn(async move |this, cx| {
            let (applied, failure) = cx
                .background_executor()
                .spawn({
                    let progress = progress.clone();
                    async move {
                        let mut applied = Vec::new();
                        let mut failure = None;
                        for (source, dest_dir) in transfers {
                            if let Some(hit) = identities.get(&source)
                                && let Err(e) = filex::daemon::query::verify(hit)
                            {
                                failure = Some(format!("Stopped: search target changed: {e}"));
                                break;
                            }
                            let Some(name) = source.file_name() else {
                                continue;
                            };
                            let mut dest = dest_dir.join(name);
                            if dest == source {
                                continue; // pasting into the same folder
                            }
                            if ops::is_taken(&dest) {
                                match ops::next_free_name(&dest) {
                                    Ok(free) => dest = free,
                                    Err(_) => continue,
                                }
                            }
                            let op = match mode {
                                ClipMode::Copy => FileOp::Copy {
                                    from: source,
                                    to: dest,
                                },
                                ClipMode::Cut => FileOp::Move {
                                    from: source,
                                    to: dest,
                                },
                            };
                            let on_server = is_remote(op.source()) || remote::is_remote(&dest_dir);
                            match ops::apply_with_progress(&op, &progress) {
                                Ok(mut done) => {
                                    migrate_tags(&tags, &mut done);
                                    applied.push(done);
                                }
                                Err(err) if err.is::<ops::OpCanceled>() => break,
                                Err(err) => {
                                    failure.get_or_insert(format!("{err:#}"));
                                    // The next one would most likely wait
                                    // for the same dead connection.
                                    if on_server {
                                        break;
                                    }
                                }
                            }
                        }
                        (applied, failure)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.jobs.retain(|job| job.id != job_id);
                if !applied.is_empty() {
                    let verb = if mode == ClipMode::Copy {
                        "copied"
                    } else {
                        "moved"
                    };
                    this.notice = Some(
                        format!("{verb} {} {}", applied.len(), plural_items(applied.len())).into(),
                    );
                    this.follow_applied(&applied, false, cx);
                }
                analytics::ops_applied(&applied, source, requested, Some(started.elapsed()));
                if !applied.is_empty() {
                    this.journal.record(applied);
                }
                if let Some(error) = failure {
                    this.notice = Some(error.into());
                }
                this.refresh_after_op(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Delete the selected browse entries from the keyboard: to the OS
    /// trash (Delete), or for good (`permanent`, Shift+Delete). Asks
    /// first through the delete prompt (see `delete_prompt`).
    pub(super) fn delete_selected(&mut self, permanent: bool, cx: &mut Context<Self>) {
        if self.renaming.is_some()
            || !self.query.is_empty()
            || self.settings_open
            || self.delete_prompt.is_some()
        {
            return;
        }
        let items = self.selected_paths();
        let Some(label) = describe_items(&items) else {
            return;
        };
        let paths: Vec<PathBuf> = items.into_iter().map(|(path, _)| path).collect();
        self.request_delete(paths, label, permanent, cx);
    }

    /// Move every path to the OS trash as one undo batch (off-thread;
    /// each trash op is instant but there can be many).
    pub(super) fn delete_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let expiry = self.check_search_expiry(&paths);
        if !self.report_search_check(expiry, cx) || paths.is_empty() {
            return;
        }
        let identities = self.search_hits.clone();
        let tags = self.tags.clone();
        let requested = paths.len();
        let started = std::time::Instant::now();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    // Up front, so a stale target stops the batch before any
                    // item moves (as the UI-thread check used to).
                    verify_search_hits(&identities, &paths)?;
                    let mut applied = Vec::new();
                    let mut failure = None;
                    for path in paths {
                        if let Some(hit) = identities.get(&path)
                            && let Err(e) = filex::daemon::query::verify(hit)
                        {
                            failure = Some(format!("Stopped: search target changed: {e}"));
                            break;
                        }
                        if let Ok(mut done) = ops::apply(&FileOp::Delete { path }) {
                            migrate_tags(&tags, &mut done);
                            applied.push(done);
                        }
                    }
                    Ok::<_, String>((applied, failure))
                })
                .await;
            this.update(cx, |this, cx| {
                let Ok((applied, failure)) = outcome else {
                    this.report_search_check(outcome.map(drop), cx);
                    return;
                };
                analytics::ops_applied(
                    &applied,
                    ev::OpSource::Delete,
                    requested,
                    Some(started.elapsed()),
                );
                if !applied.is_empty() {
                    this.notice = Some(
                        if applied.len() == 1 {
                            applied[0].describe()
                        } else {
                            format!("moved {} items to the trash", applied.len())
                        }
                        .into(),
                    );
                    this.follow_applied(&applied, false, cx);
                    this.journal.record(applied);
                }
                if let Some(error) = failure {
                    this.notice = Some(error.into());
                }
                this.refresh_after_op(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Run a file operation, first probing its destination off-thread:
    /// an occupied one opens the conflict dialog instead of failing
    /// mid-apply.
    pub(super) fn run_op(&mut self, op: FileOp, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let occupied = cx
                .background_executor()
                .spawn({
                    let dest = op.destination();
                    async move { dest.filter(|dest| ops::is_taken(dest)) }
                })
                .await;
            this.update(cx, |this, cx| match occupied {
                Some(dest) => {
                    this.conflict = Some(ConflictState { op, dest });
                    cx.notify();
                }
                None => this.spawn_apply(op, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Resolve the open conflict dialog: keep both (retarget to the
    /// first free "name 2" variant) or cancel.
    pub(super) fn resolve_conflict(&mut self, keep_both: bool, cx: &mut Context<Self>) {
        let Some(ConflictState { op, dest }) = self.conflict.take() else {
            return;
        };
        cx.notify();
        if !keep_both {
            return;
        }
        cx.spawn(async move |this, cx| {
            let retargeted = cx
                .background_executor()
                .spawn(
                    async move { ops::next_free_name(&dest).map(|free| op.with_destination(free)) },
                )
                .await;
            this.update(cx, |this, cx| match retargeted {
                Ok(op) => this.spawn_apply(op, cx),
                Err(err) => {
                    this.notice = Some(format!("{err:#}").into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Execute a file operation on the background executor; success
    /// lands in the undo journal and refreshes the listing. Ops never
    /// touch the index — the watchers pick the change up as deltas.
    /// Copies and moves (the potentially long ones) appear in the jobs
    /// bar with progress and a cancel control while they run.
    pub(super) fn spawn_apply(&mut self, op: FileOp, cx: &mut Context<Self>) {
        if !self.validate_search_paths(&[op.source().to_path_buf()], cx) {
            return;
        }
        let expected = self.search_hits.get(op.source()).cloned();
        let progress = std::sync::Arc::new(ops::OpProgress::default());
        let job_id = self.next_job_id;
        if matches!(op, FileOp::Copy { .. } | FileOp::Move { .. }) {
            self.next_job_id += 1;
            let (verb, source) = match &op {
                FileOp::Copy { from, .. } => ("copying", from),
                FileOp::Move { from, .. } => ("moving", from),
                _ => unreachable!(),
            };
            let name = source
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            self.jobs.push(Job {
                id: job_id,
                label: format!("{verb} {name}").into(),
                progress: progress.clone(),
                paths: [op.source().to_path_buf()]
                    .into_iter()
                    .chain(op.destination())
                    .collect(),
            });
            self.spawn_job_ticker(job_id, cx);
            cx.notify();
        }
        let tags = self.tags.clone();
        let kind = ev::OpKind::of_op(&op);
        let started = std::time::Instant::now();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn({
                    let progress = progress.clone();
                    async move {
                        if let Some(hit) = expected {
                            filex::daemon::query::verify(&hit)?;
                        }
                        let mut applied = ops::apply_with_progress(&op, &progress)?;
                        migrate_tags(&tags, &mut applied);
                        anyhow::Ok(applied)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.jobs.retain(|job| job.id != job_id);
                match result {
                    Ok(applied) => {
                        this.notice = Some(applied.describe().into());
                        this.follow_applied(std::slice::from_ref(&applied), false, cx);
                        analytics::ops_applied(
                            std::slice::from_ref(&applied),
                            ev::OpSource::Single,
                            1,
                            Some(started.elapsed()),
                        );
                        this.journal.record(vec![applied]);
                    }
                    Err(err) if err.is::<ops::OpCanceled>() => {
                        analytics::op_failed(kind, ev::OpSource::Single, ev::IoError::Canceled);
                        this.notice = Some("canceled".into());
                    }
                    Err(err) => {
                        analytics::op_failed(kind, ev::OpSource::Single, ev::IoError::of(&err));
                        this.notice = Some(format!("{err:#}").into());
                    }
                }
                this.refresh_after_op(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Refresh the UI while job `id` runs, so its progress bar moves.
    /// Exits as soon as the job leaves the list.
    pub(super) fn spawn_job_ticker(&self, id: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let alive = this.update(cx, |this, cx| {
                    let alive = this.jobs.iter().any(|job| job.id == id);
                    if alive {
                        cx.notify();
                    }
                    alive
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn cancel_job(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(job) = self.jobs.iter().find(|job| job.id == id) {
            job.progress.request_cancel();
            self.notice = Some("canceling…".into());
            cx.notify();
        }
    }

    /// Undo the most recent file operation (cmd-z / ctrl-z). The disk
    /// work runs off-thread; a failed undo goes back on the journal so
    /// the user can fix the cause and retry.
    pub(super) fn undo_last(&mut self, cx: &mut Context<Self>) {
        let Some(batch) = self.journal.pop() else {
            self.notice = Some("nothing to undo".into());
            cx.notify();
            return;
        };
        let tags = self.tags.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn({
                    let batch = batch.clone();
                    async move {
                        ops::undo_batch(&batch)?;
                        // Only reverse tag migration once the files are
                        // back; a failed file undo leaves both untouched.
                        for op in batch.iter().rev() {
                            if let Err(err) = tags.undo_applied(op) {
                                tracing::error!("failed to undo tag migration: {err:#}");
                            }
                        }
                        anyhow::Ok(())
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                fa::track(ev::Undo {
                    items: batch.len(),
                    kinds: batch.iter().map(ev::OpKind::of_applied).collect(),
                    ok: result.is_ok(),
                    error: result.as_ref().err().map(ev::IoError::of),
                });
                match result {
                    Ok(()) => {
                        this.follow_applied(&batch, true, cx);
                        let label = if batch.len() == 1 {
                            batch[0].describe()
                        } else {
                            format!("{} operations", batch.len())
                        };
                        this.notice = Some(format!("undid: {label}").into());
                    }
                    Err(err) => {
                        this.notice = Some(format!("undo failed: {err:#}").into());
                        this.journal.restore(batch);
                    }
                }
                this.refresh_after_op(cx);
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use filex::settings::{FolderIcon, Settings};
    use std::collections::BTreeSet;

    /// The off-thread half of the delete flow's search check: a hit whose
    /// file is gone fails with the notice; non-hit paths are not touched.
    #[test]
    fn verify_search_hits_flags_a_changed_target() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let meta = std::fs::symlink_metadata(&file).unwrap();
        let hit = filex::daemon::ipc::Hit {
            id: 1,
            name: "a.txt".into(),
            path: file.clone(),
            is_dir: false,
            identity: filex::ingest::identity(&file, &meta),
            tier: filex::search::literal::Tier::Exact,
        };
        let hits = std::collections::HashMap::from([(file.clone(), hit)]);
        let other = dir.path().join("not-a-hit");
        assert_eq!(
            verify_search_hits(&hits, &[file.clone(), other.clone()]),
            Ok(())
        );
        std::fs::remove_file(&file).unwrap();
        let err = verify_search_hits(&hits, std::slice::from_ref(&file)).unwrap_err();
        assert!(err.starts_with("Search target changed"), "{err}");
        assert_eq!(verify_search_hits(&hits, &[other]), Ok(()));
    }

    fn with_icons(entries: &[(&str, FolderIcon)]) -> Settings {
        let mut settings = Settings::default();
        for (path, icon) in entries {
            settings.folder_icons.insert(PathBuf::from(path), *icon);
        }
        settings
    }

    fn icon_paths(settings: &Settings) -> BTreeSet<PathBuf> {
        settings.folder_icons.keys().cloned().collect()
    }

    fn paths(list: &[&str]) -> BTreeSet<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    fn assert_move_like_round_trips(op: ops::AppliedOp) {
        let mut settings = with_icons(&[
            ("/a/Photos", FolderIcon::Pictures),
            ("/a/Photos/Raw", FolderIcon::Code),
            ("/a/Music", FolderIcon::Music),
        ]);
        apply_folder_icon_op(&mut settings, &op, false);
        assert_eq!(
            icon_paths(&settings),
            paths(&["/a/Music", "/b/Photos", "/b/Photos/Raw"])
        );
        assert_eq!(
            settings.folder_icons.get(Path::new("/b/Photos/Raw")),
            Some(&FolderIcon::Code)
        );

        apply_folder_icon_op(&mut settings, &op, true);
        assert_eq!(
            icon_paths(&settings),
            paths(&["/a/Music", "/a/Photos", "/a/Photos/Raw"])
        );
        assert_eq!(
            settings.folder_icons.get(Path::new("/a/Photos")),
            Some(&FolderIcon::Pictures)
        );
    }

    #[test]
    fn folder_icon_moved_choices_follow_and_undo_returns_them() {
        assert_move_like_round_trips(ops::AppliedOp::Moved {
            from: "/a/Photos".into(),
            to: "/b/Photos".into(),
        });
    }

    #[test]
    fn folder_icon_renamed_choices_follow_and_undo_returns_them() {
        assert_move_like_round_trips(ops::AppliedOp::Renamed {
            from: "/a/Photos".into(),
            to: "/b/Photos".into(),
        });
    }

    #[test]
    fn folder_icon_copied_gains_choices_and_undo_clears_only_the_copy() {
        let mut settings = with_icons(&[
            ("/a/Photos", FolderIcon::Pictures),
            ("/a/Photos/Raw", FolderIcon::Code),
        ]);
        let op = ops::AppliedOp::Copied {
            from: "/a/Photos".into(),
            to: "/a/Photos 2".into(),
        };
        apply_folder_icon_op(&mut settings, &op, false);
        assert_eq!(
            icon_paths(&settings),
            paths(&[
                "/a/Photos",
                "/a/Photos 2",
                "/a/Photos 2/Raw",
                "/a/Photos/Raw"
            ])
        );

        apply_folder_icon_op(&mut settings, &op, true);
        assert_eq!(
            icon_paths(&settings),
            paths(&["/a/Photos", "/a/Photos/Raw"])
        );
        assert_eq!(
            settings.folder_icons.get(Path::new("/a/Photos")),
            Some(&FolderIcon::Pictures)
        );
    }

    #[test]
    fn folder_icon_deleted_and_created_leave_choices_alone_both_ways() {
        let before = with_icons(&[("/a/Photos", FolderIcon::Pictures)]);
        let ops = [
            ops::AppliedOp::Deleted {
                original: "/a/Photos".into(),
                restore: ops::TrashRestore::Unknown,
                removed_tags: Vec::new(),
            },
            ops::AppliedOp::Created {
                path: "/a/Photos".into(),
            },
        ];
        for op in &ops {
            for undo in [false, true] {
                let mut settings = before.clone();
                apply_folder_icon_op(&mut settings, op, undo);
                assert_eq!(settings, before, "{op:?} undo={undo}");
            }
        }
    }
}

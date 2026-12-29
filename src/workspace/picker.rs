//! Picker mode: choosing files or a folder in the normal browser and search.
//! The Just in page uses it in place to ask where files go ([`Filing`]).
//!
//! The rest is about `filex --pick`: the normal browser and search in a window
//! that answers another app's Open / Save / Select Folder request.
//!
//! The request arrives as JSON on stdin and exactly one answer leaves on
//! stdout (see `filex::picker`). Exiting without writing one means "use
//! the system dialog instead" to the caller, so every user-visible way
//! out — Cancel, Escape, closing the window — writes `Cancelled` first.

use super::*;
use filex::picker::{PickMode, PickRequest, PickResponse, SaveNameError, resolve_save_path};
use std::io::{Read as _, Write as _};
use std::sync::atomic::{AtomicBool, Ordering};

/// Marks the process as a picker before its window exists, so
/// `Workspace::new` skips app-lifetime chores (see there).
pub(super) struct PickerProcess;
impl gpui::Global for PickerProcess {}

/// Set once an answer has been written, so quitting after a pick does not
/// also write `Cancelled`.
static RESPONDED: AtomicBool = AtomicBool::new(false);

/// What the `picker_closed` event needs, fixed at start: the dialog kind,
/// when it opened, and whether the user shares analytics.
static SESSION: std::sync::OnceLock<(ev::PickerMode, std::time::Instant, bool)> =
    std::sync::OnceLock::new();

fn picker_mode(mode: PickMode) -> ev::PickerMode {
    match mode {
        PickMode::OpenFile => ev::PickerMode::OpenFile,
        PickMode::SaveFile => ev::PickerMode::SaveFile,
        PickMode::PickFolder => ev::PickerMode::PickFolder,
    }
}

/// The folder is for Filex's own use: where to move `paths`, asked from the
/// Just in page. The browser goes back there, and `history` with it.
pub(super) struct Filing {
    paths: Vec<PathBuf>,
    history: (Vec<PathBuf>, Vec<PathBuf>),
}

pub(super) struct PickerState {
    /// `None` answers another app.
    pub(super) filing: Option<Filing>,
    pub(super) request: PickRequest,
    pub(super) filter_index: usize,
    /// The file-name box (Save only).
    pub(super) name_input: Option<gpui::Entity<SearchInput>>,
    pub(super) error: Option<SharedString>,
    /// A Save target that exists and awaits "Replace?" confirmation.
    pub(super) replace: Option<PathBuf>,
    /// The type dropdown, anchored where it was clicked.
    pub(super) filter_menu: Option<Point<Pixels>>,
}

/// Entry point for `filex --pick`. Reads the request before any window
/// exists; a request this build cannot serve exits with status 2 and no
/// output, which tells the caller to show the system dialog.
pub fn run_picker() {
    let _logging_guard = filex::diagnostics::logging::init("filex-picker");
    let request = match read_request() {
        Ok(request) => request,
        Err(err) => {
            tracing::warn!("picker request rejected: {err:#}");
            // `exit` skips destructors: flush the log first.
            drop(_logging_guard);
            std::process::exit(2);
        }
    };
    tracing::info!(mode = ?request.mode, "picker starting");
    let consent = filex::settings::default_settings_file()
        .and_then(|file| filex::settings::Settings::load(&file).ok())
        .is_some_and(|s| s.share_diagnostics);
    let _ = SESSION.set((
        picker_mode(request.mode),
        std::time::Instant::now(),
        consent,
    ));
    gpui_platform::application()
        .with_assets(ui::assets::Assets)
        .run(move |cx: &mut App| {
            app::init_app(cx);
            cx.set_global(PickerProcess);
            cx.on_app_quit(|_| async {
                respond(&PickResponse::Cancelled);
            })
            .detach();
            let title: SharedString = request.window_title().to_string().into();
            let owner = request.owner;
            let window = app::open_workspace_window(
                size(px(960.), px(620.)),
                Some(title),
                cx,
                move |ws, cx| ws.enter_picker(request, cx),
            );
            cx.spawn(async move |cx| {
                let window = window.await?;
                // Read the handle inside the update, move the window
                // outside it (see `owner_attacher`).
                let attach = owner.and_then(|owner| {
                    window
                        .update(cx, |_, window, _| platform::owner_attacher(window, owner))
                        .ok()
                        .flatten()
                });
                if let Some(attach) = attach {
                    attach();
                }
                anyhow::Ok(())
            })
            .detach_and_log_err(cx);
        });
}

fn read_request() -> anyhow::Result<PickRequest> {
    let mut json = String::new();
    std::io::stdin().read_to_string(&mut json)?;
    let request: PickRequest = serde_json::from_str(&json)?;
    anyhow::ensure!(
        request.version == filex::picker::PROTOCOL_VERSION,
        "protocol version {} (expected {})",
        request.version,
        filex::picker::PROTOCOL_VERSION
    );
    Ok(request)
}

/// Write the one answer. Later calls are ignored.
fn respond(response: &PickResponse) {
    if RESPONDED.swap(true, Ordering::SeqCst) {
        return;
    }
    // The picker never uses the network: the event waits on disk for the
    // main app. One small append, as the process exits.
    if let Some(&(mode, opened, consent)) = SESSION.get() {
        let (outcome, items) = match response {
            PickResponse::Picked { paths, .. } => (ev::PickerOutcome::Picked, paths.len()),
            PickResponse::Cancelled => (ev::PickerOutcome::Cancelled, 0),
        };
        fa::record_offline(
            "filex",
            env!("CARGO_PKG_VERSION"),
            consent,
            ev::PickerClosed {
                mode,
                outcome,
                items,
                duration_ms: opened.elapsed(),
            },
        );
    }
    let mut out = std::io::stdout().lock();
    if let Ok(line) = serde_json::to_string(response) {
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

impl Workspace {
    pub(super) fn enter_picker(&mut self, request: PickRequest, cx: &mut Context<Self>) {
        let name_input = (request.mode == PickMode::SaveFile).then(|| {
            let input = cx.new(SearchInput::new);
            input.update(cx, |input, cx| {
                input.set_propagate_empty(false);
                input.set_placeholder("File name", cx);
                if let Some(name) = &request.file_name {
                    input.set_text(name.clone(), cx);
                    // As in the system dialog: the stem is selected, so
                    // typing renames without losing the extension.
                    input.select_range(0..filex::picker::stem_len(name), cx);
                }
            });
            input
        });
        let filter_index = request
            .filter_index
            .min(request.filters.len().saturating_sub(1));
        let start = request.folder.clone().unwrap_or_else(|| self.cwd.clone());
        self.picker = Some(PickerState {
            filing: None,
            request,
            filter_index,
            name_input,
            error: None,
            replace: None,
            filter_menu: None,
        });
        self.load_dir(&start, cx);
    }

    /// Browse for a folder to move `paths` into, in this window.
    pub(super) fn pick_filing_folder(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let title = match &paths[..] {
            [one] => {
                let name = one.file_name().unwrap_or_default().to_string_lossy();
                format!("Move “{name}”")
            }
            many => format!("Move {} files", many.len()),
        };
        let request = PickRequest {
            version: filex::picker::PROTOCOL_VERSION,
            mode: PickMode::PickFolder,
            multiple: false,
            title: Some(title),
            ok_label: Some("Move Here".into()),
            folder: self.user_dirs.get("home").map(Path::to_path_buf),
            file_name: None,
            filters: Vec::new(),
            filter_index: 0,
            default_extension: None,
            confirm_overwrite: false,
            owner: None,
        };
        let history = (self.history_back.clone(), self.history_forward.clone());
        self.history_back.push(self.cwd.clone());
        self.enter_picker(request, cx);
        if let Some(picker) = &mut self.picker {
            picker.filing = Some(Filing { paths, history });
        }
    }

    /// Put the Just in page back after [`Self::pick_filing_folder`], with the
    /// same files selected, and hand them over. `None` when another app is
    /// asking, or nobody is. Switching tabs ends the question too.
    pub(super) fn end_filing_pick(&mut self, cx: &mut Context<Self>) -> Option<Vec<PathBuf>> {
        let picker = self.picker.take_if(|picker| picker.filing.is_some())?;
        let Filing { paths, history } = picker.filing?;
        self.clear_search(cx);
        self.load_dir(&filex::just_in::location(), cx);
        (self.history_back, self.history_forward) = history;
        self.selection.clear();
        for ix in 0..self.entries.len() {
            if paths.contains(&self.entries[ix].path) {
                self.selection.toggle(ix);
            }
        }
        cx.notify();
        Some(paths)
    }

    /// Where keyboard focus starts: the file-name box for Save (Enter
    /// saves at once, as in the system dialog), else the file list.
    pub(super) fn initial_focus(&self, cx: &App) -> gpui::FocusHandle {
        self.picker
            .as_ref()
            .and_then(|p| p.name_input.as_ref())
            .map_or_else(|| self.focus_handle.clone(), |input| input.focus_handle(cx))
    }

    /// Whether a row belongs in the picker's lists: folders always (to
    /// navigate, or to pick in folder mode); files only outside folder mode
    /// and when the active type filter accepts their name. Everything
    /// shows when not picking.
    pub(super) fn picker_shows(&self, name: &str, is_dir: bool) -> bool {
        self.picker.as_ref().is_none_or(|picker| {
            shows_in_picker(&picker.request, picker.filter_index, name, is_dir)
        })
    }

    /// Apply [`Self::picker_shows`] to a folder listing.
    pub(super) fn picker_filter_entries(&self, entries: &mut Vec<Entry>) {
        if self.picker.is_some() {
            entries.retain(|e| self.picker_shows(&e.name, e.is_dir));
        }
    }

    /// Enter / double-click on a file while picking. Returns `false` when
    /// not in picker mode, so the caller opens the file normally.
    pub(super) fn picker_activate_file(
        &mut self,
        path: &Path,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(picker) = &self.picker else {
            return false;
        };
        match picker.request.mode {
            PickMode::OpenFile => self.picker_confirm(window, cx),
            PickMode::SaveFile => {
                self.picker_set_name(path, cx);
                self.picker_confirm(window, cx);
            }
            PickMode::PickFolder => {}
        }
        true
    }

    /// A single click on a file in Save mode copies its name into the box,
    /// as the system dialog does.
    pub(super) fn picker_set_name(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(input) = self.picker.as_ref().and_then(|p| p.name_input.clone()) else {
            return;
        };
        if let Some(name) = path.file_name() {
            let name = name.to_string_lossy().into_owned();
            input.update(cx, |input, cx| input.set_text(name, cx));
        }
    }

    /// The file at row `ix` of the active list, when picking a Save name.
    pub(super) fn picker_clicked_file(&self, ix: usize) -> Option<PathBuf> {
        let picker = self.picker.as_ref()?;
        if picker.request.mode != PickMode::SaveFile {
            return None;
        }
        if self.query.is_empty() {
            let entry = self.entries.get(ix)?;
            (!entry.is_dir).then(|| entry.path.clone())
        } else {
            let row = self.results.get(ix)?;
            (!row.is_dir).then(|| row.target.clone())
        }
    }

    /// The selected rows of the active list as (path, is_dir).
    fn picker_selection(&self) -> Vec<(PathBuf, bool)> {
        let selection = self.active_selection();
        if self.query.is_empty() {
            selection
                .iter()
                .filter_map(|ix| self.entries.get(ix))
                .map(|e| (e.path.clone(), e.is_dir))
                .collect()
        } else {
            selection
                .iter()
                .filter_map(|ix| self.results.get(ix))
                .map(|r| (r.target.clone(), r.is_dir))
                .collect()
        }
    }

    /// The confirm button / Enter in the name box.
    pub(super) fn picker_confirm(&mut self, _window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(picker) = &self.picker else {
            return;
        };
        // Enter while "Replace?" is up answers it (focus stays in the name
        // box under the modal, so Enter arrives here).
        if picker.replace.is_some() {
            self.picker_resolve_replace(true, cx);
            return;
        }
        let outcome = match picker.request.mode {
            PickMode::OpenFile => self.confirm_open(),
            PickMode::PickFolder => self.confirm_folder(),
            PickMode::SaveFile => self.confirm_save(cx),
        };
        match outcome {
            Confirm::Done(paths) => self.picker_finish(paths, cx),
            Confirm::Navigate(dir) => {
                self.clear_search(cx);
                self.navigate(dir, NavVia::Picker, cx);
            }
            Confirm::Check(path) => self.check_save_target(path, cx),
            Confirm::Error(message) => {
                if let Some(picker) = &mut self.picker {
                    picker.error = Some(message.into());
                }
            }
            Confirm::Nothing => {}
        }
        cx.notify();
    }

    fn confirm_open(&self) -> Confirm {
        let multiple = self.picker.as_ref().is_some_and(|p| p.request.multiple);
        decide_open(&self.picker_selection(), multiple)
    }

    fn confirm_folder(&self) -> Confirm {
        decide_folder(&self.picker_selection(), &self.cwd)
    }

    fn confirm_save(&self, cx: &App) -> Confirm {
        let Some(picker) = &self.picker else {
            return Confirm::Nothing;
        };
        let typed = picker
            .name_input
            .as_ref()
            .map(|input| input.read(cx).text().to_string())
            .unwrap_or_default();
        if filex::drives::is_page(&self.cwd) && !Path::new(typed.trim()).is_absolute() {
            return Confirm::Error("Open a folder to save into.".into());
        }
        let path = match resolve_save_path(&self.cwd, &typed, &picker.request, picker.filter_index)
        {
            Ok(path) => path,
            Err(SaveNameError::Empty) => return Confirm::Error("Type a file name.".into()),
            Err(SaveNameError::InvalidCharacter(c)) => {
                return Confirm::Error(format!("File names can't contain “{c}”."));
            }
        };
        Confirm::Check(path)
    }

    /// Whether a Save target is a folder (go there), an existing file (ask
    /// before replacing) or new (done). The stat runs off the UI thread:
    /// the typed path may be on a slow network share.
    fn check_save_target(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let confirm_overwrite = self
            .picker
            .as_ref()
            .is_some_and(|p| p.request.confirm_overwrite);
        cx.spawn(async move |this, cx| {
            let probe = path.clone();
            let kind = cx
                .background_executor()
                .spawn(async move { std::fs::metadata(&probe).map(|m| m.is_dir()).ok() })
                .await;
            this.update(cx, |this, cx| match kind {
                Some(true) => {
                    this.clear_search(cx);
                    this.navigate(path, NavVia::Picker, cx);
                }
                Some(false) if confirm_overwrite => {
                    if let Some(picker) = &mut this.picker {
                        picker.replace = Some(path);
                    }
                    cx.notify();
                }
                _ => this.picker_finish(vec![path], cx),
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn picker_resolve_replace(&mut self, replace: bool, cx: &mut Context<Self>) {
        let Some(path) = self.picker.as_mut().and_then(|p| p.replace.take()) else {
            return;
        };
        if replace {
            self.picker_finish(vec![path], cx);
        }
        cx.notify();
    }

    fn picker_finish(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if let Some(files) = self.end_filing_pick(cx) {
            if let Some(folder) = paths.into_iter().next() {
                self.file_into(folder, files, cx);
            }
            return;
        }
        if paths.iter().any(|path| is_remote(path)) {
            if let Some(picker) = &mut self.picker {
                picker.error = Some(
                    "Other apps can’t use a server’s files. Copy it to this computer first.".into(),
                );
            }
            cx.notify();
            return;
        }
        let filter_index = self.picker.as_ref().map_or(0, |p| p.filter_index);
        tracing::info!(count = paths.len(), "picker confirmed");
        respond(&PickResponse::Picked {
            paths: filex::picker::host_paths(paths),
            filter_index,
        });
        cx.quit();
    }

    pub(super) fn picker_cancel(&mut self, cx: &mut Context<Self>) {
        if self.end_filing_pick(cx).is_some() {
            return;
        }
        respond(&PickResponse::Cancelled);
        cx.quit();
    }

    pub(super) fn set_picker_filter(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        picker.filter_menu = None;
        if picker.filter_index != index {
            picker.filter_index = index;
            let cwd = self.cwd.clone();
            self.load_dir(&cwd, cx);
            if !self.query.is_empty() {
                self.update_search(cx);
            }
        }
        cx.notify();
    }

    /// The bottom bar: type filter, file name (Save), Cancel and confirm.
    pub(super) fn render_picker_bar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let picker = self.picker.as_ref()?;
        let theme = *cx.theme();
        // File types mean nothing when choosing a folder.
        let filter = picker
            .request
            .filter(picker.filter_index)
            .filter(|_| picker.request.mode != PickMode::PickFolder)
            .map(|f| {
                ui::button::button(
                    &theme,
                    "picker-filter",
                    format!("{}  ▾", f.name),
                    ui::button::Variant::Secondary,
                    ui::button::Size::Regular,
                )
                .max_w(px(260.))
                .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                    let position = Self::clamped_menu_position(event.position(), 120., window);
                    if let Some(picker) = &mut this.picker {
                        picker.filter_menu = Some(position);
                    }
                    cx.notify();
                }))
            });
        let name = picker.name_input.as_ref().map(|input| {
            let focused = input.focus_handle(cx).is_focused(window);
            ui::top_bar::field(&theme, focused, picker.error.is_some())
                .id("picker-name")
                // Reuses the path box's bindings: Enter submits, Escape
                // cancels, and single-key shortcuts stay typeable.
                .key_context("PathInput")
                .on_action(cx.listener(|this, _: &SubmitPath, window, cx| {
                    this.picker_confirm(Some(window), cx);
                }))
                .on_action(cx.listener(|this, _: &CancelPath, _window, cx| {
                    // Escape backs out of "Replace?" first, then cancels.
                    if this.picker.as_ref().is_some_and(|p| p.replace.is_some()) {
                        this.picker_resolve_replace(false, cx);
                    } else {
                        this.picker_cancel(cx);
                    }
                }))
                .flex_1()
                .min_w_0()
                .child(div().flex_1().min_w_0().child(input.clone()))
        });
        Some(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap_1()
                .px_4()
                .py_3()
                .border_t_1()
                .border_color(theme.border)
                .children(
                    picker
                        .error
                        .clone()
                        .map(|error| div().text_xs().text_color(theme.warn).child(error)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        // The asking app's own words ("Export report"):
                        // the custom title bar does not show the window
                        // title, so the bar carries it.
                        .child(
                            div()
                                .flex_none()
                                .max_w(px(240.))
                                .truncate()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(picker.request.window_title().to_string()),
                        )
                        .children(name)
                        .when(picker.name_input.is_none(), |row| row.child(div().flex_1()))
                        .children(filter)
                        .children((picker.request.mode == PickMode::PickFolder).then(|| {
                            ui::button::button(
                                &theme,
                                "picker-new-folder",
                                "New Folder",
                                ui::button::Variant::Secondary,
                                ui::button::Size::Regular,
                            )
                            .on_click(cx.listener(
                                |this, _: &ClickEvent, _window, cx| {
                                    this.new_folder_named(None, cx);
                                },
                            ))
                        }))
                        .child(
                            ui::button::button(
                                &theme,
                                "picker-cancel",
                                "Cancel",
                                ui::button::Variant::Secondary,
                                ui::button::Size::Regular,
                            )
                            .on_click(cx.listener(
                                |this, _: &ClickEvent, _window, cx| {
                                    this.picker_cancel(cx);
                                },
                            )),
                        )
                        .child(
                            ui::button::button(
                                &theme,
                                "picker-confirm",
                                picker.request.confirm_label().to_string(),
                                ui::button::Variant::Primary,
                                ui::button::Size::Regular,
                            )
                            .on_click(cx.listener(
                                |this, _: &ClickEvent, window, cx| {
                                    this.picker_confirm(Some(window), cx);
                                },
                            )),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_picker_filter_menu(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let picker = self.picker.as_ref()?;
        let position = picker.filter_menu?;
        let theme = *cx.theme();
        let items = picker
            .request
            .filters
            .iter()
            .enumerate()
            .map(|(i, filter)| {
                let mark = if i == picker.filter_index { "✓" } else { " " };
                let label = format!("{mark}  {}", filter.name);
                ui::menu::item(&theme, ("picker-filter-item", i), label, false)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.set_picker_filter(i, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        Some(
            ui::menu::overlay("picker-filter-overlay")
                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                    if let Some(picker) = &mut this.picker {
                        picker.filter_menu = None;
                    }
                    cx.notify();
                }))
                .child(ui::menu::panel(&theme, position, items))
                .into_any_element(),
        )
    }

    pub(super) fn render_picker_replace_modal(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let path = self.picker.as_ref()?.replace.as_ref()?;
        let theme = *cx.theme();
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Some(ui::modal::present(
            "picker-replace-in",
            ui::modal::backdrop(&theme, "picker-replace-backdrop")
                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                    this.picker_resolve_replace(false, cx);
                }))
                .child(
                    ui::modal::panel(&theme, "picker-replace-panel")
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(ui::modal::intro(
                            ui::modal::glyph(
                                &theme,
                                "icons/triangle-alert.svg",
                                ui::modal::Tone::Danger,
                            ),
                            ui::modal::title(&theme, format!("“{name}” already exists")),
                            ui::modal::message(
                                &theme,
                                "Replacing it overwrites the existing file.",
                            ),
                        ))
                        .child(
                            ui::modal::buttons(&theme)
                                .child(
                                    ui::modal::button(
                                        &theme,
                                        "picker-replace-no",
                                        "Cancel",
                                        ui::button::Variant::Secondary,
                                    )
                                    .on_click(cx.listener(
                                        |this, _: &ClickEvent, _window, cx| {
                                            this.picker_resolve_replace(false, cx);
                                        },
                                    )),
                                )
                                .child(
                                    ui::modal::button(
                                        &theme,
                                        "picker-replace-yes",
                                        "Replace",
                                        ui::button::Variant::Danger,
                                    )
                                    .on_click(cx.listener(
                                        |this, _: &ClickEvent, _window, cx| {
                                            this.picker_resolve_replace(true, cx);
                                        },
                                    )),
                                ),
                        ),
                ),
        ))
    }
}

/// Whether a row belongs in the picker's lists for `request` with type
/// filter `filter_index` active: folders always; files only outside folder
/// mode and when the filter (if any) accepts `name`.
fn shows_in_picker(request: &PickRequest, filter_index: usize, name: &str, is_dir: bool) -> bool {
    if is_dir {
        return true;
    }
    request.mode != PickMode::PickFolder
        && request
            .filter(filter_index)
            .is_none_or(|filter| filter.matches(name))
}

/// Open-mode confirm on `selected` (path, is_dir) rows: one folder alone
/// navigates into it, as Enter does in the system dialog; otherwise the
/// selected files are returned (folders dropped), at most one unless
/// `multiple`.
fn decide_open(selected: &[(PathBuf, bool)], multiple: bool) -> Confirm {
    if let [(dir, true)] = selected {
        return Confirm::Navigate(dir.clone());
    }
    let files: Vec<PathBuf> = selected
        .iter()
        .filter(|(_, is_dir)| !is_dir)
        .map(|(path, _)| path.clone())
        .collect();
    match files.len() {
        0 => Confirm::Nothing,
        n if n > 1 && !multiple => Confirm::Error("Select one file.".into()),
        _ => Confirm::Done(files),
    }
}

/// Select Folder confirm: the one selected folder, else the current
/// folder `cwd`. "This PC" is not a folder and is rejected.
fn decide_folder(selected: &[(PathBuf, bool)], cwd: &Path) -> Confirm {
    let dir = match selected {
        [(dir, true)] => dir.clone(),
        _ => cwd.to_path_buf(),
    };
    if filex::drives::is_page(&dir) {
        return Confirm::Error("Choose a folder or drive.".into());
    }
    Confirm::Done(vec![dir])
}

/// What the confirm button does with the current state.
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
enum Confirm {
    Done(Vec<PathBuf>),
    Navigate(PathBuf),
    /// A Save path to classify before finishing ([`Workspace::check_save_target`]).
    Check(PathBuf),
    Error(String),
    Nothing,
}

#[cfg(test)]
mod tests {
    use super::*;
    use filex::picker::FileFilter;

    fn request(mode: PickMode) -> PickRequest {
        PickRequest {
            version: filex::picker::PROTOCOL_VERSION,
            mode,
            multiple: false,
            title: None,
            ok_label: None,
            folder: None,
            file_name: None,
            filters: vec![
                FileFilter {
                    name: "Images".into(),
                    patterns: vec!["*.png".into()],
                },
                FileFilter {
                    name: "All files".into(),
                    patterns: vec!["*.*".into()],
                },
            ],
            filter_index: 0,
            default_extension: None,
            confirm_overwrite: true,
            owner: None,
        }
    }

    fn row(path: &str, is_dir: bool) -> (PathBuf, bool) {
        (PathBuf::from(path), is_dir)
    }

    #[test]
    fn open_single_folder_navigates_into_it() {
        assert_eq!(
            decide_open(&[row("docs", true)], false),
            Confirm::Navigate(PathBuf::from("docs"))
        );
    }

    #[test]
    fn open_with_nothing_or_only_folders_does_nothing() {
        assert_eq!(decide_open(&[], false), Confirm::Nothing);
        assert_eq!(
            decide_open(&[row("a", true), row("b", true)], true),
            Confirm::Nothing
        );
    }

    #[test]
    fn open_drops_folders_mixed_with_files() {
        assert_eq!(
            decide_open(&[row("docs", true), row("a.png", false)], false),
            Confirm::Done(vec![PathBuf::from("a.png")])
        );
    }

    #[test]
    fn open_two_files_needs_multiple() {
        let selected = [row("a.png", false), row("b.png", false)];
        assert_eq!(
            decide_open(&selected, false),
            Confirm::Error("Select one file.".into())
        );
        assert_eq!(
            decide_open(&selected, true),
            Confirm::Done(vec![PathBuf::from("a.png"), PathBuf::from("b.png")])
        );
    }

    #[test]
    fn folder_returns_the_single_selected_folder() {
        assert_eq!(
            decide_folder(&[row("docs", true)], Path::new("home")),
            Confirm::Done(vec![PathBuf::from("docs")])
        );
    }

    #[test]
    fn folder_falls_back_to_cwd() {
        let cwd = Path::new("home");
        let expected = Confirm::Done(vec![cwd.to_path_buf()]);
        assert_eq!(decide_folder(&[], cwd), expected);
        assert_eq!(decide_folder(&[row("a.txt", false)], cwd), expected);
        assert_eq!(
            decide_folder(&[row("a", true), row("b", true)], cwd),
            expected
        );
    }

    #[test]
    fn folder_rejects_this_pc() {
        let this_pc = filex::drives::this_pc();
        let rejected = Confirm::Error("Choose a folder or drive.".into());
        assert_eq!(decide_folder(&[], &this_pc), rejected);
        assert_eq!(
            decide_folder(&[(this_pc.clone(), true)], Path::new("home")),
            rejected
        );
    }

    #[test]
    fn directories_always_show() {
        for mode in [PickMode::OpenFile, PickMode::SaveFile, PickMode::PickFolder] {
            assert!(shows_in_picker(&request(mode), 0, "docs", true));
        }
    }

    #[test]
    fn files_hidden_in_folder_mode() {
        let req = request(PickMode::PickFolder);
        assert!(!shows_in_picker(&req, 0, "a.png", false));
        assert!(!shows_in_picker(&req, 99, "a.png", false));
    }

    #[test]
    fn files_follow_the_active_filter() {
        let req = request(PickMode::OpenFile);
        assert!(shows_in_picker(&req, 0, "a.png", false));
        assert!(!shows_in_picker(&req, 0, "a.txt", false));
        assert!(shows_in_picker(&req, 1, "a.txt", false));
        // No filter at this index: everything shows.
        assert!(shows_in_picker(&req, 99, "a.txt", false));
        let mut no_filters = request(PickMode::SaveFile);
        no_filters.filters.clear();
        assert!(shows_in_picker(&no_filters, 0, "a.txt", false));
    }
}

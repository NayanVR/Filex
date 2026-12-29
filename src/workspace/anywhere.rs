//! Find files from any app: a system-wide shortcut opens a small panel over
//! whatever is in front, to open a file, show it in Filex, or drag it out.
//! Opt-in (Settings › Integration), because it takes a shortcut from every
//! other app and keeps Filex running once its window is closed.
//!
//! The shortcut comes from the `global-hotkey` crate: `RegisterEventHotKey`
//! on macOS (needs no permission), `RegisterHotKey` on Windows, a key grab on
//! X11. Wayland gives apps no way to do this, so it isn't offered there.

use super::*;
use filex::daemon::ipc::{Client, Query};
use filex::launch::Browse;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

/// The shortcut's id in the catalog.
pub(super) const SHORTCUT: &str = "find_anywhere";
/// Shows the selected file in Filex instead of opening it.
pub(super) const REVEAL_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};
/// The panel's key context.
pub(super) const KEY_CONTEXT: &str = "FindAnywhere";

const WIDTH: f32 = 640.;
const HEIGHT: f32 = 456.;
const INPUT_HEIGHT: f32 = 56.;
const ROW_HEIGHT: f32 = 44.;
const FOOTER_HEIGHT: f32 = 36.;
const LIMIT: usize = 50;

/// Whether this desktop lets an app have a system-wide shortcut.
pub(super) fn supported() -> bool {
    !cfg!(target_os = "linux")
        || std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_some()
}

/// The shortcut as registered with the system. Only the browsing process has
/// this global: a picker or a test never takes a system shortcut.
pub(super) struct Shortcut {
    manager: Option<GlobalHotKeyManager>,
    held: Option<HotKey>,
    /// Why the shortcut the user asked for doesn't work.
    problem: Option<SharedString>,
}

impl gpui::Global for Shortcut {}

/// Start listening for the shortcut, as `settings` has it. Must run on the
/// main thread, whose event loop the system delivers it through.
pub(super) fn start(settings: Option<&filex::settings::Settings>, cx: &mut App) {
    if !supported() {
        return;
    }
    let (pressed, mut presses) = futures::channel::mpsc::unbounded::<()>();
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if event.state == HotKeyState::Pressed {
            pressed.unbounded_send(()).ok();
        }
    }));
    cx.set_global(Shortcut {
        manager: None,
        held: None,
        problem: None,
    });
    cx.spawn(async move |cx| {
        use futures::StreamExt as _;
        while presses.next().await.is_some() {
            cx.update(toggle);
        }
    })
    .detach();
    if let Some(settings) = settings {
        sync(settings, cx);
    }
}

/// Hold the shortcut `settings` asks for, or none.
pub(super) fn sync(settings: &filex::settings::Settings, cx: &mut App) {
    if !cx.has_global::<Shortcut>() {
        return;
    }
    let chord = (shortcuts::catalog().iter())
        .find(|spec| spec.id == SHORTCUT)
        .and_then(|spec| shortcuts::active_keys(spec, &settings.keyboard_shortcuts).pop());
    let wanted = match chord.as_deref().map(hotkey) {
        Some(Ok(key)) if settings.find_anywhere => Ok(Some(key)),
        Some(Err(problem)) if settings.find_anywhere => Err(problem),
        None if settings.find_anywhere => Err("Choose a shortcut for it under Keyboard.".into()),
        _ => Ok(None),
    };
    let shortcut = cx.global_mut::<Shortcut>();
    if wanted == Ok(shortcut.held) {
        shortcut.problem = None;
    } else {
        if let (Some(manager), Some(held)) = (&shortcut.manager, shortcut.held.take())
            && let Err(err) = manager.unregister(held)
        {
            tracing::warn!("couldn't give up the system-wide shortcut: {err}");
        }
        let held = wanted.and_then(|wanted| match wanted {
            Some(key) => shortcut.hold(key).map(Some),
            None => Ok(None),
        });
        (shortcut.held, shortcut.problem) = match held {
            Ok(held) => (held, None),
            Err(problem) => (None, Some(problem)),
        };
    }
    // Closing the window must leave the shortcut working.
    cx.set_quit_mode(if stays_running(cx) {
        gpui::QuitMode::Explicit
    } else {
        gpui::QuitMode::Default
    });
}

impl Shortcut {
    fn hold(&mut self, key: HotKey) -> Result<HotKey, SharedString> {
        let failed = |err: global_hotkey::Error| -> SharedString {
            tracing::warn!("couldn't take the system-wide shortcut: {err}");
            "Another app is using this shortcut. Choose a different one under Keyboard.".into()
        };
        if self.manager.is_none() {
            self.manager = Some(GlobalHotKeyManager::new().map_err(failed)?);
        }
        let manager = self.manager.as_ref().ok_or("No shortcuts here.")?;
        manager.register(key).map_err(failed)?;
        Ok(key)
    }
}

/// Whether Filex keeps running with no window open.
pub(super) fn stays_running(cx: &App) -> bool {
    cx.try_global::<Shortcut>()
        .is_some_and(|shortcut| shortcut.held.is_some())
}

/// Why the shortcut isn't working, for Settings.
pub(super) fn problem(cx: &App) -> Option<SharedString> {
    cx.try_global::<Shortcut>()?.problem.clone()
}

/// A chord as Filex writes it, as a system-wide one. It has to hold Ctrl, Alt
/// or Cmd: a plain key would stop working in every other app.
pub(super) fn hotkey(chord: &str) -> Result<HotKey, SharedString> {
    let unsupported = || SharedString::from("This shortcut can’t be used in every app.");
    let key =
        gpui::Keystroke::parse_with_os(chord, shortcuts::HOST_OS).map_err(|_| unsupported())?;
    let held = &key.modifiers;
    if !(held.control || held.alt || held.platform) {
        return Err(unsupported());
    }
    let parts: Vec<&str> = [
        (held.control, "control"),
        (held.alt, "alt"),
        (held.shift, "shift"),
        (held.platform, "super"),
    ]
    .into_iter()
    .filter_map(|(held, name)| held.then_some(name))
    .chain([key.key.as_str()])
    .collect();
    parts.join("+").parse().map_err(|_| unsupported())
}

/// Open the panel, or close the one that is open.
pub(super) fn toggle(cx: &mut App) {
    let open: Vec<_> = (cx.windows().iter())
        .filter_map(|window| window.downcast::<FindAnywhere>())
        .collect();
    if !open.is_empty() {
        for window in open {
            window
                .update(cx, |_, window, _| window.remove_window())
                .ok();
        }
        return;
    }
    fa::track(ev::FeatureUsed {
        feature: ev::Feature::FindAnywhere,
        items: None,
    });
    // ponytail: always the main display; use the pointer's once GPUI says
    // which one that is.
    let mut bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
    bounds.origin.y *= 0.6;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        // On macOS and Windows a pop-up floats over other apps without
        // bringing Filex's own window forward. X11 never gives one the
        // keyboard, so there it is a normal window.
        kind: if cfg!(target_os = "linux") {
            gpui::WindowKind::Normal
        } else {
            gpui::WindowKind::PopUp
        },
        is_resizable: false,
        is_minimizable: false,
        app_id: Some("dev.filex.app".into()),
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        let panel = cx.new(|cx| FindAnywhere::new(window, cx));
        panel.update(cx, |panel, cx| panel.load_arrivals(cx));
        if !cfg!(target_os = "macos") {
            window.activate_window();
        }
        panel
    })
    .detach_and_log_err(cx);
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Found {
    pub path: PathBuf,
    pub is_dir: bool,
    /// The folder it is in, and for a new file when it came.
    pub place: String,
}

pub(super) struct FindAnywhere {
    pub input: gpui::Entity<SearchInput>,
    _subscriptions: [gpui::Subscription; 2],
    pub found: Vec<Found>,
    /// The files that just came in, shown until something is typed.
    pub arrivals: Vec<Found>,
    pub selected: usize,
    scroll: UniformListScrollHandle,
    /// The search under way; replacing it drops the older one.
    search: Option<gpui::Task<()>>,
    client: Option<std::sync::Arc<Client>>,
    problem: Option<SharedString>,
    /// A file is on its way to another app, which ends with closing. Until
    /// then the window has to stay: the drag comes from it.
    dragging_out: bool,
}

impl FindAnywhere {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(SearchInput::new);
        input.update(cx, |input, cx| {
            input.set_propagate_empty(false);
            input.set_placeholder("Find a file", cx);
        });
        let edits = cx.subscribe(&input, |this, _, event, cx| {
            if let SearchInputEvent::Changed(text) = event {
                this.run_search(text.clone(), cx);
            }
        });
        // Clicking anywhere else puts it away, as with a menu.
        let mut was_active = false;
        let activation = cx.observe_window_activation(window, move |this, window, cx| {
            let active = window.is_window_active();
            if was_active && !active && !this.dragging_out && !cx.has_active_drag() {
                window.remove_window();
            }
            was_active |= active;
        });
        window.focus(&input.focus_handle(cx), cx);
        Self {
            input,
            _subscriptions: [edits, activation],
            found: Vec::new(),
            arrivals: Vec::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            search: None,
            client: None,
            problem: None,
            dragging_out: false,
        }
    }

    /// Fill the empty panel with what just came in: most often that is the
    /// very file wanted.
    fn load_arrivals(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async {
                    let client = Client::start()?;
                    let filed = filex::recents::default_recents_file()
                        .map(|file| filex::just_in::Filed::load(&file.with_file_name("filed.json")))
                        .unwrap_or_default();
                    let entries = filex::just_in::find(&client, &filed, &Default::default())?;
                    let now = std::time::SystemTime::now();
                    let home = std::env::home_dir();
                    let arrivals: Vec<Found> = (entries.into_iter().take(LIMIT))
                        .map(|entry| Found {
                            place: format!(
                                "{} · {}",
                                place(&entry.path, home.as_deref()),
                                format_modified(entry.modified, now)
                            ),
                            path: entry.path,
                            is_dir: false,
                        })
                        .collect();
                    anyhow::Ok((client, arrivals))
                })
                .await;
            this.update(cx, |this, cx| {
                match found {
                    Ok((client, arrivals)) => {
                        this.client = Some(std::sync::Arc::new(client));
                        this.arrivals = arrivals;
                    }
                    Err(err) => tracing::debug!("find anywhere: {err:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The rows on screen.
    pub(super) fn rows(&self, cx: &App) -> &[Found] {
        if self.input.read(cx).text().trim().is_empty() {
            &self.arrivals
        } else {
            &self.found
        }
    }

    fn run_search(&mut self, text: String, cx: &mut Context<Self>) {
        self.selected = 0;
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        self.problem = None;
        cx.notify();
        if text.trim().is_empty() {
            self.found.clear();
            self.search = None;
            return;
        }
        let known = self.client.clone();
        self.search = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            let answer = cx
                .background_executor()
                .spawn(async move {
                    let client = match known {
                        Some(client) => client,
                        None => std::sync::Arc::new(Client::start()?),
                    };
                    let found = search(&client, &text)?;
                    anyhow::Ok((client, found))
                })
                .await;
            this.update(cx, |this, cx| {
                match answer {
                    Ok((client, found)) => {
                        this.client = Some(client);
                        this.found = found;
                    }
                    Err(err) => {
                        tracing::debug!("find anywhere: {err:#}");
                        // The daemon may have restarted: connect afresh.
                        this.client = None;
                        this.found.clear();
                        this.problem = Some("Search isn’t ready yet. Try again shortly.".into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn move_selection(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.rows(cx).len();
        if count > 0 {
            self.selected = (self.selected as isize + by).rem_euclid(count as isize) as usize;
            self.scroll
                .scroll_to_item(self.selected, gpui::ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    /// Open the row's file in its app (a folder in Filex), or `reveal` it in
    /// Filex, and close.
    fn choose(&mut self, ix: usize, reveal: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Found { path, is_dir, .. }) = self.rows(cx).get(ix).cloned() else {
            return;
        };
        window.remove_window();
        if reveal || is_dir {
            let browse = if reveal {
                Browse::Select(path)
            } else {
                Browse::Open(path)
            };
            cx.defer(move |cx| app::show(browse, cx));
            return;
        }
        cx.background_executor()
            .spawn(async move {
                if let Err(err) = platform::open_with_default_app(&path) {
                    tracing::warn!("couldn't open a found file: {err}");
                }
            })
            .detach();
    }

    /// The drag has left for another app: close once it is over.
    fn close_after_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dragging_out = true;
        cx.spawn_in(window, async move |_, cx| {
            let tick = std::time::Duration::from_millis(100);
            while platform::primary_button_down() {
                cx.background_executor().timer(tick).await;
            }
            // The system still reports the drop to this window, after
            // sliding back a drag nobody took.
            cx.background_executor().timer(tick * 8).await;
            cx.update(|window, _| window.remove_window()).ok();
        })
        .detach();
    }

    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let theme = *cx.theme();
        let Found {
            path,
            is_dir,
            place,
        } = self.rows(cx).get(ix)?.clone();
        let name = leaf(&path);
        let icon = if is_dir {
            ui::icon::folder_icon(&theme, filex::settings::FolderIcon::Plain, 24.)
        } else {
            ui::icon::file_icon(&theme, &name, 24.)
        };
        let line = || div().w_full().truncate();
        let row = ui::list_row::list_row(&theme, ix, ix == self.selected)
            .h(px(ROW_HEIGHT))
            .gap_3()
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(line().text_sm().child(name.clone()))
                    .child(line().text_xs().text_color(theme.text_dim).child(place)),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    this.choose(ix, false, window, cx);
                } else {
                    this.selected = ix;
                    cx.notify();
                }
            }));
        let items = DragItems::new(vec![path], vec![is_dir], (name, is_dir), theme)?;
        let panel = cx.weak_entity();
        Some(
            row.on_drag(items, |items, position, _window, cx| {
                cx.new(|_| items.clone().at(position))
            })
            .external_drag_payload(move |items: &DragItems, window, cx| {
                panel
                    .update(cx, |panel, cx| panel.close_after_drag(window, cx))
                    .ok();
                items.external_payload()
            })
            .into_any_element(),
        )
    }
}

/// Ask the index, reading `text` as Filex's own search box does: filters and
/// everyday phrases, unless a file is really called that.
fn search(client: &Client, text: &str) -> anyhow::Result<Vec<Found>> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs() as i64;
    let parsed = filex::search::filter::parse_query(text, now);
    let expansion = filex::search::phrases::expand(&parsed.text, now);
    let (tags, filters): (Vec<Filter>, Vec<Filter>) =
        (parsed.filters.into_iter()).partition(|filter| matches!(filter, Filter::Tag(_)));
    let tags: Vec<String> = (tags.into_iter())
        .filter_map(|filter| match filter {
            Filter::Tag(name) => Some(name),
            _ => None,
        })
        .collect();
    let mut query = Query {
        text: expansion.text.clone(),
        filters: filters.iter().cloned().chain(expansion.filters()).collect(),
        allowed: (!tags.is_empty())
            .then(filex::tags::default_tags_file)
            .flatten()
            .map(|file| PlatformTags::load(file).paths_with_all_tags(&tags)),
        limit: LIMIT,
        ..Default::default()
    };
    let cancel = Default::default();
    if !expansion.is_empty() {
        search::prefer_literal(client, &mut query, (parsed.text, filters), &cancel)?;
    }
    let home = std::env::home_dir();
    let hits = client.search(query, &cancel)?.hits;
    Ok((hits.into_iter())
        .map(|hit| Found {
            place: place(&hit.path, home.as_deref()),
            path: hit.path,
            is_dir: hit.is_dir,
        })
        .collect())
}

/// The folder `path` is in, from the home folder where it can be.
fn place(path: &Path, home: Option<&Path>) -> String {
    let folder = path.parent().unwrap_or(path);
    tilde(display_path(folder), home)
}

impl Render for FindAnywhere {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let count = self.rows(cx).len();
        let typed = !self.input.read(cx).text().trim().is_empty();
        let list = uniform_list(
            "found",
            count,
            cx.processor(|this, range: Range<usize>, _window, cx| {
                range.filter_map(|ix| this.render_row(ix, cx)).collect()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1();
        let message = match &self.problem {
            Some(problem) => Some(problem.clone()),
            None if count == 0 && typed && self.search.is_some() => Some("No files found".into()),
            None => None,
        };
        let hint = |keys: String, label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(ui::kbd::keycap(&theme, keys))
                .child(label)
        };
        div()
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &MenuPrev, _, cx| this.move_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &MenuNext, _, cx| this.move_selection(1, cx)))
            .on_action(cx.listener(|this, _: &MenuConfirm, window, cx| {
                this.choose(this.selected, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RevealFound, window, cx| {
                this.choose(this.selected, true, window, cx);
            }))
            // Escape in the emptied field; with text it clears that first.
            .on_action(|_: &search_input::ClearInput, window, _| window.remove_window())
            // Where Filex starts the OS drag itself (Windows).
            .on_drag_move(cx.listener(
                |this, event: &gpui::DragMoveEvent<DragItems>, window, cx| {
                    if !platform::hands_off_drags()
                        || !platform::pointer_left_app(window, event.event.position)
                    {
                        return;
                    }
                    let paths = event.drag(cx).paths.clone();
                    this.dragging_out = true;
                    cx.stop_active_drag(window);
                    let finished = platform::start_os_drag(paths);
                    cx.spawn_in(window, async move |_, cx| {
                        finished.await.ok();
                        cx.update(|window, _| window.remove_window()).ok();
                    })
                    .detach();
                },
            ))
            .flex()
            .flex_col()
            .size_full()
            .font_family(ui::fonts::UI_FONT_FAMILY)
            .bg(theme.bg)
            .text_color(theme.text)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_3()
                    .h(px(INPUT_HEIGHT))
                    .px_5()
                    .border_b_1()
                    .border_color(theme.border)
                    .text_lg()
                    .child(ui::icon::ui_icon("icons/search.svg", theme.text_dim).size(px(20.)))
                    .child(div().flex_1().min_w_0().child(self.input.clone())),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .px_2()
                    .pt_2()
                    .children((!typed && count > 0).then(|| {
                        div()
                            .px_3()
                            .pb_1()
                            .text_xs()
                            .text_color(theme.text_dim)
                            .child(filex::just_in::LABEL)
                    }))
                    .child(match message {
                        Some(message) => ui::pane::empty_state(&theme, message),
                        None => list.into_any_element(),
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_4()
                    .h(px(FOOTER_HEIGHT))
                    .px_5()
                    .border_t_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.text_dim)
                    .child(hint(shortcuts::label("enter"), "Open"))
                    .child(hint(shortcuts::label(REVEAL_KEY), "Show in Filex"))
                    .children((!cfg!(target_os = "linux")).then_some("Drag a file into any app")),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_wide_shortcut_needs_a_modifier() {
        for spec in shortcuts::catalog() {
            if spec.id == SHORTCUT {
                assert!(hotkey(spec.default).is_ok(), "{}", spec.default);
            }
        }
        for chord in ["ctrl-alt-f", "alt-shift-space", "ctrl-shift-up", "ctrl-1"] {
            assert!(hotkey(chord).is_ok(), "{chord}");
        }
        assert_eq!(hotkey("ctrl-shift-f").ok(), "control+shift+F".parse().ok());
        for chord in ["f", "shift-f", "space", "nonsense-x"] {
            assert!(hotkey(chord).is_err(), "{chord}");
        }
    }
}

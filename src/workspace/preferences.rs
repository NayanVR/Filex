//! Categorized preferences, their setting widgets, and an in-place shortcut recorder.
use super::*;
use filex::settings::Settings;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum SettingsSection {
    #[default]
    Appearance,
    Browsing,
    Search,
    Keyboard,
    Integration,
    Privacy,
    About,
}
impl SettingsSection {
    const ALL: [Self; 7] = [
        Self::Appearance,
        Self::Browsing,
        Self::Search,
        Self::Keyboard,
        Self::Integration,
        Self::Privacy,
        Self::About,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Browsing => "Files & folders",
            Self::Search => "Search",
            Self::Keyboard => "Keyboard",
            Self::Integration => "Integration",
            Self::Privacy => "Privacy",
            Self::About => "About",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Self::Appearance => "icons/palette.svg",
            Self::Browsing => "icons/folder.svg",
            Self::Search => "icons/search.svg",
            Self::Keyboard => "icons/keyboard.svg",
            Self::Integration => "icons/app-window.svg",
            Self::Privacy => "icons/shield.svg",
            Self::About => "icons/info.svg",
        }
    }
    fn description(self) -> &'static str {
        match self {
            Self::Appearance => "Theme, accent color, density and transparency.",
            Self::Browsing => "Choose how your files are displayed and handled.",
            Self::Search => "Choose which folders search covers, and what it skips inside them.",
            Self::Keyboard => "Click a shortcut, then press your preferred combination.",
            Self::Integration => "Let your system open folders and file dialogs in filex.",
            Self::Privacy => "Choose what you share with filex.",
            Self::About => "Your version of filex, and the welcome tour.",
        }
    }
    fn contains(self, id: &str) -> bool {
        match self {
            Self::Browsing => matches!(
                id,
                "show-hidden" | "confirm-delete" | "dirs-first" | "thumbnails"
            ),
            Self::Search => matches!(id, "index-system-files" | "exclude-dev-folders"),
            Self::Privacy => id == "share-diagnostics",
            Self::Appearance => id == "transparency",
            _ => false,
        }
    }
}
/// One plain on/off row of the settings modal: element id, label,
/// explanation, how to read the value, how to flip it, and anything to do
/// afterwards. A table rather than six near-identical `.child(...)` blocks
/// — adding a boolean setting is now one entry.
type SettingToggle = (
    &'static str,
    &'static str,
    &'static str,
    fn(&Settings) -> bool,
    fn(&mut Settings),
    fn(&Workspace, &mut Context<Workspace>),
);

/// Why an external drive never shows up under a whole-disk location — the
/// one exclusion with no setting (`ingest::platform::OTHER_VOLUME_DIRS`).
#[cfg(target_os = "macos")]
const OTHER_VOLUMES_NOTE: Option<&str> = Some(
    "Other drives and network volumes are always skipped. Add one under Included to search it.",
);
#[cfg(not(target_os = "macos"))]
const OTHER_VOLUMES_NOTE: Option<&str> = None;

/// Nothing to do after flipping — the case for every toggle but one.
fn no_follow_up(_: &Workspace, _: &mut Context<Workspace>) {}

const SETTING_TOGGLES: &[SettingToggle] = &[
    (
        "show-hidden",
        "Show hidden files",
        "Dotfiles and OS-hidden entries in the browse list",
        |s| s.show_hidden_files,
        |s| s.show_hidden_files = !s.show_hidden_files,
        no_follow_up,
    ),
    // Worded as exclusions: they sit under "Excluded", where on = skipped.
    (
        "index-system-files",
        "Skip system folders",
        "Operating system and program folders. Including them uses more memory.",
        |s| !s.index_system_files,
        |s| s.index_system_files = !s.index_system_files,
        no_follow_up,
    ),
    (
        "exclude-dev-folders",
        "Skip developer folders",
        "Folders with the names below, at any depth.",
        |s| s.exclude_dev_folders,
        |s| s.exclude_dev_folders = !s.exclude_dev_folders,
        no_follow_up,
    ),
    (
        "confirm-delete",
        "Confirm before deleting",
        "Ask before moving items to the Recycle Bin or Trash. Permanent deletes always ask.",
        |s| s.confirm_delete,
        |s| s.confirm_delete = !s.confirm_delete,
        no_follow_up,
    ),
    (
        "dirs-first",
        "Folders first",
        "Group folders above files whatever the sort order",
        |s| s.sort.directories_first,
        |s| s.sort.directories_first = !s.sort.directories_first,
        no_follow_up,
    ),
    (
        "transparency",
        "Transparency effects",
        "Frosted-glass menus and tooltips. Turn off for solid surfaces.",
        |s| s.transparency_effects,
        |s| s.transparency_effects = !s.transparency_effects,
        no_follow_up,
    ),
    (
        "thumbnails",
        "Image thumbnails",
        "Show image previews in list and grid views",
        |s| s.thumbnails_enabled,
        |s| s.thumbnails_enabled = !s.thumbnails_enabled,
        no_follow_up,
    ),
    (
        "share-diagnostics",
        "Share anonymous usage data",
        "Which features are used, how fast they are, and scrubbed crash reports. Never \
         file names, paths, searches or tags.",
        |s| s.share_diagnostics,
        |s| s.share_diagnostics = !s.share_diagnostics,
        // Consent is applied by the settings subscription
        // (`analytics_settings_changed`), whichever control changed it.
        no_follow_up,
    ),
];

impl Workspace {
    pub(super) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = !self.settings_open;
        if self.settings_open {
            fa::track(ev::FeatureUsed {
                feature: ev::Feature::SettingsOpened,
                items: None,
            });
        }
        self.settings_scroll.reset();
        self.recording_shortcut = None;
        self.shortcut_error = None;
        let handle = if self.settings_open {
            &self.settings_focus
        } else {
            &self.focus_handle
        };
        window.focus(handle, cx);
        cx.notify();
    }

    pub(super) fn open_keyboard_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = true;
        self.settings_section = SettingsSection::Keyboard;
        self.settings_scroll.reset();
        self.recording_shortcut = None;
        self.shortcut_error = None;
        window.focus(&self.settings_focus, cx);
        cx.notify();
    }

    fn handle_settings_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stroke = &event.keystroke;
        if let Some(id) = self.recording_shortcut {
            cx.stop_propagation();
            if stroke.key == "escape" {
                self.recording_shortcut = None;
                self.shortcut_error = None;
            } else if !stroke.modifiers.modified()
                && matches!(stroke.key.as_str(), "backspace" | "delete")
            {
                self.settings.update(cx, |store, cx| {
                    store.update(cx, |s| {
                        s.keyboard_shortcuts.insert(id.into(), String::new());
                    })
                });
                self.recording_shortcut = None;
                self.shortcut_error = None;
            } else {
                match shortcuts::validate(
                    id,
                    &stroke.unparse(shortcuts::HOST_OS),
                    &self.settings.read(cx).settings().keyboard_shortcuts,
                ) {
                    Ok(chord) => {
                        self.settings.update(cx, |store, cx| {
                            store.update(cx, |s| {
                                s.keyboard_shortcuts.insert(id.into(), chord);
                            })
                        });
                        self.recording_shortcut = None;
                        self.shortcut_error = None;
                    }
                    Err(error) => self.shortcut_error = Some(error.into()),
                }
            }
            cx.notify();
            return;
        }
        if stroke.key == "escape" {
            cx.stop_propagation();
            self.toggle_settings(window, cx);
        }
    }

    fn reset_shortcut(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let overrides = &self.settings.read(cx).settings().keyboard_shortcuts;
        let Some(spec) = shortcuts::catalog().into_iter().find(|s| s.id == id) else {
            return;
        };
        for key in std::iter::once(spec.default).chain(spec.aliases.iter().copied()) {
            if let Err(error) = shortcuts::validate(id, key, overrides) {
                self.shortcut_error = Some(error.into());
                cx.notify();
                return;
            }
        }
        self.recording_shortcut = None;
        self.shortcut_error = None;
        self.settings.update(cx, |store, cx| {
            store.update(cx, |s| {
                s.keyboard_shortcuts.remove(id);
            })
        });
    }

    pub(super) fn render_settings_modal(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.settings_open {
            return None;
        }
        let theme = *cx.theme();
        let section = self.settings_section;
        let settings = self.settings.read(cx).settings().clone();
        let close =
            ui::top_bar::toolbar_button(&theme, "settings-close", "icons/x.svg", theme.text_dim)
                .tooltip(ui::tooltip::shortcut_tooltip(
                    "Close settings",
                    "Esc",
                    theme,
                ))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)));
        let nav = ui::settings_pane::navigation(&theme).children(
            SettingsSection::ALL.into_iter().map(|item| {
                ui::settings_pane::navigation_item(
                    &theme,
                    item.label(),
                    item.icon(),
                    item == section,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.settings_section = item;
                    if item == SettingsSection::Integration {
                        // The OS may have changed under us (installer,
                        // another app taking over folders): re-read.
                        this.refresh_integration_status(cx);
                    }
                    this.settings_scroll.reset();
                    this.recording_shortcut = None;
                    this.shortcut_error = None;
                    window.focus(&this.settings_focus, cx);
                    cx.notify();
                }))
            }),
        );
        let mut page = ui::settings_pane::page(section.label())
            .track_scroll(&self.settings_scroll.handle)
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                if this.settings_scroll.wheel(event, window.line_height()) {
                    cx.notify();
                }
            }))
            .child(ui::settings_pane::page_heading(
                &theme,
                section.label(),
                section.description(),
            ));
        if section == SettingsSection::Appearance {
            page = page
                .child(
                    ui::settings_pane::group(&theme)
                        .child(ui::settings_pane::choice_row(
                            &theme,
                            "Theme",
                            "Use your device’s appearance or choose a theme",
                            self.render_theme_selector(&theme, settings.theme, cx),
                        ))
                        .child(ui::settings_pane::choice_row(
                            &theme,
                            "Accent color",
                            "Color for folders, selections, and controls",
                            self.render_accent_picker(&theme, settings.accent, cx),
                        ))
                        .child(ui::settings_pane::choice_row(
                            &theme,
                            "Density",
                            "Give files more room or fit more on screen",
                            self.render_density_selector(&theme, settings.density, cx),
                        )),
                )
                .child(self.render_toggles(&theme, &settings, section, cx));
        } else if section == SettingsSection::About {
            page = page.child(self.render_about(&theme, cx));
        } else if section == SettingsSection::Keyboard {
            page = page.child(self.render_keyboard_preferences(&theme, window, cx));
        } else if section == SettingsSection::Integration {
            page = page.child(self.render_integration(&theme, cx));
        } else if section == SettingsSection::Search {
            page = page
                .child(self.render_search_locations(&theme, cx))
                .child(self.render_search_exclusions(&theme, &settings, cx));
        } else {
            page = page.child(self.render_toggles(&theme, &settings, section, cx));
        }
        let card = ui::settings_pane::settings_card(&theme, "settings-panel")
            .h((window.viewport_size().height - px(64.)).min(px(650.)))
            .track_focus(&self.settings_focus)
            .key_context("Settings")
            .capture_key_down(cx.listener(Self::handle_settings_key))
            // Don't stop propagation here: gpui-ce treats a stopped key as
            // handled, and on Windows a handled key never becomes typed
            // text, so every field in Settings went dead. The workspace's
            // own key handler ignores keys while Settings is open instead.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                // Enter bubbles up from the focused add field (FIL-28).
                if event.keystroke.key == "enter"
                    && this
                        .excluded_folder_input
                        .focus_handle(cx)
                        .is_focused(window)
                {
                    this.add_excluded_folder(cx);
                }
            }))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(ui::settings_pane::shell_header(&theme, "Settings", close))
            .child(div().flex().flex_1().min_h_0().child(nav).child(page));
        Some(ui::modal::present(
            "settings-backdrop-in",
            ui::modal::backdrop(&theme, "settings-backdrop")
                .on_click(cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)))
                .child(card),
        ))
    }

    /// "About": the running version and the welcome-tour replay.
    fn render_about(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        ui::settings_pane::group(theme)
            .child(ui::settings_pane::action_row(
                theme,
                "Version",
                "The filex release you are running",
                div()
                    .text_sm()
                    .text_color(theme.text_dim)
                    .child(env!("CARGO_PKG_VERSION")),
            ))
            .child(ui::settings_pane::action_row(
                theme,
                "Welcome tour",
                "Replay the first-run welcome and import pinned folders",
                ui::button::button(
                    theme,
                    "replay-welcome",
                    "Replay",
                    ui::button::Variant::Secondary,
                    ui::button::Size::Small,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.start_onboarding(cx);
                    window.focus(&this.focus_handle, cx);
                })),
            ))
            .child(ui::settings_pane::action_row(
                theme,
                "Feedback",
                "Report a problem or suggest something",
                ui::button::button(
                    theme,
                    "send-feedback",
                    "Send Feedback…",
                    ui::button::Variant::Secondary,
                    ui::button::Size::Small,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    // The dialog replaces Settings rather than stacking on it.
                    this.toggle_settings(window, cx);
                    this.open_feedback(window, cx);
                })),
            ))
    }

    /// The section's plain on/off settings, as one group.
    fn render_toggles(
        &self,
        theme: &Theme,
        settings: &Settings,
        section: SettingsSection,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut group = ui::settings_pane::group(theme);
        for &(id, label, description, read, toggle, follow_up) in
            SETTING_TOGGLES.iter().filter(|s| section.contains(s.0))
        {
            group = group.child(
                ui::settings_pane::toggle_row(theme, id, label, description, read(settings))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings
                            .update(cx, |store, cx| store.update(cx, toggle));
                        follow_up(this, cx);
                    })),
            );
        }
        group
    }

    /// "Excluded": what search skips *inside* the included folders — the
    /// system and developer-folder toggles, then the editable name list.
    fn render_search_exclusions(
        &self,
        theme: &Theme,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        ui::settings_pane::section(
            theme,
            "Excluded",
            "Skipped inside the included folders. The index rebuilds itself after a change.",
        )
        .child(self.render_toggles(theme, settings, SettingsSection::Search, cx))
        .child(self.render_excluded_folders(theme, settings, cx))
        .children(OTHER_VOLUMES_NOTE.map(|note| ui::settings_pane::note(theme, note)))
    }

    /// Add the add-field's text to the exclude list, clearing the field on
    /// success. An invalid or duplicate name stays put to be corrected.
    fn add_excluded_folder(&mut self, cx: &mut Context<Self>) {
        let text = self.excluded_folder_input.read(cx).text().to_owned();
        let mut added = false;
        self.settings.update(cx, |store, cx| {
            store.update(cx, |s| added = s.add_excluded_folder(&text))
        });
        if added {
            self.excluded_folder_input
                .update(cx, |input, cx| input.set_text("", cx));
        }
    }

    /// The editable exclude list under the "Exclude developer folders"
    /// toggle: one removable chip per name, an add field, and a reset.
    /// Editable while the toggle is off, so it can be prepared first.
    fn render_excluded_folders(
        &self,
        theme: &Theme,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut chips = div().flex().flex_wrap().gap_1p5();
        let mut names = settings.excluded_folder_names.clone();
        names.sort_by_key(|n| n.to_lowercase());
        for (ix, name) in names.into_iter().enumerate() {
            chips = chips.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .child(name.clone())
                    .child(
                        ui::top_bar::toolbar_button(
                            theme,
                            ("excluded-folder-remove", ix),
                            "icons/x.svg",
                            theme.text_dim,
                        )
                        .size(px(22.))
                        .tooltip(ui::tooltip::text_tooltip(format!("Remove {name}"), *theme))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.update(cx, |store, cx| {
                                store.update(cx, |s| s.excluded_folder_names.retain(|n| *n != name))
                            });
                        })),
                    ),
            );
        }
        let add_box = div()
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .px_2()
            .h(px(34.))
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.bg)
            .text_sm()
            .text_color(theme.text)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.excluded_folder_input.clone()),
            );
        let add = ui::modal::button(
            theme,
            "excluded-folder-add",
            "Add",
            ui::button::Variant::Primary,
        )
        .on_click(cx.listener(|this, _, _, cx| this.add_excluded_folder(cx)));
        let reset = ui::modal::button(
            theme,
            "excluded-folder-reset",
            "Reset to defaults",
            ui::button::Variant::Secondary,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.settings.update(cx, |store, cx| {
                store.update(cx, |s| {
                    s.excluded_folder_names = Settings::default().excluded_folder_names
                })
            });
        }));
        ui::settings_pane::group(theme).child(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .p_2()
                .child(ui::settings_pane::note(
                    theme,
                    "Developer folder names. Exact names only, no paths or wildcards.",
                ))
                .child(chips)
                .child(div().flex().gap_2().child(add_box).child(add).child(reset)),
        )
    }

    fn render_keyboard_preferences(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let overrides = &self.settings.read(cx).settings().keyboard_shortcuts;
        let query = self.shortcut_search.read(cx).text().trim().to_owned();
        let search_focused = self.shortcut_search.focus_handle(cx).is_focused(window);
        let mut content = div().flex().flex_col().gap_4();
        content = content.child(
            ui::top_bar::field(theme, search_focused, false)
                .child(ui::icon::ui_icon("icons/search.svg", theme.text_dim).size(px(14.)))
                .child(div().flex_1().min_w_0().child(self.shortcut_search.clone())),
        );
        content = content.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(ui::settings_pane::note(
                    theme,
                    "Changes save automatically. Text editing keeps standard system shortcuts.",
                ))
                .child(
                    ui::modal::button(
                        theme,
                        "reset-shortcuts",
                        "Reset all",
                        ui::button::Variant::Secondary,
                    )
                    .flex_none()
                    .text_xs()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.recording_shortcut = None;
                        this.shortcut_error = None;
                        this.settings.update(cx, |store, cx| {
                            store.update(cx, |s| s.keyboard_shortcuts.clear())
                        });
                    })),
                ),
        );
        if let Some(error) = &self.shortcut_error {
            content = content.child(
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(theme.panel)
                    .text_sm()
                    .text_color(theme.warn)
                    .child(error.clone()),
            );
        }
        if self.recording_shortcut.is_some() {
            content = content.child(ui::settings_pane::note(
                theme,
                "Press a combination. Backspace clears it; Escape cancels.",
            ));
        }
        let mut shown = 0;
        for group_name in ["Navigation", "Selection & files", "View", "Tabs & window"] {
            let mut group = ui::settings_pane::group(theme);
            let specs: Vec<_> = shortcuts::catalog()
                .into_iter()
                .filter(|s| s.group == group_name)
                .filter(|s| shortcuts::matches_search(s, overrides, &query))
                .collect();
            if specs.is_empty() {
                continue;
            }
            shown += specs.len();
            for spec in specs {
                let id = spec.id;
                let recording = self.recording_shortcut == Some(id);
                let keys = shortcuts::active_keys(&spec, overrides);
                let key_label = if recording {
                    "Press keys…".to_owned()
                } else {
                    keys.first()
                        .map(|k| shortcuts::label(k))
                        .unwrap_or_else(|| "Unassigned".into())
                };
                let alternatives = keys
                    .iter()
                    .skip(1)
                    .map(|k| shortcuts::label(k))
                    .collect::<Vec<_>>()
                    .join(" · ");
                // The key chip ends at the card's edge, like the Reset all
                // button above; a changed shortcut's reset sits before it.
                let row = ui::settings_pane::shortcut_row(theme, spec.label, alternatives)
                    .children(overrides.contains_key(id).then(|| {
                        ui::top_bar::toolbar_button(
                            theme,
                            SharedString::from(format!("reset-{id}")),
                            "icons/refresh-cw.svg",
                            theme.text_dim,
                        )
                        .tooltip(ui::tooltip::text_tooltip(
                            "Restore default shortcut",
                            *theme,
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| this.reset_shortcut(id, cx)))
                    }))
                    .child(
                        ui::settings_pane::shortcut_button(theme, id, key_label, recording)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.recording_shortcut = Some(id);
                                this.shortcut_error = None;
                                window.focus(&this.settings_focus, cx);
                                cx.notify();
                            })),
                    );
                group = group.child(row);
            }
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_dim)
                            .child(group_name),
                    )
                    .child(group),
            );
        }
        if shown == 0 {
            content = content.child(ui::settings_pane::note(
                theme,
                format!(
                    "No shortcuts match “{query}”. Try an action like “rename” or a key like “F2”."
                ),
            ));
        }
        content
    }
}

impl Workspace {
    /// Settings live in a centred modal over the browse view (rather
    /// than replacing it): a dimmed backdrop closes on an outside click,
    /// Escape closes it too (see the ClearInput handler). `None` while
    /// closed.
    /// The three-way light/dark/system segmented control for the
    /// Appearance setting. Each segment writes the chosen mode straight
    /// to the store; the Changed event re-resolves and reinstalls the
    /// theme, restyling the whole app live.
    pub(super) fn render_theme_selector(
        &self,
        theme: &Theme,
        current: ThemeMode,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.segmented_setting(
            theme,
            current,
            &[
                ("theme-system", "System", ThemeMode::System),
                ("theme-light", "Light", ThemeMode::Light),
                ("theme-dark", "Dark", ThemeMode::Dark),
                ("theme-oled", "OLED", ThemeMode::Oled),
            ],
            |s, mode| s.theme = mode,
            cx,
        )
    }

    /// A segmented control bound to an enum setting: one segment per
    /// option, the current one filled, each writing straight to the store.
    /// Shared by the Appearance and Density rows.
    fn segmented_setting<T: PartialEq + Copy + 'static>(
        &self,
        theme: &Theme,
        current: T,
        options: &[(&'static str, &'static str, T)],
        set: fn(&mut Settings, T),
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut row = ui::settings_pane::segmented(theme);
        for &(id, label, value) in options {
            row = row.child(
                ui::settings_pane::segment(theme, id, label, current == value).on_click(
                    cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.settings
                            .update(cx, |store, cx| store.update(cx, |s| set(s, value)));
                    }),
                ),
            );
        }
        row.into_any_element()
    }

    /// The Comfortable/Compact list-density control.
    pub(super) fn render_density_selector(
        &self,
        theme: &Theme,
        current: Density,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.segmented_setting(
            theme,
            current,
            &[
                ("density-comfortable", "Comfortable", Density::Comfortable),
                ("density-compact", "Compact", Density::Compact),
            ],
            |s, density| s.density = density,
            cx,
        )
    }

    /// The accent-color swatch row: `Default` (the palette's own accent)
    /// followed by the presets. Clicking one writes it to the store; the
    /// Changed event re-resolves the theme and recolors the app live.
    pub(super) fn render_accent_picker(
        &self,
        theme: &Theme,
        current: AccentColor,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let swatch = |ix: usize, accent: AccentColor, color: gpui::Rgba| {
            ui::settings_pane::swatch(theme, ("accent", ix), color, current == accent).on_click(
                cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    this.settings.update(cx, |store, cx| {
                        store.update(cx, |s| s.accent = accent);
                    });
                }),
            )
        };
        // The Default swatch shows the palette's *own* accent (resolved
        // without any override), so it stays a stable target even while a
        // custom color is active.
        let base = self.settings.read(cx).settings().theme;
        let base_accent = Theme::resolve(base, self.appearance, AccentColor::Default).accent;
        let mut row =
            ui::settings_pane::swatch_row().child(swatch(0, AccentColor::Default, base_accent));
        for (ix, accent) in ui::theme::ACCENT_PRESETS.into_iter().enumerate() {
            let color = ui::theme::accent_rgb(accent).expect("presets are not Default");
            row = row.child(swatch(ix + 1, accent, color));
        }
        // The free hex field: typing a valid `#RRGGBB` sets a Custom
        // accent (see the accent_hex subscription). Its border lights when
        // a custom color is the active one.
        let custom_active = matches!(current, AccentColor::Custom(_));
        let hex_box = div()
            .flex()
            .items_center()
            .w(px(84.))
            .px_1p5()
            .py(px(2.))
            .rounded_md()
            .border_1()
            .border_color(if custom_active {
                theme.accent
            } else {
                theme.border
            })
            .bg(theme.bg)
            .text_xs()
            .text_color(theme.text)
            .child(div().flex_1().min_w_0().child(self.accent_hex.clone()));
        row.child(hex_box).into_any_element()
    }

    fn render_search_locations(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut group = ui::settings_pane::group(theme);
        for (ix, slot) in self.roots.iter().enumerate() {
            let status: SharedString = match &slot.state {
                IndexState::Building => "Indexing…".into(),
                IndexState::Ready => "Ready".into(),
                IndexState::Failed(err) => err.clone(),
            };
            let path = slot.path.clone();
            group = group.child(ui::settings_pane::action_row(
                theme,
                slot.label.clone(),
                format!("{} · {status}", display_path(&slot.path)),
                ui::modal::button(
                    theme,
                    ("remove-root", ix),
                    "Remove",
                    ui::button::Variant::Secondary,
                )
                .flex_none()
                .text_xs()
                .on_click(cx.listener(move |this, _, _, cx| this.remove_root(&path, cx))),
            ));
        }
        group = group.child(ui::settings_pane::action_row(
            theme,
            "Add current folder",
            display_path(&self.cwd),
            ui::modal::button(theme, "add-root", "Add", ui::button::Variant::Secondary)
                .flex_none()
                .text_xs()
                .on_click(cx.listener(|this, _, _, cx| this.add_current_folder(cx))),
        ));
        ui::settings_pane::section(
            theme,
            "Included",
            "Folders search covers, with everything inside them.",
        )
        .child(group)
        .child(ui::settings_pane::note(
            theme,
            "You can also right-click a folder and choose “Index This Folder”.",
        ))
    }
}

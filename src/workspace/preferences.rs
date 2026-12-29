//! Categorized preferences, their setting widgets, and an in-place shortcut recorder.
use super::*;
use filex::settings::Settings;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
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
    pub(super) const ALL: [Self; 7] = [
        Self::Appearance,
        Self::Browsing,
        Self::Search,
        Self::Keyboard,
        Self::Integration,
        Self::Privacy,
        Self::About,
    ];
    pub(super) fn label(self) -> &'static str {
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
    /// Whether the page has anything on it here: an empty page only
    /// disappoints.
    pub(super) fn available(self) -> bool {
        let support = filex::shell_integration::support();
        self != Self::Integration
            || anywhere::supported()
            || support.default_explorer
            || support.dialogs
            || support.win_e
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
        "Files whose name starts with a dot, and files the system hides.",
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
        "Keep folders above files, whatever the sort order.",
        |s| s.sort.directories_first,
        |s| s.sort.directories_first = !s.sort.directories_first,
        no_follow_up,
    ),
    (
        "transparency",
        "Transparency effects",
        "Let menus and tooltips show a hint of what is behind them.",
        |s| s.transparency_effects,
        |s| s.transparency_effects = !s.transparency_effects,
        no_follow_up,
    ),
    (
        "thumbnails",
        "Image thumbnails",
        "Show a small preview of each picture instead of an icon.",
        |s| s.thumbnails_enabled,
        |s| s.thumbnails_enabled = !s.thumbnails_enabled,
        no_follow_up,
    ),
    (
        "share-diagnostics",
        "Share anonymous usage data",
        "Helps find crashes and slow spots.",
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
            SettingsSection::ALL
                .into_iter()
                .filter(|item| item.available())
                .map(|item| {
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
        let body = match section {
            SettingsSection::Appearance => self.render_appearance(&theme, &settings, cx),
            SettingsSection::Browsing => {
                div().child(self.render_toggles(&theme, &settings, section, cx))
            }
            SettingsSection::Search => div()
                .child(self.render_search_locations(&theme, cx))
                .child(self.render_search_exclusions(&theme, &settings, window, cx)),
            SettingsSection::Keyboard => self.render_keyboard_preferences(&theme, window, cx),
            SettingsSection::Integration => div().child(self.render_integration(&theme, cx)),
            SettingsSection::Privacy => self.render_privacy(&theme, &settings, cx),
            SettingsSection::About => self.render_about(&theme, cx),
        };
        let page = ui::settings_pane::page(section.label(), body)
            .track_scroll(&self.settings_scroll.handle)
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                if this.settings_scroll.wheel(event, window.line_height()) {
                    cx.notify();
                }
            }));
        let card = ui::settings_pane::settings_card(&theme, "settings-panel")
            .h((window.viewport_size().height - px(64.)).min(px(560.)))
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
            .child(nav)
            .child(ui::settings_pane::content(
                &theme,
                section.label(),
                close,
                page,
            ));
        Some(ui::modal::present(
            "settings-backdrop-in",
            ui::modal::backdrop(&theme, "settings-backdrop")
                .on_click(cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)))
                .child(card),
        ))
    }

    /// "Appearance": the theme pictures, then everything that tunes them.
    fn render_appearance(
        &self,
        theme: &Theme,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut rows = vec![
            ui::settings_pane::action_row(
                theme,
                "Accent color",
                "",
                self.render_accent_picker(theme, settings.accent, cx),
            )
            .into_any_element(),
            ui::settings_pane::action_row(
                theme,
                "Density",
                "How much fits in a file list.",
                self.render_density_selector(theme, settings.density, cx),
            )
            .into_any_element(),
        ];
        rows.extend(self.toggle_rows(theme, settings, SettingsSection::Appearance, cx));
        div()
            .child(
                ui::settings_pane::section(theme, "Theme", "")
                    .child(self.render_theme_picker(theme, settings, cx)),
            )
            .child(ui::settings_pane::group(theme, rows))
    }

    /// "Privacy": the one switch, and what it does and doesn't send. The
    /// lists restate docs/design-telemetry.md; keep them in step.
    fn render_privacy(
        &self,
        theme: &Theme,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .child(self.render_toggles(theme, settings, SettingsSection::Privacy, cx))
            .child(
                div()
                    .flex()
                    .gap_6()
                    .px_4()
                    .child(ui::settings_pane::fact_list(
                        theme,
                        "Shared when on",
                        "icons/check.svg",
                        theme.success,
                        &[
                            "Which features are used",
                            "How fast they are",
                            "Crash reports, with private details removed",
                        ],
                    ))
                    .child(ui::settings_pane::fact_list(
                        theme,
                        "Never shared",
                        "icons/x.svg",
                        theme.text_dim,
                        &["File and folder names", "Paths", "Searches", "Tags"],
                    )),
            )
    }

    /// "About": the logo and running version, the welcome-tour replay and
    /// feedback.
    fn render_about(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let button = |id: &'static str, label: &'static str| {
            ui::button::button(
                theme,
                id,
                label,
                ui::button::Variant::Secondary,
                ui::button::Size::Regular,
            )
        };
        let replay = button("replay-welcome", "Replay").on_click(cx.listener(
            |this, _: &ClickEvent, window, cx| {
                this.start_onboarding(cx);
                window.focus(&this.focus_handle, cx);
            },
        ));
        let feedback = button("send-feedback", "Send Feedback…").on_click(cx.listener(
            |this, _: &ClickEvent, window, cx| {
                // The dialog replaces Settings rather than stacking on it.
                this.toggle_settings(window, cx);
                this.open_feedback(window, cx);
            },
        ));
        div()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .py_6()
                    .child(ui::icon::app_icon(theme, 72.))
                    .child(
                        div()
                            .mt_3()
                            .text_xl()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Filex"),
                    )
                    .child(ui::settings_pane::note(
                        theme,
                        concat!("Version ", env!("CARGO_PKG_VERSION")),
                    )),
            )
            .child(ui::settings_pane::group(
                theme,
                [
                    ui::settings_pane::action_row(
                        theme,
                        "Welcome tour",
                        "See the introduction again and import pinned folders.",
                        replay,
                    )
                    .into_any_element(),
                    ui::settings_pane::action_row(
                        theme,
                        "Feedback",
                        "Report a problem or suggest something.",
                        feedback,
                    )
                    .into_any_element(),
                ],
            ))
    }

    /// The section's plain on/off settings, as rows for a group.
    fn toggle_rows(
        &self,
        theme: &Theme,
        settings: &Settings,
        section: SettingsSection,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        SETTING_TOGGLES
            .iter()
            .filter(|s| section.contains(s.0))
            .map(|&(id, label, description, read, toggle, follow_up)| {
                ui::settings_pane::toggle_row(theme, id, label, description, read(settings))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings
                            .update(cx, |store, cx| store.update(cx, toggle));
                        follow_up(this, cx);
                    }))
                    .into_any_element()
            })
            .collect()
    }

    /// [`Self::toggle_rows`] as a group of their own.
    fn render_toggles(
        &self,
        theme: &Theme,
        settings: &Settings,
        section: SettingsSection,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        ui::settings_pane::group(theme, self.toggle_rows(theme, settings, section, cx))
    }

    /// "Excluded": what search skips *inside* the included folders — the
    /// system and developer-folder toggles, then the editable name list.
    fn render_search_exclusions(
        &self,
        theme: &Theme,
        settings: &Settings,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut rows = self.toggle_rows(theme, settings, SettingsSection::Search, cx);
        rows.push(
            self.render_excluded_folders(theme, settings, window, cx)
                .into_any_element(),
        );
        ui::settings_pane::section(
            theme,
            "Excluded",
            "Skipped inside the included folders. The index rebuilds itself after a change.",
        )
        .child(ui::settings_pane::group(theme, rows))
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
        window: &Window,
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
                    .h(px(26.))
                    .pl_2()
                    .pr(px(3.))
                    .rounded_md()
                    .bg(theme.control)
                    .text_xs()
                    .child(name.clone())
                    .child(
                        ui::button::icon_button(
                            theme,
                            ("excluded-folder-remove", ix),
                            "icons/x.svg",
                            theme.text_dim,
                            ui::button::IconSize::Small,
                        )
                        .tooltip(ui::tooltip::text_tooltip(format!("Remove {name}"), *theme))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.update(cx, |store, cx| {
                                store.update(cx, |s| s.excluded_folder_names.retain(|n| *n != name))
                            });
                        })),
                    ),
            );
        }
        let focused = self
            .excluded_folder_input
            .focus_handle(cx)
            .is_focused(window);
        let add_box = ui::top_bar::field(theme, focused, false)
            .flex_1()
            .min_w_0()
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
            ui::button::Variant::Secondary,
        )
        .on_click(cx.listener(|this, _, _, cx| this.add_excluded_folder(cx)));
        let changed = settings.excluded_folder_names != Settings::default().excluded_folder_names;
        let reset = ui::modal::button(
            theme,
            "excluded-folder-reset",
            "Reset to defaults",
            ui::button::Variant::Subtle,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.settings.update(cx, |store, cx| {
                store.update(cx, |s| {
                    s.excluded_folder_names = Settings::default().excluded_folder_names
                })
            });
        }));
        div().child(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .child(ui::settings_pane::note(
                    theme,
                    "Exact names only, no paths or wildcards.",
                ))
                .child(chips)
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(add_box)
                        .child(add)
                        .children(changed.then_some(reset)),
                ),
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
        let reset_all = ui::modal::button(
            theme,
            "reset-shortcuts",
            "Reset all",
            ui::button::Variant::Secondary,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.recording_shortcut = None;
            this.shortcut_error = None;
            this.settings.update(cx, |store, cx| {
                store.update(cx, |s| s.keyboard_shortcuts.clear())
            });
        }));
        // One line that says what to do now, so recording a shortcut never
        // pushes the list down under the pointer.
        let hint = match &self.shortcut_error {
            Some(error) => ui::settings_pane::note(theme, error.clone()).text_color(theme.warn),
            None if self.recording_shortcut.is_some() => ui::settings_pane::note(
                theme,
                "Press a combination. Backspace clears it; Escape cancels.",
            )
            .text_color(theme.accent),
            None => ui::settings_pane::note(
                theme,
                "Click a shortcut, then press the new keys. Text editing keeps the standard \
                 system shortcuts.",
            ),
        };
        let mut content = div().child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            ui::top_bar::field(theme, search_focused, false)
                                .flex_1()
                                .min_w_0()
                                .child(
                                    ui::icon::ui_icon("icons/search.svg", theme.text_dim)
                                        .size(px(14.)),
                                )
                                .child(
                                    div().flex_1().min_w_0().child(self.shortcut_search.clone()),
                                ),
                        )
                        .children((!overrides.is_empty()).then_some(reset_all)),
                )
                .child(hint),
        );
        let mut shown = 0;
        for group_name in ["Navigation", "Selection & files", "View", "Tabs & window"] {
            let mut rows = Vec::new();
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
                rows.push(row.into_any_element());
            }
            content = content.child(
                ui::settings_pane::section(theme, group_name, "")
                    .child(ui::settings_pane::group(theme, rows)),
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
    /// The Appearance theme choice, as a picture of each theme. Picking one
    /// writes the mode straight to the store; the Changed event re-resolves
    /// and reinstalls the theme, restyling the whole app live.
    fn render_theme_picker(
        &self,
        theme: &Theme,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let preview = |mode| Theme::resolve(mode, self.appearance, settings.accent);
        let [light, dark, oled] = [ThemeMode::Light, ThemeMode::Dark, ThemeMode::Oled].map(preview);
        let cards: [(_, _, _, &[Theme]); 4] = [
            ("theme-system", "System", ThemeMode::System, &[light, dark]),
            ("theme-light", "Light", ThemeMode::Light, &[light]),
            ("theme-dark", "Dark", ThemeMode::Dark, &[dark]),
            ("theme-oled", "OLED", ThemeMode::Oled, &[oled]),
        ];
        div()
            .flex()
            .gap_3()
            .children(cards.map(|(id, label, mode, previews)| {
                ui::settings_pane::theme_card(theme, id, label, previews, settings.theme == mode)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.settings
                            .update(cx, |store, cx| store.update(cx, |s| s.theme = mode));
                    }))
            }))
    }

    /// The compact form of [`Self::render_theme_picker`], for the welcome
    /// tour, which already shows the theme on its sample rows.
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
            ui::settings_pane::swatch(("accent", ix), color, current == accent)
                .tooltip(ui::tooltip::text_tooltip(format!("{accent:?}"), *theme))
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    this.settings.update(cx, |store, cx| {
                        store.update(cx, |s| s.accent = accent);
                    });
                }))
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
            .flex_none()
            .w(px(88.))
            .h(px(26.))
            .ml_2()
            .px_2()
            .rounded_md()
            .border_1()
            .border_color(if custom_active {
                theme.accent
            } else {
                theme.control_border
            })
            .bg(theme.field)
            .text_xs()
            .text_color(theme.text)
            .child(div().flex_1().min_w_0().child(self.accent_hex.clone()));
        row.child(hex_box).into_any_element()
    }

    fn render_search_locations(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let row_button = |id: gpui::ElementId, label: &'static str| {
            ui::button::button(
                theme,
                id,
                label,
                ui::button::Variant::Secondary,
                ui::button::Size::Regular,
            )
        };
        let folder = || ui::icon::folder_icon(theme, filex::settings::FolderIcon::Plain, 24.);
        let mut rows = Vec::new();
        for (ix, slot) in self.roots.iter().enumerate() {
            let status: SharedString = match &slot.state {
                IndexState::Building => "Indexing…".into(),
                IndexState::Ready => "Ready".into(),
                IndexState::Failed(err) => err.clone(),
            };
            let path = slot.path.clone();
            rows.push(
                ui::settings_pane::item_row(
                    theme,
                    folder(),
                    slot.label.clone(),
                    format!("{} · {status}", display_path(&slot.path)),
                    row_button(("remove-root", ix).into(), "Remove")
                        .on_click(cx.listener(move |this, _, _, cx| this.remove_root(&path, cx))),
                )
                .into_any_element(),
            );
        }
        if !self.roots.iter().any(|slot| slot.path == self.cwd) {
            rows.push(
                ui::settings_pane::item_row(
                    theme,
                    folder(),
                    "Add current folder",
                    display_path(&self.cwd),
                    row_button("add-root".into(), "Add")
                        .on_click(cx.listener(|this, _, _, cx| this.add_current_folder(cx))),
                )
                .into_any_element(),
            );
        }
        ui::settings_pane::section(
            theme,
            "Included",
            "Folders search covers, with everything inside them.",
        )
        .child(ui::settings_pane::group(theme, rows))
        .child(ui::settings_pane::note(
            theme,
            "You can also right-click a folder and choose “Index This Folder”.",
        ))
    }
}

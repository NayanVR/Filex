//! Sidebar: favorites, collapsible sections, recents, and its rendering.

use super::*;
use crate::ui::icon_art::Symbol;

impl Workspace {
    pub(super) fn is_favorite(&self, path: &Path, cx: &App) -> bool {
        self.settings
            .read(cx)
            .settings()
            .favorites
            .iter()
            .any(|p| p == path)
    }

    /// Pin a folder to the sidebar's Favorites (idempotent).
    pub(super) fn pin_favorite(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.settings.update(cx, |store, cx| {
            store.update(cx, |settings| {
                settings.pin_favorite(path.clone());
            });
        });
    }

    pub(super) fn unpin_favorite(&mut self, path: &Path, cx: &mut Context<Self>) {
        let path = path.to_path_buf();
        self.settings.update(cx, |store, cx| {
            store.update(cx, |settings| settings.unpin_favorite(&path));
        });
    }

    /// Move a favorite up (`delta < 0`) or down in the list.
    pub(super) fn move_favorite(&mut self, path: &Path, delta: isize, cx: &mut Context<Self>) {
        let path = path.to_path_buf();
        self.settings.update(cx, |store, cx| {
            store.update(cx, |settings| settings.move_favorite(&path, delta));
        });
    }

    pub(super) fn is_section_collapsed(&self, id: &str, cx: &App) -> bool {
        self.settings
            .read(cx)
            .settings()
            .collapsed_sections
            .iter()
            .any(|s| s == id)
    }

    pub(super) fn toggle_section(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.settings.update(cx, |store, cx| {
            store.update(cx, |settings| settings.toggle_section(id));
        });
    }

    /// Note `path` as recently opened and persist the log off-thread.
    pub(super) fn record_recent(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        // A page, or a server's: not a file the index or the recents list
        // can hold (or say still exists).
        if filex::drives::is_page(&path) || is_remote(&path) {
            return;
        }
        if let Some(client) = self.service.clone() {
            let touched = path.clone();
            cx.background_executor()
                .spawn(async move {
                    let _ = client.call(filex::daemon::ipc::Command::Touch { path: touched });
                })
                .detach();
        }
        self.recents.record(path);
        self.persist_recents(cx);
    }

    pub(super) fn persist_recents(&self, cx: &Context<Self>) {
        let Some(file) = self.recents_file.clone() else {
            return;
        };
        let recents = self.recents.clone();
        cx.background_executor()
            .spawn(async move {
                if let Err(err) = recents.save(&file) {
                    tracing::error!("failed to save recents: {err:#}");
                }
            })
            .detach();
    }

    pub(super) fn clear_recents(&mut self, cx: &mut Context<Self>) {
        self.recents.clear();
        self.persist_recents(cx);
        cx.notify();
    }

    /// Recompute the sidebar's distinct-tag list off-thread (the store
    /// scan/clone must not run on the UI thread) and cache it. Called at
    /// startup and after any change to the store.
    pub(super) fn refresh_sidebar_tags(&self, cx: &mut Context<Self>) {
        let store = self.tags.clone();
        cx.spawn(async move |this, cx| {
            let distinct = cx
                .background_executor()
                .spawn(async move {
                    let all = store.all();
                    filex::tags::distinct_tags(all.iter().flat_map(|(_, tags)| tags.iter()))
                })
                .await;
            this.update(cx, |this, cx| {
                this.sidebar_tags = distinct;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Navigate a recent folder, or open a recent file with its default
    /// app (a stat on click decides which).
    pub(super) fn open_recent(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if path.is_dir() {
            self.navigate(path, NavVia::Recent, cx);
        } else {
            self.open_target(path, false, false, cx);
        }
    }

    /// Open the feedback dialog (the sidebar footer button), focusing the
    /// message.
    pub(super) fn open_feedback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.feedback.is_some() {
            return;
        }
        let message = cx.new(SearchInput::new);
        message.update(cx, |input, cx| {
            input.set_tab_stop();
            input.set_placeholder("What's working, what's broken, what's missing?", cx)
        });
        let dismiss = |this: &mut Self,
                       _: &gpui::Entity<SearchInput>,
                       event: &SearchInputEvent,
                       window: &mut Window,
                       cx: &mut Context<Self>| {
            if matches!(event, SearchInputEvent::Dismissed) {
                this.cancel_feedback(window, cx);
            }
        };
        let subscription = cx.subscribe_in(&message, window, dismiss);
        window.focus(&message.focus_handle(cx), cx);
        self.feedback = Some(FeedbackDraft {
            message,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(super) fn cancel_feedback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.feedback.take().is_some() {
            window.focus(&self.search_input.focus_handle(cx), cx);
            cx.notify();
        }
    }

    /// Send the draft to PostHog off-thread; the status-bar notice reports
    /// the outcome. An empty message keeps the dialog open.
    pub(super) fn submit_feedback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.feedback.as_ref() else {
            return;
        };
        let message = draft.message.read(cx).text().trim().to_string();
        if message.is_empty() {
            return;
        }
        self.cancel_feedback(window, cx);
        self.notice = Some("Sending feedback…".into());
        cx.spawn(async move |this, cx| {
            let sent = cx
                .background_executor()
                .spawn(async move {
                    filex::diagnostics::analytics::send_feedback(
                        &message,
                        env!("CARGO_PKG_VERSION"),
                    )
                })
                .await;
            this.update(cx, |this, cx| {
                this.notice = Some(if sent {
                    "Thanks — feedback sent".into()
                } else {
                    "Couldn't send feedback — check your connection and try again".into()
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Workspace {
    /// A clickable disclosure header; toggling it persists into settings
    /// and the Changed event re-renders the sidebar.
    pub(super) fn section_header(
        &self,
        theme: &Theme,
        id: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> (gpui::Stateful<gpui::Div>, bool) {
        let collapsed = self.is_section_collapsed(id, cx);
        let header = ui::sidebar::collapsible_header(theme, id, label, collapsed).on_click(
            cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.toggle_section(id, cx);
            }),
        );
        (header, collapsed)
    }

    pub(super) fn render_feedback_modal(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let draft = self.feedback.as_ref()?;
        let theme = *cx.theme();
        let field = |input: &gpui::Entity<SearchInput>| {
            div()
                .w_full()
                .px_2()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .text_sm()
                .child(input.clone())
        };
        Some(ui::modal::present(
            "feedback-backdrop-in",
            ui::modal::backdrop(&theme, "feedback-backdrop")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.cancel_feedback(window, cx);
                }))
                .child(
                    ui::modal::panel(&theme, "feedback-panel")
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(ui::modal::title(&theme, "Send feedback"))
                        .child(ui::modal::message(
                            &theme,
                            "Report a bug or suggest an idea. Your message, the app \
                             version and your OS are sent. File names, paths and \
                             email addresses are removed, so we can't reply.",
                        ))
                        .child(field(&draft.message))
                        .child(
                            ui::modal::buttons(&theme)
                                .child(
                                    ui::modal::button(
                                        &theme,
                                        "feedback-cancel",
                                        "Cancel",
                                        ui::button::Variant::Secondary,
                                    )
                                    .on_click(cx.listener(
                                        |this, _: &ClickEvent, window, cx| {
                                            this.cancel_feedback(window, cx);
                                        },
                                    )),
                                )
                                .child(
                                    ui::modal::button(
                                        &theme,
                                        "feedback-send",
                                        "Send",
                                        ui::button::Variant::Primary,
                                    )
                                    .on_click(cx.listener(
                                        |this, _: &ClickEvent, window, cx| {
                                            this.submit_feedback(window, cx);
                                        },
                                    )),
                                ),
                        ),
                ),
        ))
    }

    pub(super) fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let favorites = self.settings.read(cx).settings().favorites.clone();

        let mut content = div();

        // JUST IN. Not in a file dialog: that is for choosing, not tidying.
        if self.picker.is_none() {
            let active = self.query.is_empty() && self.at_just_in();
            let waiting = self.arrivals.as_ref().map_or(0, Vec::len);
            let count = match waiting {
                0 => None,
                filex::just_in::CAP.. => Some(format!("{}+", filex::just_in::CAP)),
                n => Some(n.to_string()),
            };
            content = content.child(
                ui::sidebar::sidebar_item(
                    &theme,
                    "just-in",
                    Symbol::Tray.path(),
                    filex::just_in::LABEL,
                    active,
                )
                .children(count.map(|count| ui::sidebar::count_badge(&theme, count)))
                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                    this.clear_search(cx);
                    this.navigate(filex::just_in::location(), NavVia::SidebarPlace, cx);
                })),
            );
        }

        // PLACES.
        let (header, collapsed) = self.section_header(&theme, "places", "Places", cx);
        content = content.child(header);
        if !collapsed {
            // Reuse the startup cache: OS folder resolution can read XDG files.
            let place = |name: &str| self.user_dirs.get(name).map(Path::to_path_buf);
            let (machine_icon, machine_label, machine) = platform::machine_place();
            let places: Vec<(&'static str, &str, PathBuf)> = [
                (Symbol::Home.path(), "Home", place("home")),
                (Symbol::Desktop.path(), "Desktop", place("desktop")),
                (Symbol::Text.path(), "Documents", place("documents")),
                (Symbol::Download.path(), "Downloads", place("downloads")),
                (Symbol::Image.path(), "Pictures", place("pictures")),
                (machine_icon, machine_label, Some(machine)),
            ]
            .into_iter()
            .filter_map(|(icon, label, path)| Some((icon, label, path?)))
            .collect();
            content = content.children(places.into_iter().enumerate().map(
                |(ix, (icon, label, path))| {
                    let active = self.query.is_empty() && self.cwd == path;
                    let row = ui::sidebar::sidebar_item(&theme, ("place", ix), icon, label, active);
                    self.folder_drop_target(row, path.clone(), theme, cx)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                            this.navigate(path.clone(), NavVia::SidebarPlace, cx);
                        }))
                },
            ));
        }

        // FAVORITES (only shown once something is pinned).
        if !favorites.is_empty() {
            let (header, collapsed) = self.section_header(&theme, "favorites", "Favorites", cx);
            content = content.child(header);
            if !collapsed {
                content = content.children(favorites.into_iter().enumerate().map(|(ix, path)| {
                    let label = filex::listing::location_label(&path);
                    let (nav, menu) = (path.clone(), path.clone());
                    let tip = display_path(&path);
                    let active = self.query.is_empty() && self.cwd == path;
                    let row = ui::sidebar::sidebar_item(
                        &theme,
                        ("favorite", ix),
                        Symbol::Star.path(),
                        label,
                        active,
                    );
                    self.folder_drop_target(row, path.clone(), theme, cx)
                        .tooltip(ui::tooltip::text_tooltip(tip, theme))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                            this.navigate(nav.clone(), NavVia::SidebarFavorite, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                this.open_favorite_menu(menu.clone(), event.position, window, cx);
                            }),
                        )
                }));
            }
        }

        // RECENTS (only shown once something's been opened).
        if !self.recents.is_empty() {
            let (header, collapsed) = self.section_header(&theme, "recents", "Recent", cx);
            content = content.child(header);
            if !collapsed {
                content =
                    content.children(self.recents.recent_paths().enumerate().map(|(ix, path)| {
                        let path = path.to_path_buf();
                        let label = filex::listing::location_label(&path);
                        let tip = display_path(&path);
                        let active = self.query.is_empty() && self.cwd == path;
                        ui::sidebar::sidebar_item(
                            &theme,
                            ("recent", ix),
                            Symbol::Clock.path(),
                            label,
                            active,
                        )
                        .tooltip(ui::tooltip::text_tooltip(tip, theme))
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _window, cx| {
                                this.open_recent(path.clone(), cx);
                            },
                        ))
                    }));
                content = content.child(
                    ui::sidebar::sidebar_row(&theme, "recents-clear")
                        .text_color(theme.text_dim)
                        .child(
                            ui::icon::ui_icon(Symbol::Trash.path(), theme.text_dim).size(px(13.)),
                        )
                        .child("Clear")
                        .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                            this.clear_recents(cx);
                        })),
                );
            }
        }

        // TAGS (only once something's been tagged). Clicking a tag runs a
        // `tag:NAME` search.
        if !self.sidebar_tags.is_empty() {
            let (header, collapsed) = self.section_header(&theme, "tags", "Tags", cx);
            content = content.child(header);
            if !collapsed {
                content =
                    content.children(self.sidebar_tags.iter().enumerate().map(|(ix, tag)| {
                        let name = tag.name.clone();
                        let dot = ui::details::tag_dot_color(&theme, tag.color);
                        ui::sidebar::sidebar_row(&theme, ("tag", ix))
                            .tooltip(ui::tooltip::text_tooltip(name.clone(), theme))
                            .child(div().flex_none().size(px(8.)).rounded_full().bg(dot))
                            .child(ui::sidebar::sidebar_label(SharedString::from(name.clone())))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.search_tag(name.clone(), window, cx);
                            }))
                    }));
            }
        }

        // DRIVES (only once the background refresh has found any).
        if !self.drives.is_empty() {
            let (header, collapsed) = self.section_header(&theme, "drives", "Drives", cx);
            content = content.child(header);
            if !collapsed {
                content = content.children(self.drives.iter().enumerate().map(|(ix, drive)| {
                    let path = drive.path.clone();
                    let menu_drive = drive.clone();
                    let free_line: SharedString = this_pc::drive_detail(drive).into();
                    ui::sidebar::drive_row(&theme, ("drive", ix))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    ui::icon::ui_icon(
                                        this_pc::drive_icon(drive.kind),
                                        theme.text_dim,
                                    )
                                    .size(px(14.)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .text_sm()
                                        .overflow_hidden()
                                        .child(SharedString::from(drive.name.clone())),
                                ),
                        )
                        .when(drive.capacity.is_some(), |s| {
                            s.child(ui::sidebar::capacity_bar(&theme, drive.used_fraction()))
                        })
                        .child(div().text_xs().text_color(theme.text_dim).child(free_line))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                            this.navigate(path.clone(), NavVia::SidebarDrive, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                this.open_drive_menu(&menu_drive, event.position, window, cx);
                            }),
                        )
                }));
                content = content.child(
                    ui::sidebar::sidebar_row(&theme, "connect-to-server")
                        // A "+", not a drive glyph: it's an action, not a
                        // mounted volume.
                        .child(ui::icon::ui_icon("icons/plus.svg", theme.text_dim).size(px(14.)))
                        .child(ui::sidebar::sidebar_label("Connect to Server…"))
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.open_connect(None, None, window, cx);
                        })),
                );
            }
        }

        let sidebar =
            ui::sidebar::sidebar_panel().child(ui::sidebar::scroll_area("sidebar-scroll", content));

        // The FDA banner stays pinned below the scrollable sections.
        #[cfg(target_os = "macos")]
        let sidebar = if self.fda_missing {
            sidebar.child(
                ui::sidebar::sidebar_row(&theme, "fda-banner")
                    .text_xs()
                    .text_color(theme.warn)
                    .child(ui::icon::ui_icon("icons/triangle-alert.svg", theme.warn).size(px(14.)))
                    .child("Grant Full Disk Access")
                    .on_click(|_: &ClickEvent, _window, _cx| {
                        filex::ingest::open_full_disk_access_settings();
                    }),
            )
        } else {
            sidebar
        };

        sidebar
    }
}

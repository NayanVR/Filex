//! Workspace flows driven through GPUI's test executor (FIL-26, FIL-67).
//!
//! To add one: put it in this file as a `#[gpui::test]`, open a workspace
//! with [`open`], act through `workspace.update(..)`, then call
//! `cx.run_until_parked()` to let background loads land. Nothing touches
//! the real home, settings, recents, tags or index daemon. They run with
//! `cargo test --bin filex`; the `--no-default-features` job stays UI-free.

use super::*;
use gpui::{Entity, TestAppContext, VisualTestContext};

/// A temporary home with the given folders (trailing `/`) and files.
fn home(entries: &[&str]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    std::fs::create_dir(&home).unwrap();
    for entry in entries {
        let path = home.join(entry);
        if entry.ends_with('/') {
            std::fs::create_dir_all(path).unwrap();
        } else {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
    }
    (dir, home)
}

/// A workspace in a real (test-platform) window, listing `home`, rendered.
fn open<'a>(
    home: &Path,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    let state = home.parent().unwrap().to_path_buf();
    let env = environment::Environment {
        home: home.to_path_buf(),
        settings_file: Some(state.join("settings.json")),
        recents_file: Some(state.join("recents.json")),
        tags_file: state.join("tags.json"),
        services: false,
    };
    // A saved file, so this isn't a first run with onboarding on screen.
    filex::settings::Settings::default()
        .save(env.settings_file.as_ref().unwrap())
        .unwrap();
    cx.update(|cx| {
        cx.set_global(Theme::resolve(
            filex::settings::ThemeMode::Dark,
            WindowAppearance::Dark,
            filex::settings::AccentColor::Default,
        ))
    });
    let (workspace, cx) = cx.add_window_view(|_, cx| Workspace::with_environment(env, cx));
    cx.run_until_parked();
    (workspace, cx)
}

fn names(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<String> {
    workspace.read_with(cx, |ws, _| {
        ws.entries.iter().map(|e| e.name.clone()).collect()
    })
}

#[gpui::test]
fn opens_on_its_home_folder(cx: &mut TestAppContext) {
    let (_dir, home) = home(&["docs/", "a.txt"]);
    let (workspace, cx) = open(&home, cx);
    assert_eq!(names(&workspace, cx), ["docs", "a.txt"]);
}

/// Two loads overlap: only the newest may land, whichever finishes last.
#[gpui::test(iterations = 10)]
fn overlapping_loads_apply_only_the_newest(cx: &mut TestAppContext) {
    let (_dir, home) = home(&["one/1.txt", "two/2.txt"]);
    let (workspace, cx) = open(&home, cx);
    workspace.update(cx, |ws, cx| {
        ws.load_dir(&home.join("one"), cx);
        ws.load_dir(&home.join("two"), cx);
    });
    cx.run_until_parked();
    assert_eq!(names(&workspace, cx), ["2.txt"]);
    workspace.read_with(cx, |ws, _| {
        assert_eq!(ws.cwd, home.join("two"));
        assert_eq!(ws.listed_dir, home.join("two"));
    });
}

/// A tab left while its folder loads lists that folder when you return.
#[gpui::test(iterations = 10)]
fn a_tab_left_mid_load_lists_its_folder_on_return(cx: &mut TestAppContext) {
    let (_dir, home) = home(&["one/1.txt", "two/2.txt"]);
    let (workspace, cx) = open(&home, cx);
    workspace.update(cx, |ws, cx| {
        ws.load_dir(&home.join("one"), cx);
        ws.open_tab(home.join("two"), cx);
    });
    cx.run_until_parked();
    assert_eq!(names(&workspace, cx), ["2.txt"]);
    workspace.update(cx, |ws, cx| ws.activate_tab(0, cx));
    cx.run_until_parked();
    assert_eq!(names(&workspace, cx), ["1.txt"]);
}

/// Reveal selects its target once the async load lands, not before.
#[gpui::test(iterations = 10)]
fn reveal_selects_the_target_after_the_load(cx: &mut TestAppContext) {
    let (_dir, home) = home(&["deep/a.txt", "deep/b.txt", "deep/c.txt"]);
    let (workspace, cx) = open(&home, cx);
    workspace.update(cx, |ws, cx| ws.reveal(home.join("deep/b.txt"), cx));
    cx.run_until_parked();
    workspace.read_with(cx, |ws, _| {
        let lead = ws.selection.lead().expect("nothing selected");
        assert_eq!(ws.entries[lead].name, "b.txt");
    });
}

/// FIL-42: "Group By" re-reads the folder into sections, the arrow keys step
/// over headings, and a tab keeps its sections while in the background.
#[gpui::test]
fn grouping_splits_the_listing_into_sections(cx: &mut TestAppContext) {
    let (_dir, home) = home(&["docs/", "a.txt", "b.png", "c.txt"]);
    let (workspace, cx) = open(&home, cx);
    workspace.update(cx, |ws, cx| {
        ws.update_settings(cx, |s| s.sort.group = filex::settings::GroupBy::Kind)
    });
    cx.run_until_parked();
    assert_eq!(names(&workspace, cx), ["docs", "b.png", "a.txt", "c.txt"]);
    // Folders, Images, Documents, each under its own heading.
    let rows =
        |cx: &VisualTestContext| workspace.read_with(cx, |ws, _| ws.groups.rows(ws.browse_layout));
    assert_eq!(rows(cx), 7);
    workspace.update(cx, |ws, cx| {
        ws.move_selection(1, false, cx);
        ws.move_selection(1, false, cx);
        assert_eq!(ws.selection.lead(), Some(1));
        ws.open_tab(home.join("docs"), cx);
    });
    cx.run_until_parked();
    assert_eq!(rows(cx), 0);
    workspace.update(cx, |ws, cx| ws.activate_tab(0, cx));
    assert_eq!(rows(cx), 7);
    workspace.update(cx, |ws, cx| {
        ws.update_settings(cx, |s| s.view = ViewMode::Grid)
    });
    cx.run_until_parked();
    assert_eq!(rows(cx), 3);
}

/// FIL-17: dragging the divider changes the panel's width live, and the
/// width is saved once the drag ends.
#[gpui::test]
fn a_finished_divider_drag_saves_the_panel_width(cx: &mut TestAppContext) {
    let (_dir, home) = home(&["a.txt"]);
    let (workspace, cx) = open(&home, cx);
    workspace.update(cx, |ws, cx| {
        ws.preview_drag = Some(333.);
        cx.notify();
    });
    cx.run_until_parked();
    workspace.read_with(cx, |ws, cx| {
        assert_eq!(ws.preview_drag, None);
        assert_eq!(ws.settings.read(cx).settings().preview_width, 333.);
    });
}

/// FIL-67: a first child's top margin must stay part of the scroll extent,
/// or the last row can't be scrolled into view.
#[gpui::test]
fn sidebar_scrolls_past_its_first_childs_margin(cx: &mut TestAppContext) {
    struct Sidebar(gpui::ScrollHandle);
    impl Render for Sidebar {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let rows = div()
                .child(div().mt(px(40.)).h(px(100.)).flex_none())
                .child(div().h(px(100.)).flex_none());
            div()
                .flex()
                .flex_col()
                .h(px(120.))
                .w(px(100.))
                .child(ui::sidebar::scroll_area("sidebar", rows).track_scroll(&self.0))
        }
    }
    let handle = gpui::ScrollHandle::new();
    let (_, cx) = cx.add_window_view(|_, _| Sidebar(handle.clone()));
    cx.run_until_parked();
    // 40 margin + 200 rows + 8 bottom padding, in a 120 viewport.
    assert_eq!(handle.max_offset().y, px(128.));
}

/// Presses and releases a key, as GPUI's keyboard clicks need both.
fn press(key: &'static str, cx: &mut VisualTestContext) {
    let keystroke = gpui::Keystroke::parse(key).unwrap();
    cx.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui::KeyUpEvent { keystroke });
    cx.run_until_parked();
}

/// FIL-68: Tab walks a prompt's buttons and Enter presses the focused one;
/// with none focused, Enter still means the default button.
#[gpui::test]
fn dialog_buttons_take_the_keyboard(cx: &mut TestAppContext) {
    let (_dir, home) = home(&["a.txt", "b.txt"]);
    let (workspace, cx) = open(&home, cx);
    cx.update(|window, cx| {
        shortcuts::install(&Default::default(), cx);
        workspace.update(cx, |ws, cx| window.focus(&ws.focus_handle, cx));
    });
    let ask = |cx: &mut VisualTestContext| {
        workspace.update(cx, |ws, cx| {
            ws.request_delete(vec![home.join("a.txt")], "a.txt".into(), true, cx)
        });
        cx.run_until_parked();
    };
    let state = |cx: &mut VisualTestContext| {
        let open = workspace.read_with(cx, |ws, _| ws.delete_prompt.is_some());
        (open, home.join("a.txt").exists())
    };
    let list_focused = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| workspace.read(cx).focus_handle.is_focused(window))
    };

    // First stop: Cancel. Escape works from a button too.
    for key in ["enter", "space", "escape"] {
        ask(cx);
        press("tab", cx);
        assert!(!list_focused(cx), "Tab didn't reach the dialog");
        press(key, cx);
        assert_eq!(state(cx), (false, true), "{key} on Cancel");
        assert!(list_focused(cx), "focus wasn't given back after {key}");
    }
    // Shift+Tab wraps to the last button, Delete.
    ask(cx);
    press("shift-tab", cx);
    press("enter", cx);
    assert_eq!(state(cx), (false, false), "Delete pressed by keyboard");

    std::fs::write(home.join("a.txt"), b"x").unwrap();
    ask(cx);
    press("enter", cx);
    assert_eq!(
        state(cx),
        (false, false),
        "Enter without focus is the default"
    );
}

/// Tab goes from a dialog's field to its buttons and back round.
#[gpui::test]
fn tab_cycles_through_a_dialogs_fields_and_buttons(cx: &mut TestAppContext) {
    let (_dir, home) = home(&[]);
    let (workspace, cx) = open(&home, cx);
    cx.update(|window, cx| {
        shortcuts::install(&Default::default(), cx);
        workspace.update(cx, |ws, cx| ws.open_feedback(window, cx));
    });
    cx.run_until_parked();
    let field = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let draft = workspace.read(cx).feedback.as_ref().unwrap();
            draft.message.focus_handle(cx).is_focused(window)
        })
    };
    let mut seen = vec![field(cx)];
    for _ in 0..3 {
        press("tab", cx);
        seen.push(field(cx));
    }
    assert_eq!(seen, [true, false, false, true]);
    press("tab", cx);
    press("enter", cx);
    assert!(
        workspace.read_with(cx, |ws, _| ws.feedback.is_none()),
        "Cancel closes it"
    );
}

/// Enter makes a new line in the feedback box, the arrows move between rows
/// (wrapped ones too), and Cmd/Ctrl+Enter sends.
#[gpui::test]
fn feedback_is_typed_in_a_text_area(cx: &mut TestAppContext) {
    let (_dir, home) = home(&[]);
    let (workspace, cx) = open(&home, cx);
    cx.update(|window, cx| {
        shortcuts::install(&Default::default(), cx);
        workspace.update(cx, |ws, cx| ws.open_feedback(window, cx));
    });
    cx.run_until_parked();
    let text = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |ws, cx| {
            let draft = ws.feedback.as_ref().unwrap();
            draft.message.read(cx).text().to_string()
        })
    };
    cx.simulate_input("one");
    press("enter", cx);
    cx.simulate_input("two");
    assert_eq!(text(cx), "one\ntwo");
    press("home", cx);
    press("up", cx);
    cx.simulate_input("A");
    press("down", cx);
    press("end", cx);
    cx.simulate_input("B");
    assert_eq!(text(cx), "Aone\ntwoB");

    // One long paragraph: from its end, Up reaches the start row by row.
    let long = "word ".repeat(60);
    workspace.update(cx, |ws, cx| {
        let draft = ws.feedback.as_ref().unwrap();
        draft
            .message
            .update(cx, |input, cx| input.set_text(long.clone(), cx));
    });
    cx.run_until_parked();
    press("up", cx);
    cx.simulate_input("X");
    let at = text(cx).find('X').unwrap();
    assert!(at > 0 && at < long.len(), "one row up, not the edge: {at}");
    press("home", cx);
    for _ in 0..60 {
        press("up", cx);
    }
    for _ in 0..60 {
        press("down", cx);
    }
    cx.simulate_input("Z");
    assert!(text(cx).ends_with('Z'), "Down never sticks at a wrap");

    // Emptied, so that nothing is really sent: the box stays open.
    workspace.update(cx, |ws, cx| {
        let draft = ws.feedback.as_ref().unwrap();
        draft.message.update(cx, |input, cx| input.set_text("", cx));
    });
    let send = if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };
    press(send, cx);
    assert_eq!(text(cx), "", "it submits rather than adding a line");
}

/// The title bar stays clickable over Settings, so feedback has to close it:
/// an open Settings takes the keyboard first.
#[gpui::test]
fn feedback_replaces_open_settings(cx: &mut TestAppContext) {
    let (_dir, home) = home(&[]);
    let (workspace, cx) = open(&home, cx);
    cx.update(|window, cx| {
        workspace.update(cx, |ws, cx| {
            ws.toggle_settings(window, cx);
            ws.open_feedback(window, cx);
        });
    });
    cx.run_until_parked();
    workspace.read_with(cx, |ws, _| {
        assert!(!ws.settings_open);
        assert!(ws.feedback.is_some());
    });
}

/// Every Settings page has something on it, and the nav offers only pages
/// that do.
#[gpui::test]
fn every_settings_page_renders(cx: &mut TestAppContext) {
    use preferences::SettingsSection;
    let (_dir, home) = home(&["docs/"]);
    let (workspace, cx) = open(&home, cx);
    cx.update(|window, cx| {
        workspace.update(cx, |ws, cx| ws.toggle_settings(window, cx));
    });
    for section in SettingsSection::ALL {
        workspace.update(cx, |ws, cx| {
            ws.settings_section = section;
            cx.notify();
        });
        cx.run_until_parked();
    }
    let support = filex::shell_integration::support();
    assert_eq!(
        SettingsSection::Integration.available(),
        anywhere::supported() || support.default_explorer || support.dialogs || support.win_e
    );
}

/// A ready plan: `files` screenshots to trash, one more left out as app data.
/// Made-up paths: a temp folder's own name starts with a dot, which would
/// leave every file out.
fn delete_plan(files: usize) -> MagicState {
    let dir = Path::new("/Users/sam/Desktop");
    let query = "delete screenshots older than 30 days";
    let mut paths: Vec<PathBuf> = (0..files)
        .map(|ix| dir.join(format!("Screenshot 2025-10-11 at {ix}.17 PM.png")))
        .collect();
    paths.push(dir.join(".cache/Screenshot.png"));
    let command = filex::magic::parse(query, 1_785_067_200).expect("fixture should parse");
    let mut state = MagicState::new(query, command);
    state.install_plan(Ok(filex::magic::Plan {
        verb: filex::magic::Verb::Delete,
        skipped: 0,
        ops: paths
            .into_iter()
            .map(|path| FileOp::Delete { path })
            .collect(),
        creates: Vec::new(),
        conflicts: 0,
        targets: Vec::new(),
        archive: None,
    }));
    state.loading = false;
    state
}

/// The tour's plan is narrow: the footer's sentence must give way, not push
/// the button that applies the plan out of the card.
#[gpui::test]
fn the_tour_keeps_the_apply_button_inside_its_card(cx: &mut TestAppContext) {
    let (_dir, home) = home(&["docs/"]);
    let (workspace, cx) = open(&home, cx);
    cx.update(|window, cx| {
        workspace.update(cx, |ws, cx| {
            ws.start_onboarding(cx);
            ws.show_live_magic(window, cx);
        });
    });
    cx.run_until_parked();
    workspace.update(cx, |ws, cx| {
        ws.magic = Some(delete_plan(83));
        cx.notify();
    });
    cx.run_until_parked();
    let card = cx.debug_bounds("onboarding-plan").expect("the plan shows");
    let button = cx.debug_bounds("magic-confirm").expect("the button shows");
    assert!(
        button.right() <= card.right() && button.left() >= card.left(),
        "button {button:?} leaves card {card:?}"
    );
}

/// Pictures of real screens, drawn offscreen: no window opens. Not checks but
/// a way to look at the UI without running the app:
/// `FILEX_SHOTS=/tmp/shots cargo test --bin filex pictures:: -- --ignored`
#[cfg(target_os = "macos")]
mod pictures {
    use super::*;
    use filex::settings::{AccentColor, ThemeMode};
    use gpui::{HeadlessAppContext, WindowHandle};
    use preferences::SettingsSection;

    struct Studio {
        cx: HeadlessAppContext,
        window: WindowHandle<Workspace>,
        shots: Vec<(String, image::RgbaImage)>,
        _dir: tempfile::TempDir,
    }

    impl Studio {
        fn open() -> Self {
            let (dir, home) = home(&["docs/", "photos/", "notes.txt", "plan.md"]);
            let state = home.parent().unwrap().to_path_buf();
            let env = environment::Environment {
                home,
                settings_file: Some(state.join("settings.json")),
                recents_file: Some(state.join("recents.json")),
                tags_file: state.join("tags.json"),
                services: false,
            };
            filex::settings::Settings::default()
                .save(env.settings_file.as_ref().unwrap())
                .unwrap();
            let mut cx = HeadlessAppContext::with_platform(
                // `current_platform` only works on the main thread, which
                // tests don't get.
                std::sync::Arc::new(gpui_platform_apple::AppleTextSystem::new()),
                std::sync::Arc::new(ui::assets::Assets),
                gpui_platform::current_headless_renderer,
            );
            cx.update(|cx| {
                ui::fonts::register(cx);
                cx.set_global(Theme::dark());
            });
            let window = cx
                .open_window(size(px(1120.), px(760.)), |_, cx| {
                    cx.new(|cx| Workspace::with_environment(env, cx))
                })
                .unwrap();
            cx.run_until_parked();
            Self {
                cx,
                window,
                shots: Vec::new(),
                _dir: dir,
            }
        }

        /// Change the workspace, then draw it with the change settled.
        fn show(
            &mut self,
            change: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>),
        ) {
            self.window
                .update(&mut self.cx, |ws, window, cx| {
                    change(ws, window, cx);
                    cx.notify();
                })
                .unwrap();
            self.cx.run_until_parked();
            self.cx
                .update_window(self.window.into(), |_, window, cx| {
                    window.draw(cx).clear(cx)
                })
                .unwrap();
        }

        fn shoot(&mut self, name: String) {
            let shot = self.cx.capture_screenshot(self.window.into()).unwrap();
            self.shots.push((name, shot));
        }
    }

    impl Drop for Studio {
        /// Encoding is nearly all of the run in a debug build, so share it out.
        fn drop(&mut self) {
            let out = PathBuf::from(std::env::var("FILEX_SHOTS").expect("set FILEX_SHOTS"));
            std::fs::create_dir_all(&out).unwrap();
            std::thread::scope(|scope| {
                for (name, shot) in &self.shots {
                    let out = &out;
                    scope.spawn(move || shot.save(out.join(name)).unwrap());
                }
            });
        }
    }

    #[test]
    #[ignore = "writes pictures for a person to look at"]
    fn settings() {
        let mut studio = Studio::open();
        studio.show(|ws, window, cx| ws.toggle_settings(window, cx));
        // The dialog fades in once, on its first frames.
        studio
            .cx
            .advance_clock(std::time::Duration::from_millis(500));
        for mode in [ThemeMode::Dark, ThemeMode::Light, ThemeMode::Oled] {
            for section in SettingsSection::ALL.into_iter().filter(|s| s.available()) {
                studio.show(|ws, _, cx| {
                    cx.set_global(Theme::resolve(
                        mode,
                        WindowAppearance::Dark,
                        AccentColor::Default,
                    ));
                    ws.settings_section = section;
                });
                studio.shoot(format!("{mode:?}-{}.png", section.label()).to_lowercase());
            }
        }
    }

    #[test]
    #[ignore = "writes pictures for a person to look at"]
    fn just_in() {
        let mut studio = Studio::open();
        let home = Path::new("/Users/sam");
        let start = studio._dir.path().canonicalize().unwrap().join("home");
        for folder in ["Client", "Invoices", "Receipts", "Travel"] {
            std::fs::create_dir(start.join(folder)).unwrap();
        }
        let mut found = arrivals(
            &[
                "Downloads/Invoice-2026-12.pdf",
                "Desktop/Screenshot 14.02.11.png",
                "Movies/Exports/final-cut-v3.mp4",
                "Downloads/brand-assets.zip",
                "Downloads/Setup-4.2.dmg",
                "Documents/Lease renewal.docx",
                "Downloads/budget.xlsx",
            ]
            .map(|path| home.join(path)),
        );
        let ages = [0, 18, 64, 190, 1500, 1700, 4000];
        let sizes = [
            184_320,
            1_240_000,
            734_003_200,
            48_200_000,
            96_400_000,
            38_100,
            22_500,
        ];
        for ((entry, age), size) in found.iter_mut().zip(ages).zip(sizes) {
            entry.modified =
                Some(std::time::SystemTime::now() - std::time::Duration::from_secs(age * 60));
            entry.size = size;
        }
        studio.show(|ws, window, cx| {
            for folder in ["Invoices", "Client/Brand", "Screenshots"] {
                ws.pin_favorite(home.join("Documents").join(folder), cx);
            }
            ws.navigate(filex::just_in::location(), NavVia::Other, cx);
            for (file, folder) in [
                ("Downloads/Invoice-2026-12.pdf", "Invoices"),
                ("Desktop/Screenshot 14.02.11.png", "Screenshots"),
                ("Downloads/brand-assets.zip", "Client/Brand"),
            ] {
                (ws.suggested).insert(home.join(file), home.join("Documents").join(folder));
            }
            ws.set_arrivals(found, cx);
            window.focus(&ws.focus_handle, cx);
            ws.move_selection(1, false, cx);
        });
        for (name, theme) in [("dark", ThemeMode::Dark), ("light", ThemeMode::Light)] {
            studio.show(|_, _, cx| {
                cx.set_global(Theme::resolve(
                    theme,
                    WindowAppearance::Dark,
                    AccentColor::Default,
                ));
            });
            studio.shoot(format!("just-in-{name}.png"));
        }
        studio.show(|_, _, cx| cx.set_global(Theme::dark()));
        studio.show(|ws, window, cx| ws.choose_folder_for_selected(window, cx));
        studio
            .cx
            .advance_clock(std::time::Duration::from_millis(500));
        studio.show(|_, _, _| {});
        studio.shoot("just-in-menu.png".into());
        studio.show(|ws, _, cx| {
            ws.close_menu(cx);
            let paths = vec![home.join("Downloads/Invoice-2026-12.pdf")];
            // The temporary home, so no real folder is in the picture.
            ws.user_dirs.insert("home", start.clone());
            ws.pick_filing_folder(paths, cx);
        });
        studio.show(|_, _, _| {});
        studio.shoot("just-in-other.png".into());
        studio.show(|ws, _, cx| ws.picker_cancel(cx));
        // Filed for real would need the files; show what comes after it.
        studio.show(|ws, _, cx| {
            ws.close_menu(cx);
            let to = home.join("Documents/Invoices/Invoice-2026-12.pdf");
            let moved = ops::AppliedOp::Moved {
                from: home.join("Downloads/Invoice-2026-12.pdf"),
                to,
            };
            ws.follow_filing(std::slice::from_ref(&moved), false, cx);
            ws.journal.record(vec![moved]);
            ws.refresh_after_op(cx);
        });
        studio.shoot("just-in-filed.png".into());
        studio.show(|ws, _, cx| ws.set_arrivals(Vec::new(), cx));
        studio.shoot("just-in-empty.png".into());
    }

    #[test]
    #[ignore = "writes pictures for a person to look at"]
    fn shelf() {
        let mut studio = Studio::open();
        let item = |path: &str, is_dir| shelf::ShelfItem {
            path: Path::new("/Users/sam").join(path),
            is_dir,
        };
        studio.show(|ws, _, _| {
            ws.shelf = vec![
                item("Downloads/Invoice-2026-12.pdf", false),
                item("Desktop/Screenshot 14.02.11.png", false),
                item("Documents/Client", true),
                item("Documents/Lease renewal with a long name.docx", false),
            ];
        });
        studio.shoot("shelf-dark.png".into());
        studio.show(|_, _, cx| {
            cx.set_global(Theme::resolve(
                ThemeMode::Light,
                WindowAppearance::Dark,
                AccentColor::Default,
            ));
        });
        studio.shoot("shelf-light.png".into());
    }

    #[test]
    #[ignore = "writes pictures for a person to look at"]
    fn feedback() {
        let mut studio = Studio::open();
        studio.show(|ws, window, cx| ws.open_feedback(window, cx));
        // The dialog fades in once, on its first frames.
        studio
            .cx
            .advance_clock(std::time::Duration::from_millis(500));
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            studio.show(|_, _, cx| {
                cx.set_global(Theme::resolve(
                    mode,
                    WindowAppearance::Dark,
                    AccentColor::Default,
                ));
            });
            studio.shoot(format!("feedback-{mode:?}.png").to_lowercase());
        }
        studio.show(|ws, _, cx| {
            let text = "Search misses files I just renamed.\n\nSteps:\n1. Rename a file \
                        in a synced folder and search for the new name straight away\n\
                        2. Nothing\n3. Wait\n4. It shows up";
            let draft = ws.feedback.as_ref().unwrap();
            draft
                .message
                .update(cx, |input, cx| input.set_text(text, cx));
        });
        studio.shoot("feedback-typed.png".into());
    }

    #[test]
    #[ignore = "writes pictures for a person to look at"]
    fn find_anywhere() {
        let mut studio = Studio::open();
        let panel = studio
            .cx
            .open_window(size(px(640.), px(456.)), |window, cx| {
                cx.new(|cx| anywhere::FindAnywhere::new(window, cx))
            })
            .unwrap();
        let mut shoot = |name: &str, typed: &str, paths: &[&str]| {
            for (theme, mode) in [("dark", ThemeMode::Dark), ("light", ThemeMode::Light)] {
                panel
                    .update(&mut studio.cx, |panel, _, cx| {
                        cx.set_global(Theme::resolve(
                            mode,
                            WindowAppearance::Dark,
                            AccentColor::Default,
                        ));
                        panel
                            .input
                            .update(cx, |input, cx| input.set_text(typed.to_owned(), cx));
                        panel.arrivals = found(paths);
                        cx.notify();
                    })
                    .unwrap();
                studio.cx.run_until_parked();
                panel
                    .update(&mut studio.cx, |panel, _, _| panel.found = found(paths))
                    .unwrap();
                studio
                    .cx
                    .update_window(panel.into(), |_, window, cx| window.draw(cx).clear(cx))
                    .unwrap();
                let shot = studio.cx.capture_screenshot(panel.into()).unwrap();
                studio
                    .shots
                    .push((format!("find-{name}-{theme}.png"), shot));
            }
        };
        shoot(
            "new",
            "",
            &[
                "~/Downloads/Invoice-2026-12.pdf",
                "~/Desktop/Screenshot 14.02.11.png",
                "~/Movies/Exports/final-cut-v3.mp4",
                "~/Downloads/brand-assets.zip",
                "~/Documents/Lease renewal.docx",
            ],
        );
        shoot(
            "typed",
            "invoice",
            &[
                "~/Documents/Invoices",
                "~/Downloads/Invoice-2026-12.pdf",
                "~/Documents/Invoices/Invoice-2026-11.pdf",
                "~/Documents/Invoices/Invoice-2026-10.pdf",
                "~/Documents/Client/Brand/invoice template.docx",
                "~/Documents/Invoices/2025/Invoice-2025-12.pdf",
                "~/Documents/Invoices/2025/Invoice-2025-11.pdf",
                "~/Documents/Invoices/2025/Invoice-2025-10.pdf",
            ],
        );
    }

    #[test]
    #[ignore = "writes pictures for a person to look at"]
    fn tour() {
        let mut studio = Studio::open();
        studio.show(|ws, window, cx| {
            ws.start_onboarding(cx);
            ws.show_live_magic(window, cx);
        });
        // The tour's scenes run on the real clock.
        std::thread::sleep(std::time::Duration::from_millis(1200));
        studio.show(|ws, _, _| ws.magic = Some(delete_plan(83)));
        studio.shoot("tour-magic.png".into());
    }
}

/// The path bar edits the path wherever it is clicked, except on a parent
/// folder's name, which opens that folder.
#[gpui::test]
fn clicking_the_path_bar_edits_it(cx: &mut TestAppContext) {
    let (_dir, home) = home(&["docs/a.txt"]);
    let (workspace, cx) = open(&home, cx);
    let click = |at: Point<Pixels>, cx: &mut VisualTestContext| {
        cx.simulate_click(at, gpui::Modifiers::default());
        cx.run_until_parked();
    };
    let editing = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let input = workspace.read(cx).path_input.clone();
            input.focus_handle(cx).is_focused(window)
        })
    };
    workspace.update(cx, |ws, cx| {
        // Windows never starts the names at Home: have none do so.
        ws.user_dirs = Default::default();
        ws.navigate(home.join("docs"), NavVia::Other, cx);
    });
    cx.run_until_parked();
    let bar = cx.debug_bounds("location-field").unwrap();
    let inset = gpui::point(px(4.), px(4.));
    // The empty run after the names, and the very corners.
    for at in [
        gpui::point(bar.right() - px(40.), bar.center().y),
        bar.origin + inset,
        bar.bottom_right() - inset,
    ] {
        assert!(!editing(cx));
        click(at, cx);
        assert!(editing(cx), "a click at {at:?} in {bar:?}");
        cx.update(|window, cx| workspace.update(cx, |ws, cx| ws.cancel_path(window, cx)));
        cx.run_until_parked();
    }
    // The drive, "…", the parent, and the folder itself.
    assert!(cx.debug_bounds("crumb-4").is_none());
    let parent = cx.debug_bounds("crumb-2").unwrap();
    click(parent.center(), cx);
    assert!(!editing(cx));
    workspace.read_with(cx, |ws, _| assert_eq!(ws.cwd, home));
}

/// The rows the index would have found for `paths`.
fn arrivals(paths: &[PathBuf]) -> Vec<Entry> {
    paths
        .iter()
        .map(|path| Entry {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path: path.clone(),
            is_dir: false,
            size: 1,
            modified: Some(std::time::SystemTime::now()),
            is_hidden: false,
            badge: None,
        })
        .collect()
}

/// Files leave the Just in page as they are put away, from the keyboard, and
/// undo puts the file back on disk.
#[gpui::test]
fn new_files_are_filed_from_the_just_in_page(cx: &mut TestAppContext) {
    let (_dir, home) = home(&["docs/", "in/a.pdf", "in/b.pdf", "in/c.pdf"]);
    let found = arrivals(&["a.pdf", "b.pdf", "c.pdf"].map(|name| home.join("in").join(name)));
    let (workspace, cx) = open(&home, cx);
    workspace.update_in(cx, |ws, window, cx| {
        ws.pin_favorite(home.join("docs"), cx);
        ws.navigate(filex::just_in::location(), NavVia::Other, cx);
        ws.set_arrivals(found, cx);
        window.focus(&ws.focus_handle, cx);
        ws.move_selection(1, false, cx);
        // Not a folder: none of these may touch the disk.
        ws.new_folder_named(Some("new".into()), cx);
        ws.start_rename(window, cx);
        assert!(ws.renaming.is_none());
        ws.activate_selected(window, cx);
        assert!(ws.context_menu.is_some());
        ws.menu_key(menus::MenuKey::Confirm, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(names(&workspace, cx), ["b.pdf", "c.pdf"]);
    assert!(home.join("docs/a.pdf").exists());
    workspace.update(cx, |ws, cx| {
        assert_eq!(ws.selection.lead(), Some(0), "ready for the next one");
        assert!(ws.at_just_in());
        assert_eq!(ws.watched_dir, None);
        assert_eq!(ws.path_input.read(cx).text(), filex::just_in::LABEL);
        assert!(ws.filed.contains(&home.join("docs/a.pdf")));
        // "Keep Here" takes the file off the list and leaves it alone.
        let keep = vec![home.join("in/b.pdf")];
        ws.run_filing(menu_model::Command::KeepHere, keep, &[], cx);
    });
    assert_eq!(names(&workspace, cx), ["c.pdf"]);
    assert!(home.join("in/b.pdf").exists());

    workspace.update(cx, |ws, cx| ws.undo_last(cx));
    cx.run_until_parked();
    assert!(home.join("in/a.pdf").exists());
    workspace.read_with(cx, |ws, _| {
        assert!(!ws.filed.contains(&home.join("in/a.pdf")), "new again");
        assert!(ws.at_just_in());
    });
}

/// Filing two files alike teaches Filex where the next ones go; then Enter
/// files one, and "Put Away" the rest as a single action to undo.
#[gpui::test]
fn files_go_where_ones_like_them_went(cx: &mut TestAppContext) {
    let names_in = ["Bill-3.pdf", "Bill-4.pdf", "Trip-3.jpg", "odd.txt"];
    let (_dir, home) = home(&["bills/", "trips/"]);
    for name in names_in
        .iter()
        .chain(&["Bill-1.pdf", "Bill-2.pdf", "Trip-1.jpg", "Trip-2.jpg"])
    {
        std::fs::write(home.join(name), b"x").unwrap();
    }
    let (workspace, cx) = open(&home, cx);
    for (name, folder) in [
        ("Bill-1.pdf", "bills"),
        ("Bill-2.pdf", "bills"),
        ("Trip-1.jpg", "trips"),
        ("Trip-2.jpg", "trips"),
    ] {
        workspace.update(cx, |ws, cx| {
            ws.drop_onto(home.join(folder), vec![home.join(name)], ClipMode::Cut, cx)
        });
        cx.run_until_parked();
    }
    let found = arrivals(&names_in.map(|name| home.join(name)));
    workspace.update_in(cx, |ws, window, cx| {
        ws.suggested = super::just_in::suggest_folders(&ws.habits, &found);
        assert_eq!(ws.suggested.len(), 3, "nothing is known about odd.txt");
        ws.navigate(filex::just_in::location(), NavVia::Other, cx);
        ws.set_arrivals(found, cx);
        window.focus(&ws.focus_handle, cx);
        ws.move_selection(1, false, cx);
        ws.activate_selected(window, cx);
        assert!(ws.context_menu.is_none(), "no need to ask");
    });
    cx.run_until_parked();
    assert!(home.join("bills/Bill-3.pdf").exists());
    workspace.update(cx, |ws, cx| ws.put_away(ws.suggested_arrivals(), cx));
    cx.run_until_parked();
    assert_eq!(names(&workspace, cx), ["odd.txt"]);
    assert!(home.join("bills/Bill-4.pdf").exists() && home.join("trips/Trip-3.jpg").exists());
    workspace.update(cx, |ws, cx| ws.undo_last(cx));
    cx.run_until_parked();
    assert!(home.join("Bill-4.pdf").exists() && home.join("Trip-3.jpg").exists());
    assert!(home.join("bills/Bill-3.pdf").exists());

    // A file with no known place still asks.
    workspace.update_in(cx, |ws, window, cx| {
        ws.selection.select_one(0);
        ws.activate_selected(window, cx);
        assert!(ws.context_menu.is_some());
    });
}

/// Files gathered from two folders are moved together to a third, as one
/// action, and the shelf empties; copying keeps them for the next folder.
#[gpui::test]
fn the_shelf_gathers_files_and_puts_them_down_together(cx: &mut TestAppContext) {
    let (_dir, home) = home(&["one/a.txt", "two/b.txt", "two/c.txt", "out/", "more/"]);
    let (workspace, cx) = open(&home, cx);
    let shelf = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        workspace.read_with(cx, |ws, _| {
            let names: Vec<String> = ws.shelf.iter().map(|item| leaf(&item.path)).collect();
            names.join(" ")
        })
    };
    workspace.update(cx, |ws, cx| ws.load_dir(&home.join("one"), cx));
    cx.run_until_parked();
    workspace.update_in(cx, |ws, window, cx| {
        window.focus(&ws.focus_handle, cx);
        ws.selection.select_one(0);
    });
    cx.simulate_keystrokes("s");
    assert_eq!(shelf(cx), "a.txt");
    assert!(cx.debug_bounds("shelf").is_some());
    workspace.update(cx, |ws, cx| {
        let two = home.join("two");
        ws.add_to_shelf(vec![two.join("b.txt"), two.join("gone.txt")], cx);
        ws.add_to_shelf(vec![two.join("b.txt")], cx);
        ws.navigate(home.join("more"), NavVia::Other, cx);
        ws.shelf_to_here(ClipMode::Copy, cx);
    });
    assert_eq!(shelf(cx), "a.txt b.txt");
    assert!(home.join("one/a.txt").exists());
    // `b.txt` landed on the shelf after the copy above was asked for.
    assert_eq!(names(&workspace, cx), ["a.txt"]);

    workspace.update(cx, |ws, cx| {
        ws.navigate(home.join("out"), NavVia::Other, cx);
        ws.shelf_to_here(ClipMode::Cut, cx);
    });
    assert_eq!(shelf(cx), "");
    assert_eq!(names(&workspace, cx), ["a.txt", "b.txt"]);
    assert!(cx.debug_bounds("shelf").is_none());
    workspace.update(cx, |ws, cx| ws.undo_last(cx));
    cx.run_until_parked();
    assert!(home.join("one/a.txt").exists() && home.join("two/b.txt").exists());

    // Nowhere to put anything down on a page that isn't a folder.
    workspace.update(cx, |ws, cx| {
        ws.add_to_shelf(vec![home.join("two/c.txt")], cx);
        ws.navigate(filex::just_in::location(), NavVia::Other, cx);
    });
    cx.run_until_parked();
    workspace.update(cx, |ws, cx| ws.shelf_to_here(ClipMode::Cut, cx));
    assert_eq!(shelf(cx), "c.txt");
}

/// Dragging a file offers the empty shelf as a place to drop it, and only
/// while the drag lasts.
#[gpui::test]
fn a_dragged_file_can_be_dropped_on_the_empty_shelf(cx: &mut TestAppContext) {
    let (_dir, home) = home(&["a.txt", "b.txt"]);
    let (workspace, cx) = open(&home, cx);
    let row = workspace.read_with(cx, |ws, _| {
        let list = ws.browse_scroll.0.borrow().base_handle.bounds();
        list.origin + gpui::point(px(60.), px(12.))
    });
    assert!(cx.debug_bounds("shelf-hint").is_none());
    let none = gpui::Modifiers::default();
    cx.simulate_mouse_down(row, MouseButton::Left, none);
    for step in [px(20.), px(60.)] {
        cx.simulate_mouse_move(row + gpui::point(step, step), MouseButton::Left, none);
        cx.run_until_parked();
    }
    let hint = cx.debug_bounds("shelf-hint").expect("a place to drop it");
    cx.simulate_mouse_move(hint.center(), MouseButton::Left, none);
    cx.simulate_mouse_up(hint.center(), MouseButton::Left, none);
    cx.run_until_parked();
    assert!(cx.debug_bounds("shelf-hint").is_none());
    workspace.read_with(cx, |ws, _| {
        assert_eq!(ws.shelf.len(), 1, "{:?}", ws.shelf);
        assert_eq!(ws.shelf[0].path, home.join("a.txt"));
    });
}

/// The find-anywhere panel from the keyboard: arrows go round the list,
/// Escape clears what was typed and then closes it, and with no window and no
/// system shortcut held, that ends the app as before.
#[gpui::test]
fn the_find_panel_works_from_the_keyboard(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(Theme::dark());
        shortcuts::install(&Default::default(), cx);
        assert!(!anywhere::stays_running(cx));
        // Only the browsing process ever takes the shortcut.
        let settings = filex::settings::Settings {
            find_anywhere: true,
            ..Default::default()
        };
        anywhere::sync(&settings, cx);
        assert!(!anywhere::stays_running(cx));
    });
    let (panel, cx) = cx.add_window_view(anywhere::FindAnywhere::new);
    panel.update(cx, |panel, cx| {
        panel.arrivals = found(&["/in/a.pdf", "/in/b.pdf"]);
        cx.notify();
    });
    cx.run_until_parked();
    let selected = |cx: &VisualTestContext| panel.read_with(cx, |panel, _| panel.selected);
    cx.simulate_keystrokes("down");
    assert_eq!(selected(cx), 1);
    cx.simulate_keystrokes("down");
    assert_eq!(selected(cx), 0);
    cx.simulate_keystrokes("up");
    assert_eq!(selected(cx), 1);
    // The search itself waits for a pause in typing, so nothing is asked here.
    cx.simulate_input("bill");
    panel.read_with(cx, |panel, cx| {
        assert_eq!(panel.input.read(cx).text(), "bill");
        assert!(panel.rows(cx).is_empty() && panel.selected == 0);
    });
    cx.simulate_keystrokes("escape");
    panel.read_with(cx, |panel, cx| assert_eq!(panel.rows(cx).len(), 2));
    assert_eq!(cx.windows().len(), 1);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.windows().is_empty());
}

fn found(paths: &[&str]) -> Vec<anywhere::Found> {
    (paths.iter())
        .map(|path| anywhere::Found {
            path: path.into(),
            is_dir: !path.contains('.'),
            place: Path::new(path).parent().unwrap().display().to_string(),
        })
        .collect()
}

/// "Other Folder…" browses in Filex itself, not the system's dialog, and
/// goes back to the page whether it is answered or not.
#[gpui::test]
fn other_folder_is_chosen_in_the_same_window(cx: &mut TestAppContext) {
    let (_dir, home) = home(&["docs/deep/", "in/a.pdf", "in/b.pdf"]);
    let found = arrivals(&["a.pdf", "b.pdf"].map(|name| home.join("in").join(name)));
    let (workspace, cx) = open(&home, cx);
    let ask = |ws: &mut Workspace, cx: &mut Context<Workspace>| {
        let paths = vec![home.join("in/b.pdf")];
        ws.run_filing(menu_model::Command::MoveToOther, paths, &[], cx);
    };
    workspace.update(cx, |ws, cx| {
        ws.navigate(filex::just_in::location(), NavVia::Other, cx);
        ws.set_arrivals(found, cx);
        ask(ws, cx);
        ws.navigate(home.join("in"), NavVia::Other, cx);
    });
    cx.run_until_parked();
    assert!(names(&workspace, cx).is_empty(), "only folders are offered");
    workspace.update(cx, |ws, cx| {
        ws.picker_cancel(cx);
        assert!(ws.picker.is_none() && ws.at_just_in());
        assert_eq!(ws.selection.lead(), Some(1), "still on that file");
        assert_eq!(ws.history_back, std::slice::from_ref(&home));
        // Going to another tab gives up on it as well.
        ask(ws, cx);
        ws.open_tab(home.clone(), cx);
        assert!(ws.picker.is_none());
        ws.activate_tab(0, cx);
        assert!(ws.at_just_in());

        ask(ws, cx);
        ws.navigate(home.join("docs/deep"), NavVia::Other, cx);
    });
    cx.run_until_parked();
    workspace.update(cx, |ws, cx| ws.picker_confirm(None, cx));
    cx.run_until_parked();
    assert!(home.join("docs/deep/b.pdf").exists());
    assert_eq!(names(&workspace, cx), ["a.pdf"]);
}

/// A server in memory, signed in to and on screen.
#[cfg(debug_assertions)]
mod server {
    use super::*;
    use filex::remote::fake::{FakeFs, Node};

    fn file(bytes: &[u8]) -> Node {
        Node::File(bytes.into())
    }

    fn server(host: &str) -> (FakeFs, PathBuf) {
        let fake = FakeFs::default();
        let root = fake.serve(host);
        fake.put("/site", Node::Dir);
        fake.put("/site/index.html", file(b"<p>"));
        fake.put("/readme.md", file(b"hi"));
        (fake, root)
    }

    fn visit(workspace: &Entity<Workspace>, path: &Path, cx: &mut VisualTestContext) {
        workspace.update(cx, |ws, cx| {
            ws.navigate(path.to_path_buf(), NavVia::Other, cx)
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn is_browsed_like_a_folder(cx: &mut TestAppContext) {
        let (fake, root) = server("browse.flow");
        let (_dir, home) = home(&["a.txt"]);
        let (workspace, cx) = open(&home, cx);
        visit(&workspace, &root, cx);
        assert_eq!(names(&workspace, cx), ["site", "readme.md"]);
        workspace.update(cx, |ws, cx| {
            assert_eq!(ws.watched_dir, None, "nothing local to watch");
            assert!(!format!("{:?}", ws.recents).contains("browse.flow"));
            assert_eq!(ws.path_input.read(cx).text(), "sftp://test@browse.flow/");
            ws.set_drives(Vec::new(), cx);
            assert!(ws.drives.iter().any(|drive| drive.path == root));
            ws.go_up(cx);
            assert_eq!(ws.cwd, root, "a server's root is the top");
            ws.new_folder_named(Some("new".into()), cx);
        });
        cx.run_until_parked();
        assert_eq!(fake.get("/new"), Some(Node::Dir));
        workspace.update(cx, |ws, cx| ws.undo_last(cx));
        cx.run_until_parked();
        assert_eq!(fake.get("/new"), None);

        // Signing out leaves the folder that is going away.
        workspace.update(cx, |ws, cx| ws.disconnect_drive(root.clone(), cx));
        cx.run_until_parked();
        workspace.update(cx, |ws, cx| {
            assert!(!is_remote(&ws.cwd), "{:?}", ws.cwd);
            ws.set_drives(Vec::new(), cx);
            assert!(!ws.drives.iter().any(|drive| drive.path == root));
        });
    }

    #[gpui::test]
    fn deleting_there_always_asks_and_is_for_good(cx: &mut TestAppContext) {
        let (fake, root) = server("delete.flow");
        let (_dir, home) = home(&["a.txt"]);
        let (workspace, cx) = open(&home, cx);
        visit(&workspace, &root, cx);
        workspace.update(cx, |ws, cx| {
            ws.update_settings(cx, |s| s.confirm_delete = false);
            ws.request_delete(vec![root.join("site")], "“site”".into(), false, cx);
            assert!(ws.delete_prompt.as_ref().is_some_and(|p| p.permanent));
            ws.resolve_delete(true, cx);
        });
        cx.run_until_parked();
        assert_eq!(fake.get("/site/index.html"), None);
        assert_eq!(names(&workspace, cx), ["readme.md"]);
    }

    /// Dragging moves within a disk; between a server and this computer
    /// that would delete the original, so it copies.
    #[gpui::test]
    fn drops_across_machines_copy(cx: &mut TestAppContext) {
        let (fake, root) = server("drop.flow");
        let (_dir, home) = home(&["a.txt", "in/"]);
        let (workspace, cx) = open(&home, cx);
        workspace.update(cx, |ws, cx| {
            let (site, inbox) = (root.join("site"), home.join("in"));
            ws.drop_onto(inbox, vec![site.clone()], ClipMode::Cut, cx);
            ws.drop_onto(site, vec![home.join("a.txt")], ClipMode::Cut, cx);
            // On one server it is a move.
            ws.drop_onto(
                root.join("site"),
                vec![root.join("readme.md")],
                ClipMode::Cut,
                cx,
            );
        });
        cx.run_until_parked();
        assert!(home.join("in/site/index.html").is_file());
        assert!(home.join("a.txt").is_file());
        assert_eq!(fake.get("/site/a.txt"), Some(file(b"x")));
        assert!(fake.get("/site/index.html").is_some());
        assert_eq!(fake.get("/readme.md"), None);
        assert!(fake.get("/site/readme.md").is_some());
    }

    /// The index doesn't reach servers, so "this folder" matches the names
    /// listed, and what it finds can be acted on.
    #[gpui::test]
    fn searching_this_folder_filters_the_listing(cx: &mut TestAppContext) {
        let (_fake, root) = server("search.flow");
        let (_dir, home) = home(&["a.txt"]);
        let (workspace, cx) = open(&home, cx);
        visit(&workspace, &root, cx);
        workspace.update(cx, |ws, cx| {
            ws.search_scope = SearchScope::CurrentDir;
            ws.query = "READ".into();
            ws.run_search(cx);
            let found: Vec<_> = ws.results.iter().map(|r| r.target.clone()).collect();
            assert_eq!(found, [root.join("readme.md")]);
            assert!(ws.validate_search_paths(&found, cx));
        });
    }

    #[gpui::test]
    fn an_edited_copy_is_offered_back(cx: &mut TestAppContext) {
        let (fake, root) = server("edit.flow");
        let (dir, home) = home(&["a.txt"]);
        let (workspace, cx) = open(&home, cx);
        let remote = root.join("readme.md");
        let copy =
            remote::copies::OpenCopy::download_into(dir.path(), &remote, &Default::default());
        let copy = copy.unwrap();
        let local = copy.local.clone();
        let check = |cx: &mut VisualTestContext| {
            workspace.update(cx, |ws, cx| ws.check_edited_copies(cx));
            cx.run_until_parked();
            workspace.read_with(cx, |ws, _| ws.edited_prompt.is_some())
        };
        workspace.update(cx, |ws, _| ws.open_copies.push(copy));
        assert!(!check(cx), "untouched");

        std::fs::write(&local, b"declined").unwrap();
        assert!(check(cx));
        workspace.update(cx, |ws, cx| ws.resolve_edited(false, cx));
        assert!(!check(cx), "asked once per edit");
        assert_eq!(fake.get("/readme.md"), Some(file(b"hi")));

        std::fs::write(&local, b"accepted this").unwrap();
        assert!(check(cx));
        workspace.update(cx, |ws, cx| ws.resolve_edited(true, cx));
        cx.run_until_parked();
        assert_eq!(fake.get("/readme.md"), Some(file(b"accepted this")));
        assert!(!check(cx));
    }

    /// A folder from an earlier session says what is wrong instead of
    /// listing nothing.
    #[gpui::test]
    fn an_unreachable_server_shows_an_error(cx: &mut TestAppContext) {
        let (_dir, home) = home(&["a.txt"]);
        let (workspace, cx) = open(&home, cx);
        // Nothing listens on port 1; no user name, so no keychain either.
        let url = remote::RemoteUrl::parse("ftp://127.0.0.1:1/x").unwrap();
        visit(&workspace, &url.server.root(), cx);
        workspace.read_with(cx, |ws, _| {
            assert!(ws.load_error.is_some() && ws.entries.is_empty())
        });
    }
}

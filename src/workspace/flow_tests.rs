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

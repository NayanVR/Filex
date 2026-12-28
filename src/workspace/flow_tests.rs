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

//! One registry drives keyboard settings, persisted overrides, and live bindings.
use super::*;
use std::collections::BTreeMap;

pub struct Shortcut {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub default: &'static str,
    pub aliases: &'static [&'static str],
    pub in_editor: bool,
    action: fn() -> Box<dyn gpui::Action>,
}

pub fn catalog() -> Vec<Shortcut> {
    let mac = cfg!(target_os = "macos");
    macro_rules! entry {
        ($id:expr, $label:expr, $group:literal, $key:expr, $aliases:expr, $editor:expr, $action:expr) => {
            Shortcut {
                id: $id,
                label: $label,
                group: $group,
                default: $key,
                aliases: $aliases,
                in_editor: $editor,
                action: || Box::new($action),
            }
        };
    }
    vec![
        entry!(
            "search",
            "Focus search",
            "Navigation",
            if mac { "cmd-k" } else { "ctrl-k" },
            if mac {
                &["cmd-f", "/"]
            } else {
                &["ctrl-f", "/"]
            },
            true,
            FocusSearch
        ),
        entry!(
            anywhere::SHORTCUT,
            "Find files from any app",
            "Navigation",
            if mac { "alt-shift-space" } else { "ctrl-alt-f" },
            &[],
            true,
            FindFromAnywhere
        ),
        entry!(
            "magic",
            "Magic mode",
            "Navigation",
            if mac { "cmd-j" } else { "ctrl-j" },
            &[],
            true,
            ToggleMagic
        ),
        entry!(
            "apply_plan",
            "Apply Magic plan",
            "Selection & files",
            if mac { "cmd-enter" } else { "ctrl-enter" },
            &[],
            true,
            ApplyPlan
        ),
        entry!(
            "location",
            "Edit path",
            "Navigation",
            if mac { "cmd-l" } else { "ctrl-l" },
            &[],
            true,
            FocusPath
        ),
        entry!(
            "back",
            "Go back",
            "Navigation",
            if mac { "cmd-[" } else { "alt-left" },
            &[],
            true,
            GoBack
        ),
        entry!(
            "forward",
            "Go forward",
            "Navigation",
            if mac { "cmd-]" } else { "alt-right" },
            &[],
            true,
            GoForward
        ),
        entry!(
            "parent",
            "Parent folder",
            "Navigation",
            if mac { "cmd-up" } else { "alt-up" },
            &[],
            true,
            GoUp
        ),
        entry!(
            "refresh",
            "Refresh folder",
            "Navigation",
            if mac { "cmd-r" } else { "ctrl-r" },
            &["f5"],
            true,
            Refresh
        ),
        entry!(
            "previous",
            "Previous item",
            "Selection & files",
            "up",
            &[],
            true,
            SelectPrevious
        ),
        entry!(
            "next",
            "Next item",
            "Selection & files",
            "down",
            &[],
            true,
            SelectNext
        ),
        entry!(
            "extend_previous",
            "Extend selection up",
            "Selection & files",
            "shift-up",
            &[],
            true,
            ExtendPrevious
        ),
        entry!(
            "extend_next",
            "Extend selection down",
            "Selection & files",
            "shift-down",
            &[],
            true,
            ExtendNext
        ),
        entry!(
            "page_up",
            "Page up",
            "Selection & files",
            "pageup",
            &[],
            true,
            PageUp
        ),
        entry!(
            "page_down",
            "Page down",
            "Selection & files",
            "pagedown",
            &[],
            true,
            PageDown
        ),
        entry!(
            "open",
            "Open selected item",
            "Selection & files",
            "enter",
            &[],
            true,
            OpenSelected
        ),
        entry!(
            "select_all",
            "Select all files",
            "Selection & files",
            if mac { "cmd-a" } else { "ctrl-a" },
            &[],
            false,
            search_input::SelectAll
        ),
        entry!(
            "copy",
            "Copy files",
            "Selection & files",
            if mac { "cmd-c" } else { "ctrl-c" },
            &[],
            false,
            search_input::Copy
        ),
        entry!(
            "cut",
            "Cut files",
            "Selection & files",
            if mac { "cmd-x" } else { "ctrl-x" },
            &[],
            false,
            search_input::Cut
        ),
        entry!(
            "paste",
            "Paste files",
            "Selection & files",
            if mac { "cmd-v" } else { "ctrl-v" },
            &[],
            false,
            search_input::Paste
        ),
        entry!(
            "rename",
            "Rename selected item",
            "Selection & files",
            "f2",
            &[],
            false,
            RenameSelected
        ),
        entry!(
            "copy_path",
            "Copy as path",
            "Selection & files",
            // Finder's "Copy as Pathname" is ⌥⌘C; Explorer's is Ctrl+Shift+C.
            if mac { "cmd-alt-c" } else { "ctrl-shift-c" },
            &[],
            false,
            CopyAsPath
        ),
        entry!(
            "properties",
            menu_model::PROPERTIES_LABEL,
            "Selection & files",
            // ⌘I already toggles the details panel on macOS, which is what
            // Properties shows there; ⌥⌘I is Finder's inspector.
            if mac { "cmd-alt-i" } else { "alt-enter" },
            &[],
            false,
            ShowProperties
        ),
        // As in the platform's file manager: Delete moves to the Recycle
        // Bin / Trash (Explorer also takes Ctrl+D), Shift+Delete deletes
        // for good; Finder uses ⌘⌫ and ⌥⌘⌫.
        entry!(
            "trash",
            menu_model::DELETE_LABEL,
            "Selection & files",
            if mac { "cmd-backspace" } else { "delete" },
            if cfg!(windows) { &["ctrl-d"] } else { &[] },
            false,
            DeleteSelected
        ),
        entry!(
            "delete_permanently",
            "Delete permanently",
            "Selection & files",
            if mac {
                "cmd-alt-backspace"
            } else {
                "shift-delete"
            },
            &[],
            false,
            DeletePermanently
        ),
        entry!(
            "shelf",
            "Add to shelf",
            "Selection & files",
            "s",
            &[],
            false,
            AddToShelf
        ),
        entry!(
            "undo",
            "Undo file operation",
            "Selection & files",
            if mac { "cmd-z" } else { "ctrl-z" },
            &[],
            false,
            Undo
        ),
        entry!(
            "view",
            "Switch list / grid",
            "View",
            "v",
            &[],
            false,
            ToggleView
        ),
        entry!(
            "new_folder",
            "New folder",
            "Selection & files",
            if mac { "cmd-shift-n" } else { "ctrl-shift-n" },
            &[],
            false,
            NewFolderHere
        ),
        entry!(
            "zoom_in",
            "Larger icons",
            "View",
            if mac { "cmd-=" } else { "ctrl-=" },
            &[],
            false,
            ZoomIn
        ),
        entry!(
            "zoom_out",
            "Smaller icons",
            "View",
            if mac { "cmd--" } else { "ctrl--" },
            &[],
            false,
            ZoomOut
        ),
        entry!(
            "preview",
            "Toggle details",
            "View",
            if mac { "cmd-i" } else { "ctrl-i" },
            &["p"],
            true,
            TogglePreview
        ),
        #[cfg(any(target_os = "macos", windows))]
        entry!(
            "quick_look",
            "Preview selected files",
            "View",
            "space",
            &[],
            false,
            QuickLook
        ),
        entry!(
            "settings",
            "Open settings",
            "View",
            if mac { "cmd-," } else { "ctrl-," },
            &[],
            true,
            ToggleSettings
        ),
        entry!(
            "keyboard",
            "Keyboard settings",
            "View",
            "shift-/",
            &["?"],
            false,
            ToggleShortcuts
        ),
        entry!(
            "new_tab",
            "New tab",
            "Tabs & window",
            if mac { "cmd-t" } else { "ctrl-t" },
            &[],
            true,
            NewTab
        ),
        entry!(
            "close_tab",
            "Close tab",
            "Tabs & window",
            if mac { "cmd-w" } else { "ctrl-w" },
            &[],
            true,
            CloseTab
        ),
        entry!(
            "next_tab",
            "Next tab",
            "Tabs & window",
            "ctrl-tab",
            &[],
            true,
            NextTab
        ),
        entry!(
            "previous_tab",
            "Previous tab",
            "Tabs & window",
            "ctrl-shift-tab",
            &[],
            true,
            PrevTab
        ),
        entry!(
            "quit",
            "Quit filex",
            "Tabs & window",
            if mac { "cmd-q" } else { "ctrl-q" },
            &[],
            true,
            Quit
        ),
    ]
}

pub fn active_keys(spec: &Shortcut, overrides: &BTreeMap<String, String>) -> Vec<String> {
    match overrides.get(spec.id) {
        Some(key) => {
            if key.is_empty() {
                vec![]
            } else {
                vec![key.clone()]
            }
        }
        None => std::iter::once(spec.default)
            .chain(spec.aliases.iter().copied())
            .map(str::to_owned)
            .collect(),
    }
}

/// The OS whose conventions keystrokes are parsed and written in
/// (`secondary` is cmd on macOS, ctrl elsewhere).
pub(super) const HOST_OS: gpui::OperatingSystem = if cfg!(target_os = "macos") {
    gpui::OperatingSystem::Mac
} else if cfg!(target_os = "windows") {
    gpui::OperatingSystem::Windows
} else {
    gpui::OperatingSystem::Linux
};

fn normalize(chord: &str) -> Result<String, String> {
    if chord.split_whitespace().count() != 1 {
        return Err("Use one key combination.".into());
    }
    gpui::Keystroke::parse_with_os(chord, HOST_OS)
        .map(|k| k.unparse(HOST_OS))
        .map_err(|_| "That key combination isn’t supported.".into())
}

pub fn validate(
    id: &str,
    chord: &str,
    overrides: &BTreeMap<String, String>,
) -> Result<String, String> {
    let normalized = normalize(chord)?;
    let key =
        gpui::Keystroke::parse_with_os(&normalized, HOST_OS).map_err(|_| "Unsupported shortcut")?;
    if matches!(
        key.key.as_str(),
        "escape" | "shift" | "control" | "alt" | "cmd" | "platform" | "fn"
    ) {
        return Err("Escape cancels editing. Choose another combination.".into());
    }
    if !key.modifiers.modified()
        && matches!(key.key.as_str(), "backspace" | "delete" | "tab" | "space")
        && !(id == "quick_look" && key.key == "space")
    {
        return Err("This key is reserved for editing and navigation.".into());
    }
    if id == anywhere::SHORTCUT {
        anywhere::hotkey(&normalized)?;
    }
    let specs = catalog();
    let Some(spec) = specs.iter().find(|s| s.id == id) else {
        return Err("Unknown shortcut.".into());
    };
    for other in specs.iter().filter(|s| s.id != id) {
        if active_keys(other, overrides)
            .iter()
            .any(|k| normalize(k).ok().as_ref() == Some(&normalized))
        {
            return Err(format!("Already used by {}.", other.label));
        }
    }
    // File commands retain standard editing keys only in their own default mapping.
    // A remap must never consume Copy, Paste, or caret movement in a text field.
    let own_default = normalize(spec.default).ok().as_ref() == Some(&normalized);
    let editing = if cfg!(target_os = "macos") {
        &[
            "cmd-a",
            "cmd-c",
            "cmd-x",
            "cmd-v",
            "cmd-z",
            "cmd-backspace",
            "cmd-left",
            "cmd-right",
            "alt-left",
            "alt-right",
            "alt-backspace",
        ][..]
    } else {
        &[
            "ctrl-a",
            "ctrl-c",
            "ctrl-x",
            "ctrl-v",
            "ctrl-z",
            "ctrl-left",
            "ctrl-right",
            "ctrl-backspace",
            "ctrl-delete",
        ][..]
    };
    if !own_default
        && editing
            .iter()
            .any(|k| normalize(k).ok().as_ref() == Some(&normalized))
    {
        return Err("Reserved for text editing. Add a different modifier or key.".into());
    }
    Ok(normalized)
}

pub fn bindings(overrides: &BTreeMap<String, String>, cx: &App) -> Vec<KeyBinding> {
    let mut output = vec![];
    for spec in catalog() {
        // Invalid hand-edited settings fall back to the default instead of panicking.
        let keys = if let Some(custom) = overrides.get(spec.id) {
            if custom.is_empty() {
                vec![]
            } else if validate(spec.id, custom, overrides).is_ok() {
                vec![custom.clone()]
            } else {
                active_keys(&spec, &BTreeMap::new())
            }
        } else {
            active_keys(&spec, overrides)
        };
        for key in keys {
            let Ok(stroke) = gpui::Keystroke::parse_with_os(&key, HOST_OS) else {
                continue;
            };
            let text_key = !stroke.modifiers.control
                && !stroke.modifiers.platform
                && !stroke.modifiers.alt
                && !matches!(
                    stroke.key.as_str(),
                    "up" | "down" | "pageup" | "pagedown" | "enter" | "f5"
                );
            let context = if !spec.in_editor || text_key {
                "Workspace && !Settings && !SearchInput && !DialogButton"
            } else if matches!(
                spec.id,
                "search" | "location" | "magic" | "settings" | "quit" | "new_tab" | "close_tab"
            ) {
                "Workspace && !Settings && !DialogButton"
            } else {
                "Workspace && !Settings && !PathInput && !DialogButton"
            };
            if let Ok(binding) = KeyBinding::load(
                &key,
                (spec.action)(),
                Some(
                    gpui::KeyBindingContextPredicate::parse(context)
                        .expect("static context")
                        .into(),
                ),
                false,
                None,
                cx,
            ) {
                output.push(binding);
            }
        }
    }
    output.push(KeyBinding::new(
        "enter",
        SubmitPath,
        Some("PathInput && !Settings"),
    ));
    output.push(KeyBinding::new(
        "escape",
        CancelPath,
        Some("PathInput && !Settings"),
    ));
    output.push(KeyBinding::new(
        "escape",
        search_input::ClearInput,
        Some("Workspace && !SearchInput && !PathInput && !Settings"),
    ));
    // Plain Enter is a new line in a text area.
    output.push(KeyBinding::new(
        if cfg!(target_os = "macos") {
            "cmd-enter"
        } else {
            "ctrl-enter"
        },
        OpenSelected,
        Some("TextArea"),
    ));
    let panel = Some(anywhere::KEY_CONTEXT);
    output.push(KeyBinding::new("up", MenuPrev, panel));
    output.push(KeyBinding::new("down", MenuNext, panel));
    output.push(KeyBinding::new("enter", MenuConfirm, panel));
    output.push(KeyBinding::new(anywhere::REVEAL_KEY, RevealFound, panel));
    let quit = if cfg!(target_os = "macos") {
        "cmd-q"
    } else {
        "ctrl-q"
    };
    output.push(KeyBinding::new(quit, Quit, panel));
    let dialog = Some(crate::ui::modal::KEY_CONTEXT);
    output.push(KeyBinding::new("tab", FocusNextField, dialog));
    output.push(KeyBinding::new("shift-tab", FocusPreviousField, dialog));
    // An open context menu holds focus; its context is deeper than
    // `Workspace`, so these win over list navigation while it's up. Not
    // remappable: they mirror the OS's own menu keys.
    let menu = Some("ContextMenu");
    output.push(KeyBinding::new("up", MenuPrev, menu));
    output.push(KeyBinding::new("down", MenuNext, menu));
    output.push(KeyBinding::new("left", MenuLeft, menu));
    output.push(KeyBinding::new("right", MenuRight, menu));
    output.push(KeyBinding::new("enter", MenuConfirm, menu));
    output.push(KeyBinding::new("space", MenuConfirm, menu));
    output.push(KeyBinding::new("escape", MenuDismiss, menu));
    output
}

pub fn install(overrides: &BTreeMap<String, String>, cx: &mut App) {
    cx.clear_key_bindings();
    let bindings = bindings(overrides, cx);
    cx.bind_keys(bindings);
    search_input::keymap::bind_keys(cx);
}

/// A chord as the platform writes it: "Ctrl+Shift+C" on Windows and
/// Linux, "⌘⇧C" on macOS (modifier symbols run together, in Apple's
/// ⌃⌥⇧⌘ order).
pub fn label(chord: &str) -> String {
    label_for(chord, cfg!(target_os = "macos"))
}

fn label_for(chord: &str, mac: bool) -> String {
    let Ok(key) = gpui::Keystroke::parse_with_os(chord, HOST_OS) else {
        return chord.to_owned();
    };
    let mut parts: Vec<String> = vec![];
    let m = &key.modifiers;
    let mods: [(bool, &str, &str); 4] = [
        (m.control, "⌃", "Ctrl"),
        (m.alt, "⌥", "Alt"),
        (m.shift, "⇧", "Shift"),
        (m.platform, "⌘", "Super"),
    ];
    for (held, mac_sym, name) in mods {
        if held {
            parts.push(if mac { mac_sym } else { name }.to_owned());
        }
    }
    parts.push(match key.key.as_str() {
        "up" => "↑".into(),
        "down" => "↓".into(),
        "pageup" => "Page Up".into(),
        "pagedown" => "Page Down".into(),
        "left" => "←".into(),
        "right" => "→".into(),
        "enter" => if mac { "↩" } else { "Enter" }.into(),
        "backspace" => if mac { "⌫" } else { "Backspace" }.into(),
        "escape" => "Esc".into(),
        "tab" => "Tab".into(),
        "delete" => "Delete".into(),
        "space" => "Space".into(),
        _ => key.key.to_uppercase(),
    });
    parts.join(if mac { "" } else { "+" })
}

/// Whether `spec` matches the Keyboard settings search: every word of
/// `query` must appear (case-insensitively) in the action's name, its
/// group, or one of its current keys as the platform writes them ("ctrl",
/// "f2", "shift+delete"). An empty query matches everything.
pub fn matches_search(spec: &Shortcut, overrides: &BTreeMap<String, String>, query: &str) -> bool {
    let keys: Vec<String> = active_keys(spec, overrides)
        .iter()
        .map(|chord| label(chord))
        .collect();
    let haystack = format!("{} {} {}", spec.label, spec.group, keys.join(" ")).to_lowercase();
    query
        .split_whitespace()
        .all(|word| haystack.contains(&word.to_lowercase()))
}

pub fn hint(id: &str, overrides: &BTreeMap<String, String>) -> String {
    catalog()
        .iter()
        .find(|s| s.id == id)
        .and_then(|s| active_keys(s, overrides).first().cloned())
        .map(|s| label(&s))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn quick_look_space_is_only_bound_outside_text_editing_and_settings() {
        let overrides = BTreeMap::new();
        assert_eq!(
            actions_for("space", &["Workspace"], &overrides),
            vec!["filex::QuickLook"]
        );
        for contexts in [
            vec!["Workspace", "SearchInput"],
            vec!["Workspace", "PathInput", "SearchInput"],
            vec!["Workspace", "Settings"],
        ] {
            assert!(actions_for("space", &contexts, &overrides).is_empty());
        }
        assert!(validate("quick_look", "space", &overrides).is_ok());
        assert!(validate("search", "space", &overrides).is_err());
        assert_eq!(label("space"), "Space");
    }

    /// Windows follows File Explorer: Delete (and Ctrl+D) send to the
    /// Recycle Bin, Shift+Delete deletes for good. Regression: the trash
    /// was on Ctrl+Delete. Neither fires while typing in a text field.
    #[cfg(windows)]
    #[test]
    fn delete_keys_match_file_explorer() {
        let none = BTreeMap::new();
        assert_eq!(active_keys(&spec("trash"), &none), ["delete", "ctrl-d"]);
        assert_eq!(spec("trash").label, "Delete");
        assert_eq!(
            active_keys(&spec("delete_permanently"), &none),
            ["shift-delete"]
        );
        for chord in ["delete", "shift-delete"] {
            let in_list = actions_for(chord, &["Workspace"], &none);
            assert!(
                in_list.iter().any(|a| a.starts_with("filex::Delete")),
                "{chord}: {in_list:?}"
            );
            // In a text field the key edits text instead.
            let typing = actions_for(chord, &["Workspace", "SearchInput"], &none);
            assert!(
                !typing.iter().any(|a| a.starts_with("filex::Delete")),
                "{chord} must stay a text-editing key: {typing:?}"
            );
        }
    }

    #[test]
    fn labels_follow_each_platforms_convention() {
        assert_eq!(label_for("ctrl-shift-c", false), "Ctrl+Shift+C");
        assert_eq!(label_for("alt-left", false), "Alt+←");
        assert_eq!(label_for("ctrl-i", false), "Ctrl+I");
        assert_eq!(label_for("cmd-shift-c", true), "⇧⌘C");
        assert_eq!(label_for("alt-enter", true), "⌥↩");
        assert_eq!(label_for("alt-enter", false), "Alt+Enter");
        assert_eq!(label_for("space", false), "Space");
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn quick_look_can_be_disabled_or_remapped_without_taking_text_keys() {
        let mut overrides = BTreeMap::from([("quick_look".into(), String::new())]);
        assert!(actions_for("space", &["Workspace"], &overrides).is_empty());
        overrides.insert("quick_look".into(), "cmd-y".into());
        assert!(validate("quick_look", "cmd-y", &overrides).is_ok());
        assert!(actions_for("space", &["Workspace"], &overrides).is_empty());
        assert_eq!(
            actions_for("cmd-y", &["Workspace"], &overrides),
            vec!["filex::QuickLook"]
        );
        assert!(actions_for("cmd-y", &["Workspace", "SearchInput"], &overrides).is_empty());
    }
    fn actions_for(
        chord: &str,
        contexts: &[&str],
        overrides: &BTreeMap<String, String>,
    ) -> Vec<String> {
        let cx = gpui::TestAppContext::single();
        let mut all_bindings = cx.update(|cx| bindings(overrides, cx));
        all_bindings.extend(search_input::keymap::key_bindings());
        let keymap = gpui::Keymap::new(all_bindings);
        let contexts: Vec<_> = contexts
            .iter()
            .map(|s| gpui::KeyContext::parse(s).unwrap())
            .collect();
        keymap
            .bindings_for_input(
                &[gpui::Keystroke::parse_with_os(chord, HOST_OS).unwrap()],
                &contexts,
            )
            .0
            .iter()
            .map(|b| b.action().name().to_string())
            .collect()
    }
    #[test]
    fn path_submission_and_cancel_have_dedicated_actions() {
        let contexts = &["Workspace", "PathInput", "SearchInput"];
        assert_eq!(
            actions_for("escape", contexts, &BTreeMap::new()),
            vec!["filex::CancelPath"]
        );
        assert_eq!(
            actions_for("enter", contexts, &BTreeMap::new()),
            vec!["filex::SubmitPath"]
        );
    }

    #[test]
    fn enter_types_a_line_in_a_text_area_and_the_modifier_submits() {
        let contexts = &["Workspace Dialog", "SearchInput TextArea"];
        let first = |chord| actions_for(chord, contexts, &BTreeMap::new())[0].clone();
        assert_eq!(first("enter"), "search_input::Newline");
        assert_eq!(first("up"), "search_input::Up");
        let submit = if cfg!(target_os = "macos") {
            "cmd-enter"
        } else {
            "ctrl-enter"
        };
        assert_eq!(first(submit), "filex::OpenSelected");
    }

    #[test]
    fn clearing_and_resetting_a_shortcut_updates_its_bindings() {
        let mut overrides = BTreeMap::from([("search".into(), String::new())]);
        assert!(actions_for("/", &["Workspace"], &overrides).is_empty());
        overrides.remove("search");
        assert!(
            actions_for("/", &["Workspace"], &overrides)
                .iter()
                .any(|a| a.ends_with("FocusSearch"))
        );
    }

    #[test]
    fn command_k_searches_even_while_editing_a_path() {
        let key = if cfg!(target_os = "macos") {
            "cmd-k"
        } else {
            "ctrl-k"
        };
        assert!(
            actions_for(
                key,
                &["Workspace", "PathInput", "SearchInput"],
                &BTreeMap::new()
            )
            .iter()
            .any(|a| a.ends_with("FocusSearch"))
        );
    }
    #[test]
    fn remapping_removes_old_binding_and_aliases() {
        let overrides = BTreeMap::from([("search".into(), "ctrl-alt-s".into())]);
        assert!(
            actions_for("ctrl-alt-s", &["Workspace"], &overrides)
                .iter()
                .any(|a| a.ends_with("FocusSearch"))
        );
        assert!(
            !actions_for("/", &["Workspace"], &overrides)
                .iter()
                .any(|a| a.ends_with("FocusSearch"))
        );
    }
    #[test]
    fn settings_recording_and_text_entry_do_not_trigger_file_shortcuts() {
        for context in [
            vec!["Workspace", "Settings"],
            vec!["Workspace", "SearchInput"],
        ] {
            assert!(actions_for("v", &context, &BTreeMap::new()).is_empty());
        }
    }
    #[test]
    fn duplicate_and_reserved_shortcuts_are_rejected() {
        assert!(
            validate("search", "v", &BTreeMap::new())
                .unwrap_err()
                .contains("Switch list")
        );
        assert!(validate("search", "escape", &BTreeMap::new()).is_err());
        assert!(validate("search", "ctrl-k ctrl-l", &BTreeMap::new()).is_err());
    }
    fn spec(id: &str) -> Shortcut {
        catalog()
            .into_iter()
            .find(|s| s.id == id)
            .expect("in the catalog")
    }

    #[test]
    fn shortcut_search_matches_name_group_and_keys() {
        let none = BTreeMap::new();
        let rename = spec("rename");
        assert!(matches_search(&rename, &none, ""));
        assert!(matches_search(&rename, &none, "RENAME"));
        assert!(matches_search(&rename, &none, "selection"));
        assert!(matches_search(&rename, &none, "f2"));
        // Every word must match somewhere.
        assert!(matches_search(&rename, &none, "rename f2"));
        assert!(!matches_search(&rename, &none, "rename tab"));
        assert!(!matches_search(&rename, &none, "zoom"));
    }

    /// A remapped shortcut is found by its new keys, not the default.
    #[test]
    fn shortcut_search_follows_overrides() {
        let rename = spec("rename");
        let remapped = BTreeMap::from([("rename".to_owned(), "f6".to_owned())]);
        assert!(matches_search(&rename, &remapped, "f6"));
        assert!(!matches_search(&rename, &remapped, "f2"));
    }

    #[test]
    fn invalid_persisted_shortcuts_do_not_panic() {
        let overrides = BTreeMap::from([("search".into(), "bad-key-sequence".into())]);
        let cx = gpui::TestAppContext::single();
        assert!(!cx.update(|cx| bindings(&overrides, cx)).is_empty());
    }
}

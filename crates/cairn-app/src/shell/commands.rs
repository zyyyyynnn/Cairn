// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Keyboard command vocabulary for the main window.
//!
//! Each desktop command is modelled once as a GPUI Action and bound once to its key here. The
//! window root owns the `on_action` handlers, so a menu item, a chrome button and the keyboard all
//! reach the same owner method. Handlers therefore fire for *any* focused descendant, not only
//! when the search box happens to hold focus.
//!
//! ## Design notes
//! - `RESULTS_CONTEXT` scopes `left`, `right`, `home`, `end`, `delete`, `f2` and `alt-space` to the focused result table: a window-scoped Action resolves before the query box's own key handler and would take the caret keys away.
//! - `WINDOW_CONTROL_CONTEXT` binds enter and space to `NoAction` so a focused caption button activates through its own click handler instead of also running the window-scoped `enter` (open the selected result).
//! - `KeyBindingEntry` keeps the key table as data so the advertised shortcut, the action it reaches and its context can be read and compared without a running application.
//! - `KeyBindingEntry.shortcut` is spelled exactly as the accesskit announcement spells it.
//! - `key_bindings` is the single definition of every window key; the shortcuts a control advertises and the keymap are both checked against it.
//! - `init_keymap` runs once during bootstrap, before any window or menu is built, because `Keymap` reads the bindings as they are installed.

use gpui_kit::gpui::*;

pub const WINDOW_CONTEXT: &str = "Cairn";

pub const RESULTS_CONTEXT: &str = "CairnResults";

pub const WINDOW_CONTROL_CONTEXT: &str = "CairnWindowControl";

actions!(
    cairn,
    [
        SelectPreviousRow,
        SelectNextRow,
        OpenSelected,
        RevealSelectedLocation,
        CopyFullPaths,
        CopyFileNames,
        CopyTextOrPaths,
        PasteQueryText,
        UndoQueryText,
        RedoQueryText,
        CutQueryText,
        SelectAll,
        EscapeQuery,
        FocusSearchBox,
        ToggleCaseSensitive,
        ToggleWholeWord,
        ToggleMatchPath,
        ToggleRegex,
        CycleFilterCategory,
        OpenFileMenu,
        OpenEditMenu,
        OpenViewMenu,
        OpenSearchMenu,
        OpenIndexMenu,
        OpenSettingsMenu,
        OpenHelpMenu,
        ShowProperties,
        DeleteSelected,
        RenameSelected,
        PreviewSnippet,
        RestoreSelected,
        RestoreAll,
        ScrollTableLeft,
        ScrollTableRight,
        ScrollTableStart,
        ScrollTableEnd,
        NavigateBack,
        NavigateForward,
        ToggleSidebar,
        NewSearchTab,
        CloseCurrentTab,
        NextTab,
        PreviousTab,
        OpenSettingsTab,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        SortByName,
        SortByLocation,
        SortBySize,
        SortByDateModified,
        SortByDateCreated,
        SortByExtension,
    ]
);

pub struct KeyBindingEntry {
    pub shortcut: &'static str,
    pub action: &'static str,
    pub context: &'static str,
    binding: KeyBinding,
}

fn bind<A: Action>(shortcut: &'static str, action: A, context: &'static str) -> KeyBindingEntry {
    KeyBindingEntry {
        shortcut,
        action: A::name_for_type(),
        context,
        binding: KeyBinding::new(shortcut, action, Some(context)),
    }
}

pub fn key_bindings() -> Vec<KeyBindingEntry> {
    vec![
        bind("up", SelectPreviousRow, WINDOW_CONTEXT),
        bind("down", SelectNextRow, WINDOW_CONTEXT),
        bind("enter", OpenSelected, WINDOW_CONTEXT),
        bind("ctrl-enter", RevealSelectedLocation, WINDOW_CONTEXT),
        bind("ctrl-shift-c", CopyFullPaths, WINDOW_CONTEXT),
        bind("ctrl-shift-n", CopyFileNames, WINDOW_CONTEXT),
        bind("ctrl-c", CopyTextOrPaths, WINDOW_CONTEXT),
        bind("ctrl-insert", CopyTextOrPaths, WINDOW_CONTEXT),
        bind("ctrl-v", PasteQueryText, WINDOW_CONTEXT),
        bind("shift-insert", PasteQueryText, WINDOW_CONTEXT),
        bind("ctrl-x", CutQueryText, WINDOW_CONTEXT),
        bind("shift-delete", CutQueryText, WINDOW_CONTEXT),
        bind("ctrl-z", UndoQueryText, WINDOW_CONTEXT),
        bind("ctrl-y", RedoQueryText, WINDOW_CONTEXT),
        bind("ctrl-shift-z", RedoQueryText, WINDOW_CONTEXT),
        bind("ctrl-a", SelectAll, WINDOW_CONTEXT),
        bind("escape", EscapeQuery, WINDOW_CONTEXT),
        bind("ctrl-f", FocusSearchBox, WINDOW_CONTEXT),
        bind("f3", FocusSearchBox, WINDOW_CONTEXT),
        bind("alt-d", FocusSearchBox, WINDOW_CONTEXT),
        bind("ctrl-i", ToggleCaseSensitive, WINDOW_CONTEXT),
        bind("ctrl-b", ToggleWholeWord, WINDOW_CONTEXT),
        bind("ctrl-u", ToggleMatchPath, WINDOW_CONTEXT),
        bind("ctrl-r", ToggleRegex, WINDOW_CONTEXT),
        bind("alt-p", CycleFilterCategory, WINDOW_CONTEXT),
        bind("alt-f", OpenFileMenu, WINDOW_CONTEXT),
        bind("alt-e", OpenEditMenu, WINDOW_CONTEXT),
        bind("alt-,", OpenSettingsMenu, WINDOW_CONTEXT),
        bind("alt-s", OpenSearchMenu, WINDOW_CONTEXT),
        bind("alt-i", OpenIndexMenu, WINDOW_CONTEXT),
        bind("alt-v", OpenViewMenu, WINDOW_CONTEXT),
        bind("alt-h", OpenHelpMenu, WINDOW_CONTEXT),
        bind("alt-enter", ShowProperties, WINDOW_CONTEXT),
        bind("alt-left", NavigateBack, WINDOW_CONTEXT),
        bind("alt-right", NavigateForward, WINDOW_CONTEXT),
        bind("ctrl-\\", ToggleSidebar, WINDOW_CONTEXT),
        bind("ctrl-t", NewSearchTab, WINDOW_CONTEXT),
        bind("ctrl-w", CloseCurrentTab, WINDOW_CONTEXT),
        bind("ctrl-tab", NextTab, WINDOW_CONTEXT),
        bind("ctrl-shift-tab", PreviousTab, WINDOW_CONTEXT),
        bind("ctrl-,", OpenSettingsTab, WINDOW_CONTEXT),
        bind("ctrl-1", SortByName, WINDOW_CONTEXT),
        bind("ctrl-2", SortByLocation, WINDOW_CONTEXT),
        bind("ctrl-3", SortBySize, WINDOW_CONTEXT),
        bind("ctrl-4", SortByDateModified, WINDOW_CONTEXT),
        bind("ctrl-5", SortByDateCreated, WINDOW_CONTEXT),
        bind("ctrl-6", SortByExtension, WINDOW_CONTEXT),
        bind("ctrl-=", ZoomIn, WINDOW_CONTEXT),
        bind("ctrl-+", ZoomIn, WINDOW_CONTEXT),
        bind("ctrl--", ZoomOut, WINDOW_CONTEXT),
        bind("ctrl-_", ZoomOut, WINDOW_CONTEXT),
        bind("ctrl-0", ResetZoom, WINDOW_CONTEXT),
        bind("left", ScrollTableLeft, RESULTS_CONTEXT),
        bind("right", ScrollTableRight, RESULTS_CONTEXT),
        bind("home", ScrollTableStart, RESULTS_CONTEXT),
        bind("end", ScrollTableEnd, RESULTS_CONTEXT),
        bind("delete", DeleteSelected, RESULTS_CONTEXT),
        bind("f2", RenameSelected, RESULTS_CONTEXT),
        bind("alt-space", PreviewSnippet, RESULTS_CONTEXT),
        bind("enter", NoAction {}, WINDOW_CONTROL_CONTEXT),
        bind("space", NoAction {}, WINDOW_CONTROL_CONTEXT),
    ]
}

pub fn init_keymap(cx: &mut App) {
    let entries = key_bindings();
    let mut claimed: std::collections::HashMap<(&'static str, &'static str), &'static str> =
        std::collections::HashMap::new();
    for entry in &entries {
        if let Some(previous) = claimed.insert((entry.shortcut, entry.context), entry.action) {
            panic!(
                "{} is bound twice in {}: {} and {}",
                entry.shortcut, entry.context, previous, entry.action
            );
        }
    }
    cx.bind_keys(entries.into_iter().map(|entry| entry.binding));
}

#[cfg(test)]
mod keymap_table {
    use super::{
        DeleteSelected, KeyBindingEntry, PreviewSnippet, RESULTS_CONTEXT, RenameSelected,
        ScrollTableEnd, ScrollTableLeft, ScrollTableRight, ScrollTableStart, WINDOW_CONTEXT,
        key_bindings,
    };
    use gpui_kit::gpui::Action as _;

    fn results_region_bindings() -> Vec<(&'static str, &'static str)> {
        key_bindings()
            .into_iter()
            .filter(|entry| entry.context == RESULTS_CONTEXT)
            .map(|entry| (entry.shortcut, entry.action))
            .collect()
    }

    #[test]
    fn results_region_includes_delete_selected() {
        let derived = results_region_bindings();
        let expected = vec![
            ("left", ScrollTableLeft::name_for_type()),
            ("right", ScrollTableRight::name_for_type()),
            ("home", ScrollTableStart::name_for_type()),
            ("end", ScrollTableEnd::name_for_type()),
            ("delete", DeleteSelected::name_for_type()),
            ("f2", RenameSelected::name_for_type()),
            ("alt-space", PreviewSnippet::name_for_type()),
        ];
        assert_eq!(
            derived, expected,
            "the derived results bindings must keep the full baseline key set"
        );
        assert!(
            derived.contains(&("delete", DeleteSelected::name_for_type())),
            "derived results bindings must include the DeleteSelected binding: {derived:?}"
        );
        assert!(
            key_bindings().iter().any(|entry| entry.shortcut == "delete"
                && entry.action == DeleteSelected::name_for_type()
                && entry.context == RESULTS_CONTEXT),
            "the DeleteSelected key binding itself is missing from the results context"
        );
    }

    #[test]
    fn the_table_keys_are_bound_only_to_the_results_region() {
        let bindings = key_bindings();
        for (keystroke, action_name) in results_region_bindings() {
            let matching: Vec<&KeyBindingEntry> = bindings
                .iter()
                .filter(|entry| entry.shortcut == keystroke && entry.action == action_name)
                .collect();
            assert_eq!(
                matching.len(),
                1,
                "{keystroke} must reach {action_name} from exactly one binding, found {}",
                matching.len()
            );
            assert_eq!(
                matching[0].context, RESULTS_CONTEXT,
                "{keystroke} is scoped to something other than {RESULTS_CONTEXT}, which takes it \
                 away from the query box"
            );
        }
    }

    #[test]
    fn the_window_context_does_not_rebind_the_table_keys() {
        let bindings = key_bindings();
        for (keystroke, _) in results_region_bindings() {
            let in_window = bindings
                .iter()
                .any(|entry| entry.shortcut == keystroke && entry.context == WINDOW_CONTEXT);
            assert!(
                !in_window,
                "{keystroke} is bound in the window context, so it answers wherever focus sits"
            );
        }
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Keyboard command vocabulary for the main window (SPEC UI-03).
//!
//! Each desktop command is modelled once as a GPUI Action and bound once to its key here. The
//! window root owns the `on_action` handlers, so a menu item, a chrome button and the keyboard all
//! reach the same owner method. Handlers therefore fire for *any* focused descendant, not only
//! when the search box happens to hold focus.

use gpui_kit::gpui::*;

/// Key context carried by the main window root. Bindings are scoped to it so an overlay can
/// override a key later without editing this table.
pub const WINDOW_CONTEXT: &str = "Cairn";

/// Key context carried by the result table region, and present only while that region holds focus.
///
/// The keys bound here belong to the table alone. `left`, `right`, `home` and `end` are the query
/// box's text-editing keys — the box is where the window's focus normally sits — so a window-scoped
/// binding would take them away from the caret: a keystroke resolves to an Action before it reaches
/// the focused element's own key handler, and an Action handler stops propagation by default.
/// Scoping them to the region is what lets the box keep them while the table still answers the
/// keyboard (SPEC UI-03; Design Guides *Interaction states*: "Match familiar desktop shortcuts" and
/// the Accessibility checklist's "every action is reachable and operable by keyboard").
pub const RESULTS_CONTEXT: &str = "CairnResults";

/// Key context carried by the platform caption buttons. Enter and Space are consumed here so the
/// focused caption activates itself through its own click handler instead of also running the
/// window-scoped `enter` command (open the selected result) while it has focus.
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

/// One key the window binds.
///
/// The table is data rather than a sequence of calls, so the announcement a control makes and the
/// dispatch the key performs can be read without a running application: the shortcut, the action
/// it reaches and the context it is scoped to are all in one place.
pub struct KeyBindingEntry {
    /// The keystroke, spelled the way the accesskit announcement spells it.
    pub shortcut: &'static str,
    /// The action the key dispatches.
    pub action: &'static str,
    /// The key context the binding is scoped to.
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

/// Every key the window binds, with the action and the context each one is scoped to.
///
/// This table is the one place a key is defined. A control that advertises a shortcut and the
/// keymap that dispatches it are compared through it, so neither side has to be read as source
/// text to be checked.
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

/// Binds every SPEC UI-03 key to its action. Call once during bootstrap, before any window or menu
/// is built: `Keymap` reads the bindings when they are installed.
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

/// The keys that belong to the result table region alone, with the action each must resolve to. Used
/// by the keymap regression tests, which check that the region answers them and that the window —
/// where the query box sits — does not.
#[cfg(test)]
pub fn results_region_bindings() -> Vec<(&'static str, &'static str)> {
    vec![
        ("left", ScrollTableLeft::name_for_type()),
        ("right", ScrollTableRight::name_for_type()),
        ("home", ScrollTableStart::name_for_type()),
        ("end", ScrollTableEnd::name_for_type()),
        ("f2", RenameSelected::name_for_type()),
        ("alt-space", PreviewSnippet::name_for_type()),
    ]
}

#[cfg(test)]
mod keymap_table {
    use super::{
        KeyBindingEntry, RESULTS_CONTEXT, ResetZoom, SortByDateCreated, SortByDateModified,
        SortByExtension, SortByLocation, SortByName, SortBySize, ToggleSidebar, ToggleWholeWord,
        WINDOW_CONTEXT, ZoomIn, ZoomOut, key_bindings, results_region_bindings,
    };
    use gpui_kit::gpui::Action;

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

    #[test]
    fn every_bound_shortcut_is_a_keystroke_the_platform_can_read() {
        for entry in key_bindings() {
            assert!(
                gpui_kit::gpui::Keystroke::parse(entry.shortcut).is_ok(),
                "{shortcut} is not a keystroke the platform can read",
                shortcut = entry.shortcut
            );
        }
    }

    #[test]
    fn global_sort_shortcuts_map_the_sortable_keys() {
        let bindings = key_bindings();
        for (keystroke, action) in [
            ("ctrl-1", SortByName::name_for_type()),
            ("ctrl-2", SortByLocation::name_for_type()),
            ("ctrl-3", SortBySize::name_for_type()),
            ("ctrl-4", SortByDateModified::name_for_type()),
            ("ctrl-5", SortByDateCreated::name_for_type()),
            ("ctrl-6", SortByExtension::name_for_type()),
        ] {
            let matching: Vec<&KeyBindingEntry> = bindings
                .iter()
                .filter(|entry| entry.shortcut == keystroke)
                .collect();
            assert_eq!(
                matching.len(),
                1,
                "{keystroke} must reach exactly one action, found {}",
                matching.len()
            );
            assert_eq!(matching[0].action, action);
            assert_eq!(
                matching[0].context, WINDOW_CONTEXT,
                "sorting answers wherever focus sits, like the header click it mirrors"
            );
        }
    }

    #[test]
    fn sidebar_toggle_and_ui_zoom_are_bound() {
        let bindings = key_bindings();
        assert!(bindings.iter().any(|entry| {
            entry.shortcut == "ctrl-\\"
                && entry.context == WINDOW_CONTEXT
                && entry.action == ToggleSidebar::name_for_type()
        }));
        assert!(bindings.iter().any(|entry| {
            entry.shortcut == "ctrl-b"
                && entry.context == WINDOW_CONTEXT
                && entry.action == ToggleWholeWord::name_for_type()
        }));
        for (key, action) in [
            ("ctrl-=", ZoomIn::name_for_type()),
            ("ctrl-+", ZoomIn::name_for_type()),
            ("ctrl--", ZoomOut::name_for_type()),
            ("ctrl-_", ZoomOut::name_for_type()),
            ("ctrl-0", ResetZoom::name_for_type()),
        ] {
            assert!(bindings.iter().any(|entry| {
                entry.shortcut == key && entry.context == WINDOW_CONTEXT && entry.action == action
            }));
        }
    }
}

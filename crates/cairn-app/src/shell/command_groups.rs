// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Commands the result row context menu can run, listed once so the menu reaches the
//! same owner method the keyboard already reaches and cannot disagree about what a
//! command is.
//!
//! This module holds no behaviour and no translated text. A [`GroupCommand`] names a
//! window command; the view runs it through the same owner method the keyboard reaches,
//! and reads its label through Fluent at the call site.
//!
//! ## Design notes
//! - `ZoomPreset` exposes only three named sizes; the value is the ratio the theme stores, and the keyboard zoom step lands on the same band, so no surface shows a free number.
//! - `ZoomPreset::nearest` maps a persisted or stepped zoom onto the closest allowed size, so an out-of-band value still lands on a named size.
//! - `GroupCommand::label_key` reuses the result context menu's messages so one action never carries two wordings.
//! - `GroupCommand::action` returns the keymap Action that owns the command so the hint comes from the keymap instead of a repeated keystroke.
//! - `shortcut` derives hints from `key_bindings` because `PopupMenu` resolves a row's hint from its Action binding; the test helper asserts the command model and the keymap agree.

use crate::shell::commands::{
    CopyFileNames, CopyFullPaths, DeleteSelected, OpenSelected, RenameSelected, RestoreSelected,
    RevealSelectedLocation, SelectAll, ShowProperties, SortByDateCreated, SortByDateModified,
    SortByExtension, SortByLocation, SortByName, SortBySize,
};
use crate::table::columns::SortColumn;
use gpui_kit::gpui::Action;

pub trait SortByAction {
    const COLUMN: SortColumn;
}

macro_rules! sort_by_action {
    ($action:ty, $column:expr) => {
        impl SortByAction for $action {
            const COLUMN: SortColumn = $column;
        }
    };
}

sort_by_action!(SortByName, SortColumn::Name);
sort_by_action!(SortByLocation, SortColumn::Path);
sort_by_action!(SortBySize, SortColumn::Size);
sort_by_action!(SortByDateModified, SortColumn::DateModified);
sort_by_action!(SortByDateCreated, SortColumn::DateCreated);
sort_by_action!(SortByExtension, SortColumn::Extension);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomPreset {
    Compact,
    Standard,
    Relaxed,
}

impl ZoomPreset {
    pub const ALL: [ZoomPreset; 3] = [
        ZoomPreset::Compact,
        ZoomPreset::Standard,
        ZoomPreset::Relaxed,
    ];

    pub const fn value(self) -> f32 {
        match self {
            ZoomPreset::Compact => 0.9,
            ZoomPreset::Standard => 1.0,
            ZoomPreset::Relaxed => 1.1,
        }
    }

    pub fn nearest(zoom: f32) -> ZoomPreset {
        Self::ALL
            .into_iter()
            .min_by(|left, right| {
                (zoom - left.value())
                    .abs()
                    .partial_cmp(&(zoom - right.value()).abs())
                    .unwrap_or(core::cmp::Ordering::Equal)
            })
            .unwrap_or(ZoomPreset::Standard)
    }

    pub fn step_up(zoom: f32) -> ZoomPreset {
        match Self::nearest(zoom) {
            ZoomPreset::Compact => ZoomPreset::Standard,
            ZoomPreset::Standard | ZoomPreset::Relaxed => ZoomPreset::Relaxed,
        }
    }

    pub fn step_down(zoom: f32) -> ZoomPreset {
        match Self::nearest(zoom) {
            ZoomPreset::Relaxed => ZoomPreset::Standard,
            ZoomPreset::Standard | ZoomPreset::Compact => ZoomPreset::Compact,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupCommand {
    OpenSelected,
    RenameSelected,
    RestoreSelected,
    RevealLocation,
    ShowProperties,
    DeleteSelected,
    CopyPaths,
    CopyNames,
    SelectAll,
}

impl GroupCommand {
    pub fn label_key(self) -> &'static str {
        match self {
            GroupCommand::OpenSelected => "ctx_open",
            GroupCommand::RenameSelected => "ctx_rename",
            GroupCommand::RestoreSelected => "ctx_restore",
            GroupCommand::RevealLocation => "ctx_open_path",
            GroupCommand::ShowProperties => "ctx_properties",
            GroupCommand::DeleteSelected => "ctx_delete",
            GroupCommand::CopyPaths => "ctx_copy_path",
            GroupCommand::CopyNames => "ctx_copy_name",
            GroupCommand::SelectAll => "edit_select_all",
        }
    }

    pub fn action(self) -> Option<Box<dyn Action>> {
        match self {
            GroupCommand::OpenSelected => Some(Box::new(OpenSelected)),
            GroupCommand::RenameSelected => Some(Box::new(RenameSelected)),
            GroupCommand::RestoreSelected => Some(Box::new(RestoreSelected)),
            GroupCommand::RevealLocation => Some(Box::new(RevealSelectedLocation)),
            GroupCommand::CopyPaths => Some(Box::new(CopyFullPaths)),
            GroupCommand::CopyNames => Some(Box::new(CopyFileNames)),
            GroupCommand::ShowProperties => Some(Box::new(ShowProperties)),
            GroupCommand::DeleteSelected => Some(Box::new(DeleteSelected)),
            GroupCommand::SelectAll => Some(Box::new(SelectAll)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ZoomPreset;
    use crate::app::test_support::{GroupCommandTestExt, all_commands};
    use crate::shell::i18n::I18nManager;
    use cairn_ui::theme::{MAX_ZOOM, MIN_ZOOM};

    #[test]
    fn every_command_resolves_to_text_in_both_locales() {
        let commands = all_commands();
        assert!(
            commands.len() >= 9,
            "only {} commands are listed",
            commands.len()
        );
        for command in &commands {
            for locale in ["zh-CN", "en-US"] {
                let i18n = I18nManager::new(locale);
                let key = command.label_key();
                let text = i18n
                    .try_text(key)
                    .unwrap_or_else(|| panic!("{key:?} ({command:?}) has no {locale} message"));
                assert!(
                    !text.trim().is_empty() && text != key,
                    "{key} would render its raw id in {locale}"
                );
                assert!(
                    !crate::app::test_support::label_carries_mnemonic(&text),
                    "{key} would show a mnemonic character as visible text: {text}"
                );
            }
        }
    }

    #[test]
    fn every_command_dispatches_as_an_action() {
        for command in all_commands() {
            assert!(
                command.action().is_some(),
                "{command:?} must dispatch through its keymap Action"
            );
        }
    }

    #[test]
    fn command_keys_are_parseable_keystrokes() {
        use gpui_kit::gpui::Keystroke;

        for command in all_commands() {
            let Some(key) = command.shortcut() else {
                continue;
            };
            assert!(
                command.action().is_some(),
                "{command:?} promises {key} but has no Action"
            );
            let parsed =
                Keystroke::parse(key).unwrap_or_else(|_| panic!("{key} is not a keystroke"));
            assert!(
                !parsed.modifiers.alt || key == "alt-enter",
                "{command:?} holds an Alt key reserved for window chrome, not a command"
            );
        }
    }

    #[test]
    fn the_zoom_presets_cover_the_band_and_step_evenly() {
        assert_eq!(ZoomPreset::ALL.len(), 3);
        assert_eq!(ZoomPreset::Compact.value(), MIN_ZOOM);
        assert_eq!(ZoomPreset::Standard.value(), 1.0);
        assert_eq!(ZoomPreset::Relaxed.value(), MAX_ZOOM);
        assert_eq!(ZoomPreset::nearest(0.75), ZoomPreset::Compact);
        assert_eq!(ZoomPreset::nearest(1.25), ZoomPreset::Relaxed);
        assert_eq!(ZoomPreset::nearest(1.0), ZoomPreset::Standard);
        assert_eq!(
            ZoomPreset::step_up(ZoomPreset::Compact.value()),
            ZoomPreset::Standard
        );
        assert_eq!(
            ZoomPreset::step_up(ZoomPreset::Standard.value()),
            ZoomPreset::Relaxed
        );
        assert_eq!(
            ZoomPreset::step_up(ZoomPreset::Relaxed.value()),
            ZoomPreset::Relaxed
        );
        assert_eq!(
            ZoomPreset::step_down(ZoomPreset::Relaxed.value()),
            ZoomPreset::Standard
        );
        assert_eq!(
            ZoomPreset::step_down(ZoomPreset::Standard.value()),
            ZoomPreset::Compact
        );
        assert_eq!(
            ZoomPreset::step_down(ZoomPreset::Compact.value()),
            ZoomPreset::Compact
        );
    }
}

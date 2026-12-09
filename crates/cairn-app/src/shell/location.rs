// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Location capabilities and UI/command policy shared across the application shell.

use crate::app::CairnApp;
use crate::search::QueryToggle;
use crate::shell::command_groups::GroupCommand;
use crate::shell::settings::ColumnSettings;
use crate::table::columns::{SortColumn, SortColumnLabel, TableColumn};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActiveLocation {
    Index,
    RecycleBin,
}

impl ActiveLocation {
    pub(crate) const fn is_index(self) -> bool {
        matches!(self, Self::Index)
    }

    pub(crate) const fn is_recycle_bin(self) -> bool {
        matches!(self, Self::RecycleBin)
    }
}

pub(crate) const INDEX_CONTEXT_COMMANDS: &[GroupCommand] = &[
    GroupCommand::OpenSelected,
    GroupCommand::RenameSelected,
    GroupCommand::RevealLocation,
    GroupCommand::CopyPaths,
    GroupCommand::CopyNames,
    GroupCommand::SelectAll,
    GroupCommand::DeleteSelected,
    GroupCommand::ShowProperties,
];

pub(crate) const RECYCLE_BIN_CONTEXT_COMMANDS: &[GroupCommand] = &[
    GroupCommand::OpenSelected,
    GroupCommand::RestoreSelected,
    GroupCommand::CopyPaths,
    GroupCommand::CopyNames,
    GroupCommand::SelectAll,
    GroupCommand::DeleteSelected,
];

#[derive(Clone, Copy, Debug)]
pub(crate) struct LocationProfile {
    pub(crate) kind: ActiveLocation,
    pub(crate) is_local_listing: bool,
    pub(crate) allows_column_customization: bool,
    pub(crate) preserves_selection_on_chrome_press: bool,
    pub(crate) supports_rename: bool,
    pub(crate) supports_reveal: bool,
    pub(crate) supports_properties_dialog: bool,
    pub(crate) supports_snippets: bool,
    pub(crate) records_nav_history: bool,
    pub(crate) search_placeholder_key: &'static str,
    pub(crate) search_aria_label_key: Option<&'static str>,
}

impl LocationProfile {
    pub(crate) const INDEX: Self = Self {
        kind: ActiveLocation::Index,
        is_local_listing: false,
        allows_column_customization: true,
        preserves_selection_on_chrome_press: false,
        supports_rename: true,
        supports_reveal: true,
        supports_properties_dialog: true,
        supports_snippets: true,
        records_nav_history: true,
        search_placeholder_key: "search_placeholder",
        search_aria_label_key: None,
    };

    pub(crate) const RECYCLE_BIN: Self = Self {
        kind: ActiveLocation::RecycleBin,
        is_local_listing: true,
        allows_column_customization: false,
        preserves_selection_on_chrome_press: true,
        supports_rename: false,
        supports_reveal: false,
        supports_properties_dialog: false,
        supports_snippets: false,
        records_nav_history: false,
        search_placeholder_key: "recycle_bin_filter_placeholder",
        search_aria_label_key: Some("recycle_bin_filter_label"),
    };

    pub(crate) const fn for_location(kind: ActiveLocation) -> &'static Self {
        match kind {
            ActiveLocation::Index => &Self::INDEX,
            ActiveLocation::RecycleBin => &Self::RECYCLE_BIN,
        }
    }

    pub(crate) fn is_column_visible(&self, col: TableColumn, settings: &ColumnSettings) -> bool {
        if col.is_locked() {
            return true;
        }
        if !self.allows_column_customization {
            return matches!(
                col,
                TableColumn::Name
                    | TableColumn::Path
                    | TableColumn::Size
                    | TableColumn::DateModified
            );
        }
        settings.is_column_shown(col)
    }

    pub(crate) const fn supports_sort_column(&self, col: SortColumn) -> bool {
        match self.kind {
            ActiveLocation::Index => true,
            ActiveLocation::RecycleBin => matches!(
                col,
                SortColumn::Name
                    | SortColumn::Path
                    | SortColumn::Size
                    | SortColumn::DateModified
                    | SortColumn::Extension
            ),
        }
    }

    pub(crate) fn column_label_key(&self, col: SortColumn) -> &'static str {
        match self.kind {
            ActiveLocation::Index => col.label_key(),
            ActiveLocation::RecycleBin => col.recycle_bin_label_key(),
        }
    }

    pub(crate) fn command_label_key(&self, command: GroupCommand) -> &'static str {
        match self.kind {
            ActiveLocation::Index => command.label_key(),
            ActiveLocation::RecycleBin => match command {
                GroupCommand::DeleteSelected => "ctx_delete_permanently",
                GroupCommand::CopyPaths => "ctx_copy_original_location",
                _ => command.label_key(),
            },
        }
    }

    pub(crate) const fn supports_query_toggle(&self, toggle: QueryToggle) -> bool {
        match self.kind {
            ActiveLocation::Index => true,
            ActiveLocation::RecycleBin => matches!(toggle, QueryToggle::Case),
        }
    }

    pub(crate) const fn result_context_commands(&self) -> &'static [GroupCommand] {
        match self.kind {
            ActiveLocation::Index => INDEX_CONTEXT_COMMANDS,
            ActiveLocation::RecycleBin => RECYCLE_BIN_CONTEXT_COMMANDS,
        }
    }
}

impl CairnApp {
    pub(crate) fn active_location(&self) -> ActiveLocation {
        if self.recycle_bin.is_open() {
            ActiveLocation::RecycleBin
        } else {
            ActiveLocation::Index
        }
    }

    pub(crate) fn location_profile(&self) -> &'static LocationProfile {
        LocationProfile::for_location(self.active_location())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::modifiers::TextModifier;

    #[test]
    fn context_commands_match_rename_and_restore_capability() {
        assert!(INDEX_CONTEXT_COMMANDS.contains(&GroupCommand::RenameSelected));
        assert!(!RECYCLE_BIN_CONTEXT_COMMANDS.contains(&GroupCommand::RenameSelected));
        assert!(RECYCLE_BIN_CONTEXT_COMMANDS.contains(&GroupCommand::RestoreSelected));
        assert!(!INDEX_CONTEXT_COMMANDS.contains(&GroupCommand::RestoreSelected));
    }

    #[test]
    fn query_toggles_follow_location_policy() {
        let toggles = [
            QueryToggle::Case,
            QueryToggle::WholeWord,
            QueryToggle::MatchPath,
            QueryToggle::Regex,
            QueryToggle::Modifier(TextModifier::Pinyin),
        ];

        for toggle in toggles {
            assert!(
                LocationProfile::INDEX.supports_query_toggle(toggle),
                "index supports {toggle:?}"
            );
            assert_eq!(
                LocationProfile::RECYCLE_BIN.supports_query_toggle(toggle),
                matches!(toggle, QueryToggle::Case),
                "recycle bin policy for {toggle:?}"
            );
        }
    }

    #[test]
    fn is_column_visible_follows_location_profile() {
        use crate::table::columns::OptionalColumn;
        let custom = ColumnSettings {
            show_path: false,
            show_modified: false,
            show_length: true,
            ..Default::default()
        };

        assert!(LocationProfile::INDEX.is_column_visible(TableColumn::Name, &custom));
        assert!(!LocationProfile::INDEX.is_column_visible(TableColumn::Path, &custom));
        assert!(
            LocationProfile::INDEX
                .is_column_visible(TableColumn::Optional(OptionalColumn::Length), &custom)
        );

        assert!(LocationProfile::RECYCLE_BIN.is_column_visible(TableColumn::Path, &custom));
        assert!(LocationProfile::RECYCLE_BIN.is_column_visible(TableColumn::DateModified, &custom));
        assert!(
            !LocationProfile::RECYCLE_BIN
                .is_column_visible(TableColumn::Optional(OptionalColumn::Length), &custom)
        );
    }
}

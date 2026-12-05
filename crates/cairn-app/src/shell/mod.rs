// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Window shell and cross-cutting concerns: theme tokens, localization,
//! accessibility registry, command and menu system, navigation history, Win32
//! OS integration, reveal, timing traces, settings, and the sidebar and status
//! bar views.

pub(crate) mod accessibility;
pub(crate) mod assets;
pub(crate) mod bin_commands;
pub(crate) mod command_groups;
pub(crate) mod commands;
pub(crate) mod dialogs;
pub(crate) mod file_icon;
pub(crate) mod folder_sources;
#[cfg(windows)]
pub(crate) mod hotkey;
pub(crate) mod i18n;
pub(crate) mod index_journal;
pub(crate) mod location;
pub(crate) mod menu_actions;
pub(crate) mod menu_popup;
pub(crate) mod menu_rules;
pub(crate) mod nav_history;
pub(crate) mod os;
pub(crate) mod perf;
pub(crate) mod query_edit;
pub(crate) mod recycle_bin;
pub(crate) mod rename;
pub(crate) mod rename_editor;
pub(crate) mod reveal;
mod selection_actions;
pub(crate) mod settings;
pub(crate) mod settings_actions;
pub(crate) mod sidebar_view;
#[cfg(windows)]
pub(crate) mod single_instance;
pub(crate) mod staged_file;
pub(crate) mod state_view;
pub(crate) mod status_bar;
pub(crate) mod status_bar_view;
pub(crate) mod theme;
pub(crate) mod toast;
#[cfg(windows)]
pub(crate) mod tray;
pub(crate) mod update;
pub(crate) mod volume_alerts;
pub(crate) mod window_resize;

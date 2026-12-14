// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Windows desktop integration and background services of the search application.

pub mod autostart;
pub mod elevation;
pub mod index_settings;
pub mod index_watch;
pub mod os;
pub(crate) mod os_text;
pub mod rename;
pub mod results;
pub mod service;
pub mod shortcut;
pub mod update;
pub mod volume_alerts;
pub mod win32;

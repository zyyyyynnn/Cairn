// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Content-index state the empty-results notice reads, stated without the window.

use crate::service::SubsystemState;
use cairn_protocol::status::ContentIndexState;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SubsystemMenuAccess {
    pub loading: bool,
    pub failed: bool,
}

impl SubsystemMenuAccess {
    pub fn from_subsystem<S>(state: &SubsystemState<S>) -> Self {
        Self {
            loading: state.is_loading(),
            failed: state.has_failure(),
        }
    }
}

pub struct IndexMenuState<'a> {
    pub service_connected: bool,
    pub content: SubsystemMenuAccess,
    pub content_action_failed: bool,
    pub content_state: &'a ContentIndexState,
}

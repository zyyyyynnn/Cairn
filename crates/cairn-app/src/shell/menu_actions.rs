// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Shell dismissal and the content-index state snapshot the empty-results notice reads.

use crate::app::CairnApp;
use crate::shell::menu_rules::{IndexMenuState, SubsystemMenuAccess};
use gpui_kit::gpui::*;

impl CairnApp {
    pub fn close_group(&mut self, cx: &mut Context<'_, Self>) -> bool {
        let was_open = self.scope_popover_open;
        self.scope_popover_open = false;
        if was_open {
            self.maybe_schedule_live_refresh(cx);
        }
        was_open
    }

    pub fn close_group_and_restore_focus(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.close_group(cx) && self.rename.draft.is_none() {
            self.query.search_focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn index_menu_state(&self) -> IndexMenuState<'_> {
        IndexMenuState {
            service_connected: self.service.connection.is_connected(),
            content: SubsystemMenuAccess::from_subsystem(&self.service.content),
            content_action_failed: self.service.content.action_error.is_some(),
            content_state: &self.service.content.value.state,
        }
    }
}

#[cfg(test)]
#[path = "menu_actions_tests.rs"]
mod tests;

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use crate::app::CairnApp;
use gpui_kit::gpui::Context;

impl CairnApp {
    pub(crate) fn refresh_if_active(
        &mut self,
        cx: &mut Context<'_, Self>,
        refresh: fn(&mut Self, &mut Context<'_, Self>),
    ) {
        if self.service_polling_allowed() {
            refresh(self, cx);
        }
    }
}

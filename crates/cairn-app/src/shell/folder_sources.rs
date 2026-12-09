// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Folder source selection for the scope popover.

use crate::app::CairnApp;
use cairn_protocol::status::SourceKind;
use gpui_kit::gpui::Context;

impl CairnApp {
    pub(crate) fn select_folder_source(
        &mut self,
        source_id: cairn_protocol::message::SourceId,
        cx: &mut Context<'_, Self>,
    ) {
        if !self
            .service
            .sources
            .iter()
            .any(|source| source.source_id == source_id && source.kind == SourceKind::Folder)
        {
            return;
        }
        self.prepare_for_index_location(cx);
        self.query.source_scope = if self.query.source_scope == Some(source_id) {
            None
        } else {
            Some(source_id)
        };
        self.record_nav_state();
        self.request_result_set(crate::search::ResultSetChange::Replace, cx);
        cx.notify();
    }
}

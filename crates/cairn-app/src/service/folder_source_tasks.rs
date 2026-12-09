// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Folder source refresh tasks over the service session.

use crate::app::CairnApp;
use crate::search::ResultSetChange;
use cairn_protocol::message::ResponsePayload;
use cairn_protocol::status::{SourceKind, SourceStatusSummary, VolumeState};
use gpui_kit::gpui::Context;

impl CairnApp {
    pub fn refresh_sources(&mut self, cx: &mut Context<'_, Self>) {
        if self.service.in_flight_sources_refresh.is_some()
            || self.service.folder_source_action_pending
        {
            return;
        }
        let generation = self.service.next_sources_generation();
        self.service.in_flight_sources_refresh = Some(generation);
        self.spawn_service_task(
            cx,
            |session| async move { session.get_sources().await },
            move |this, result, cx| {
                if this.service.in_flight_sources_refresh == Some(generation) {
                    this.service.in_flight_sources_refresh = None;
                }
                if this.service.sources_generation != generation {
                    return;
                }
                if let Some(Ok(envelope)) = result
                    && let ResponsePayload::SourcesResult { sources } = envelope.payload
                {
                    this.apply_sources_snapshot(sources, cx);
                }
            },
        );
    }

    pub(crate) fn apply_sources_snapshot(
        &mut self,
        sources: Vec<SourceStatusSummary>,
        cx: &mut Context<'_, Self>,
    ) {
        let previous = std::mem::take(&mut self.service.sources);
        let folder_ids = |list: &[SourceStatusSummary]| {
            list.iter()
                .filter(|source| source.kind == SourceKind::Folder)
                .map(|source| source.source_id)
                .collect::<std::collections::HashSet<_>>()
        };
        let previous_ids = folder_ids(&previous);
        let current_ids = folder_ids(&sources);
        let folder_set_changed = previous_ids != current_ids;
        let folder_is_active = |source: &SourceStatusSummary| {
            source.kind == SourceKind::Folder
                && (source.status.is_synced() || source.indexed_count > 0)
        };
        let any_folder_became_active = sources.iter().any(|source| {
            folder_is_active(source)
                && !previous
                    .iter()
                    .any(|old| old.source_id == source.source_id && folder_is_active(old))
        });
        let scope_finished_scan = self.query.source_scope.is_some_and(|scope| {
            let was_loading = previous.iter().any(|source| {
                source.source_id == scope
                    && matches!(
                        source.status,
                        VolumeState::CatchingUp(_) | VolumeState::Rebuilding
                    )
            });
            let is_loading = sources.iter().any(|source| {
                source.source_id == scope
                    && matches!(
                        source.status,
                        VolumeState::CatchingUp(_) | VolumeState::Rebuilding
                    )
            });
            was_loading && !is_loading
        });
        self.service.sources = sources;
        self.nav_history.prune_missing_sources(|scope| {
            self.service
                .sources
                .iter()
                .any(|source| source.source_id == scope && source.kind == SourceKind::Folder)
        });

        let scope_is_live = self.query.source_scope.is_none_or(|scope| {
            self.service
                .sources
                .iter()
                .any(|source| source.source_id == scope && source.kind == SourceKind::Folder)
        });
        if !scope_is_live || folder_set_changed || any_folder_became_active || scope_finished_scan {
            if !scope_is_live {
                self.query.source_scope = None;
            }
            if !self.location_profile().is_local_listing && self.service_polling_allowed() {
                let change = if !self.results.has_presented_results {
                    ResultSetChange::Probe
                } else {
                    ResultSetChange::Replace
                };
                self.request_result_set(change, cx);
            }
        }
        self.start_source_status_follow_up(cx);
        cx.notify();
    }

    pub(crate) fn any_folder_source_loading(&self) -> bool {
        self.service.sources.iter().any(|source| {
            source.kind == SourceKind::Folder
                && matches!(
                    source.status,
                    VolumeState::CatchingUp(_) | VolumeState::Rebuilding
                )
        })
    }

    fn start_source_status_follow_up(&mut self, cx: &mut Context<'_, Self>) {
        if self.any_folder_source_loading() {
            self.schedule_delayed_refresh(cx, Self::refresh_sources);
        }
    }
}

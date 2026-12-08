// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Folder source refresh, mutation, and rescan tasks over the service session.

use crate::app::CairnApp;
use crate::search::ResultSetChange;
use cairn_client::client::ClientError;
use cairn_protocol::message::{Envelope, ResponsePayload, SourceId};
use cairn_protocol::status::{SourceKind, SourceStatusSummary, VolumeState};
use gpui_kit::gpui::Context;

#[derive(Clone, Copy)]
struct FolderSourceErrorCopy {
    title: &'static str,
    body: &'static str,
    unexpected: &'static str,
    stopped: &'static str,
}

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

    pub(crate) fn add_folder_source(&mut self, path: String, cx: &mut Context<'_, Self>) {
        if path.trim().is_empty() || self.service.folder_source_action_pending {
            return;
        }
        self.service.folder_source_action_pending = true;
        let superseded_refresh = self.service.in_flight_sources_refresh.take().is_some();
        let generation = self.service.next_sources_generation();
        self.repaint_shell_and_overlays(cx);
        self.spawn_service_task(
            cx,
            move |session| async move { session.add_folder_source(&path).await },
            move |this, result, cx| {
                this.finish_folder_source_mutation(
                    generation,
                    superseded_refresh,
                    result,
                    FolderSourceErrorCopy {
                        title: "toast_folder_source_add_failed_title",
                        body: "toast_folder_source_add_failed_body",
                        unexpected: "unexpected add folder source response",
                        stopped: "add folder source task stopped",
                    },
                    cx,
                );
            },
        );
    }

    pub(crate) fn remove_folder_source(
        &mut self,
        _source_id: SourceId,
        path: String,
        cx: &mut Context<'_, Self>,
    ) {
        if self.service.folder_source_action_pending {
            return;
        }
        self.service.folder_source_action_pending = true;
        let superseded_refresh = self.service.in_flight_sources_refresh.take().is_some();
        let generation = self.service.next_sources_generation();
        self.repaint_shell_and_overlays(cx);
        self.spawn_service_task(
            cx,
            move |session| async move { session.remove_folder_source(&path).await },
            move |this, result, cx| {
                this.finish_folder_source_mutation(
                    generation,
                    superseded_refresh,
                    result,
                    FolderSourceErrorCopy {
                        title: "toast_folder_source_remove_failed_title",
                        body: "toast_folder_source_remove_failed_body",
                        unexpected: "unexpected remove folder source response",
                        stopped: "remove folder source task stopped",
                    },
                    cx,
                );
            },
        );
    }

    fn finish_folder_source_mutation(
        &mut self,
        generation: u64,
        superseded_refresh: bool,
        result: Option<Result<Envelope<ResponsePayload>, ClientError>>,
        copy: FolderSourceErrorCopy,
        cx: &mut Context<'_, Self>,
    ) {
        self.service.folder_source_action_pending = false;
        let mut reconciled = false;
        match result {
            Some(Ok(envelope)) => match envelope.payload {
                ResponsePayload::SourcesResult { sources } => {
                    if self.service.sources_generation == generation {
                        self.apply_sources_snapshot(sources, cx);
                        reconciled = true;
                    }
                }
                _ => self.report_request_failure(copy.title, copy.body, copy.unexpected, cx),
            },
            Some(Err(err)) => self.report_request_failure(copy.title, copy.body, err, cx),
            None => self.report_request_failure(copy.title, copy.body, copy.stopped, cx),
        }
        if !reconciled
            && (self.service.sources_generation != generation
                || superseded_refresh
                || self.any_folder_source_loading())
        {
            self.refresh_if_active(cx, Self::refresh_sources);
        }
        self.repaint_shell_and_overlays(cx);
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

    pub fn rescan_all(&mut self, cx: &mut Context<'_, Self>) {
        if self.service.connection.is_control_pending() {
            return;
        }
        self.service.connection.set_control_pending(true);
        self.repaint_shell_and_overlays(cx);
        self.spawn_service_task(
            cx,
            |session| async move { session.rescan(None).await },
            |this, result, cx| {
                this.service.connection.set_control_pending(false);
                let detail = match result {
                    Some(Ok(envelope)) => match envelope.payload {
                        ResponsePayload::RescanAck { success: true, .. } => {
                            let title = this.i18n.get_text("toast_rescan_started_title");
                            let body = this.i18n.get_text("toast_rescan_started_body");
                            this.show_info_toast(title, body, cx);
                            this.refresh_if_active(cx, Self::reconcile_index_watch);
                            this.refresh_if_active(cx, Self::refresh_sources);
                            None
                        }
                        ResponsePayload::RescanAck { success: false, .. } => {
                            Some("the service refused the rescan request".to_string())
                        }
                        _ => Some("unexpected rescan response".to_string()),
                    },
                    Some(Err(err)) => Some(err.to_string()),
                    None => Some("rescan task stopped".to_string()),
                };
                if let Some(detail) = detail {
                    this.report_request_failure(
                        "toast_rescan_failed_title",
                        "toast_rescan_failed_body",
                        detail,
                        cx,
                    );
                }
                this.repaint_shell_and_overlays(cx);
            },
        );
    }

    pub fn rescan_source(
        &mut self,
        source_id: SourceId,
        label: String,
        cx: &mut Context<'_, Self>,
    ) {
        if self.service.connection.is_control_pending() {
            return;
        }
        self.service.connection.set_control_pending(true);
        self.repaint_shell_and_overlays(cx);
        self.spawn_service_task(
            cx,
            move |session| async move { session.rescan_source(source_id).await },
            move |this, result, cx| {
                this.service.connection.set_control_pending(false);
                let detail = match result {
                    Some(Ok(envelope)) => match envelope.payload {
                        ResponsePayload::RescanSourceAck { success: true, .. } => {
                            let title = this.i18n.get_text("toast_rescan_started_title");
                            let mut args = fluent_bundle::FluentArgs::new();
                            args.set("source", label.as_str());
                            let body = this
                                .i18n
                                .get_text_with_args("toast_rescan_source_started_body", &args);
                            this.show_info_toast(title, body, cx);
                            this.refresh_if_active(cx, Self::reconcile_index_watch);
                            this.refresh_if_active(cx, Self::refresh_sources);
                            None
                        }
                        ResponsePayload::RescanSourceAck { success: false, .. } => {
                            Some("the service refused the source rescan".to_string())
                        }
                        _ => Some("unexpected source rescan response".to_string()),
                    },
                    Some(Err(err)) => Some(err.to_string()),
                    None => Some("source rescan task stopped".to_string()),
                };
                if let Some(detail) = detail {
                    this.report_request_failure(
                        "toast_rescan_failed_title",
                        "toast_rescan_failed_body",
                        detail,
                        cx,
                    );
                }
                this.repaint_shell_and_overlays(cx);
            },
        );
    }
}

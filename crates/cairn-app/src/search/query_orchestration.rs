// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Query orchestration: search triggering, query lifecycle, paging requests, and highlight slicing.
//!
//! ## Design notes
//! - `query_has_content` parses with the service's own grammar (`cairn_core::syntax`), so quoted and grouped `content:` terms count exactly as in the executed query.
//! - `QueryRejection` is stated by the results band: the refusal belongs to the query, not to a content-index state the query never reached.

use crate::app::{CairnApp, HighlightSpan, layout};
use crate::search::coordinator::{SearchCommand, SearchPlan, ServiceTransport};
use crate::service::ipc_tasks::get_tokio_runtime;
use gpui_kit::gpui::{AsyncApp, Context, Pixels, Point, Window};
use std::ops::Range;
use std::time::Instant;

#[derive(Clone, Copy)]
pub(crate) struct ViewportMetrics {
    pub(crate) fallback: Pixels,
    pub(crate) row_height: Pixels,
}

impl ViewportMetrics {
    pub(crate) fn for_window(window: &Window) -> Self {
        Self {
            fallback: layout::viewport_height(window),
            row_height: layout::row_height(window),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResultSetChange {
    Replace,
    Refresh,
    Background,
    InPlace,
    Probe,
}

#[derive(Default)]
struct QueuedTransport {
    cancels: Vec<u64>,
    query: Option<(u64, SearchCommand)>,
}

impl ServiceTransport for QueuedTransport {
    fn send_cancel(&mut self, query_id: u64) {
        self.cancels.push(query_id);
    }

    fn send_query(&mut self, query_id: u64, command: SearchCommand) {
        self.query = Some((query_id, command));
    }
}

pub fn split_name_highlights<'a>(
    name: &'a str,
    highlights: &[(usize, usize)],
) -> Vec<HighlightSpan<'a>> {
    if name.is_empty() {
        return Vec::new();
    }
    if highlights.is_empty() {
        return vec![HighlightSpan {
            text: name,
            is_highlight: false,
        }];
    }

    let (merged_buf, merged_len): ([(usize, usize); 8], usize) = if highlights.len() <= 8 {
        let mut valid = [(0usize, 0usize); 8];
        let mut valid_count = 0;
        for &(s, e) in highlights {
            if s < e && e <= name.len() && name.is_char_boundary(s) && name.is_char_boundary(e) {
                valid[valid_count] = (s, e);
                valid_count += 1;
            }
        }
        if valid_count == 0 {
            return vec![HighlightSpan {
                text: name,
                is_highlight: false,
            }];
        }
        valid[..valid_count].sort_unstable_by_key(|&(s, _)| s);
        let mut merged = [(0usize, 0usize); 8];
        let mut m_count = 0;
        for &(s, e) in &valid[..valid_count] {
            if m_count > 0 && s <= merged[m_count - 1].1 {
                merged[m_count - 1].1 = merged[m_count - 1].1.max(e);
            } else {
                merged[m_count] = (s, e);
                m_count += 1;
            }
        }
        (merged, m_count)
    } else {
        let mut valid: Vec<(usize, usize)> = highlights
            .iter()
            .copied()
            .filter(|&(s, e)| {
                s < e && e <= name.len() && name.is_char_boundary(s) && name.is_char_boundary(e)
            })
            .collect();

        if valid.is_empty() {
            return vec![HighlightSpan {
                text: name,
                is_highlight: false,
            }];
        }

        valid.sort_unstable_by_key(|&(s, _)| s);

        let mut merged_vec: Vec<(usize, usize)> = Vec::new();
        for (s, e) in valid {
            if let Some(last) = merged_vec.last_mut() {
                if s <= last.1 {
                    last.1 = last.1.max(e);
                } else {
                    merged_vec.push((s, e));
                }
            } else {
                merged_vec.push((s, e));
            }
        }
        let mut spans = Vec::with_capacity(merged_vec.len() * 2 + 1);
        let mut pos = 0;
        for (s, e) in merged_vec {
            if s > pos {
                spans.push(HighlightSpan {
                    text: &name[pos..s],
                    is_highlight: false,
                });
            }
            spans.push(HighlightSpan {
                text: &name[s..e],
                is_highlight: true,
            });
            pos = e;
        }
        if pos < name.len() {
            spans.push(HighlightSpan {
                text: &name[pos..],
                is_highlight: false,
            });
        }
        return spans;
    };

    let mut spans = Vec::with_capacity(merged_len * 2 + 1);
    let mut pos = 0;
    for &(s, e) in &merged_buf[..merged_len] {
        if s > pos {
            spans.push(HighlightSpan {
                text: &name[pos..s],
                is_highlight: false,
            });
        }
        spans.push(HighlightSpan {
            text: &name[s..e],
            is_highlight: true,
        });
        pos = e;
    }
    if pos < name.len() {
        spans.push(HighlightSpan {
            text: &name[pos..],
            is_highlight: false,
        });
    }

    spans
}

pub fn narrows_the_result_set(text: &str, filter_macro: Option<&str>) -> bool {
    !text.trim().is_empty() || filter_macro.is_some()
}

pub fn query_has_content(text: &str) -> bool {
    !cairn_core::syntax::parse_query(text.trim())
        .extract_content_queries()
        .is_empty()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryRejection {
    TooManyContentTerms,
}

impl QueryRejection {
    pub fn from_error_code(code: u32) -> Option<Self> {
        match code {
            cairn_protocol::message::ERROR_CODE_QUERY_TOO_COMPLEX => {
                Some(Self::TooManyContentTerms)
            }
            _ => None,
        }
    }

    pub fn message_key(self) -> &'static str {
        match self {
            Self::TooManyContentTerms => "query_too_complex_title",
        }
    }
}

fn page_response_is_current(
    requested_query: u64,
    current_query: u64,
    requested_session: u64,
    current_session: Option<u64>,
) -> bool {
    requested_query == current_query && current_session == Some(requested_session)
}

fn rows_error_requires_refresh(code: u32) -> bool {
    code == cairn_protocol::message::ERROR_CODE_SESSION_EXPIRED
}

fn page_error_keeps_service_connected(error: &cairn_client::client::ClientError) -> bool {
    error.server_protocol_code().is_some()
}

fn rows_page_ready(
    service_connected: bool,
    searching: bool,
    probing: bool,
    fetching_more: bool,
    has_session: bool,
) -> bool {
    service_connected && !searching && !probing && !fetching_more && has_session
}

fn should_notify_after_page(
    arrived: Range<usize>,
    visible: &Range<usize>,
    follow_up_started: bool,
) -> bool {
    if !follow_up_started || arrived.is_empty() {
        return true;
    }
    arrived.start < visible.end && arrived.end > visible.start
}

impl CairnApp {
    pub fn has_query(&self) -> bool {
        self.query.source_scope.is_some()
            || narrows_the_result_set(
                &self.query.search_input.text,
                self.query.active_filter.query_macro(),
            )
    }

    pub fn has_content_query(&self) -> bool {
        query_has_content(&self.query.search_input.text)
    }

    pub fn scrolled_pixels(&self) -> f32 {
        f32::from(-self.results.rows_scroll.handle.offset().y).max(0.0)
    }

    pub fn visible_rows(&self, row_height: Pixels) -> Range<usize> {
        self.results.table.visible_range(f32::from(row_height))
    }

    pub(crate) fn measure_vertical_viewport(&mut self, metrics: ViewportMetrics) -> Range<usize> {
        let measured_viewport = f32::from(self.results.rows_scroll.handle.bounds().size.height);
        self.results.table.viewport_height = if measured_viewport > 0.0 {
            measured_viewport
        } else {
            f32::from(metrics.fallback)
        };
        let row_height_f = f32::from(metrics.row_height);
        let max_scroll = self.results.table.max_scroll_top(row_height_f);
        let current_scroll = self.scrolled_pixels();
        let clamped = current_scroll.clamp(0.0, max_scroll);
        if (current_scroll - clamped).abs() > f32::EPSILON {
            let cur_x = self.results.rows_scroll.handle.offset().x;
            self.results
                .rows_scroll
                .handle
                .set_offset(Point::new(cur_x, gpui_kit::gpui::px(-clamped)));
        }
        if (self.results.table.scroll_top - clamped).abs() > 0.5 {
            self.results.snippet_preview = None;
        }
        self.results.table.scroll_top = clamped;
        let visible = self.visible_rows(metrics.row_height);
        self.results.table.set_last_visible_end(visible.end);
        visible
    }

    pub(crate) fn commit_vertical_scroll(
        &mut self,
        metrics: ViewportMetrics,
        cx: &mut Context<'_, Self>,
    ) {
        self.measure_vertical_viewport(metrics);
        self.ensure_visible_rows_loaded(metrics.row_height, cx);
        cx.notify();
    }

    pub fn ensure_visible_rows_loaded(&mut self, row_height: Pixels, cx: &mut Context<'_, Self>) {
        if self.location_profile().is_local_listing {
            self.fill_recycle_bin_page(row_height, cx);
            return;
        }
        if !rows_page_ready(
            self.service.connection.is_connected(),
            self.query.is_searching(),
            self.service.connection.is_probing(),
            self.query.is_fetching_more,
            self.query.active_session_id.is_some(),
        ) {
            return;
        }
        self.results
            .table
            .set_scroll_top(self.scrolled_pixels(), f32::from(row_height));
        let Some((offset, limit)) = self
            .results
            .table
            .page_request(self.visible_rows(row_height), layout::RESULT_PAGE_SIZE)
        else {
            return;
        };
        self.fetch_rows(offset, limit, row_height, cx);
    }

    pub fn needs_visible_rows_page(&self, visible: Range<usize>) -> bool {
        if self.location_profile().is_local_listing {
            return self.needs_recycle_bin_page(visible);
        }
        rows_page_ready(
            self.service.connection.is_connected(),
            self.query.is_searching(),
            self.service.connection.is_probing(),
            self.query.is_fetching_more,
            self.query.active_session_id.is_some(),
        ) && self
            .results
            .table
            .page_request(visible, layout::RESULT_PAGE_SIZE)
            .is_some()
    }

    pub fn schedule_text_search(&mut self, cx: &mut Context<'_, Self>) {
        self.discard_rename(cx);
        if self.location_profile().is_local_listing {
            self.filter_recycle_bin(cx);
            return;
        }
        let command = self.build_search_command(true);
        let mut transport = QueuedTransport::default();
        let plan =
            self.query
                .coordinator
                .schedule_text_edit(command, Instant::now(), &mut transport);
        self.apply_coordinator_dispatch(transport, false, cx);
        if let SearchPlan::Debounced { token, delay } = plan {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                let _ = this.update(cx, |this: &mut CairnApp, cx| {
                    this.flush_debounced_search(token, cx);
                });
            })
            .detach();
        }
    }

    fn flush_debounced_search(&mut self, token: u64, cx: &mut Context<'_, Self>) {
        if self.location_profile().is_local_listing {
            return;
        }
        let mut transport = QueuedTransport::default();
        if self
            .query
            .coordinator
            .flush_debounced(token, Instant::now(), &mut transport)
            .is_some()
        {
            self.apply_coordinator_dispatch(transport, false, cx);
        }
    }

    pub(crate) fn request_result_set(
        &mut self,
        change: ResultSetChange,
        cx: &mut Context<'_, Self>,
    ) {
        self.discard_rename(cx);
        let local_surface = self.location_profile().is_local_listing;
        let index_loading =
            !local_surface && !self.has_query() && self.service.status.is_any_loading();
        if index_loading && change == ResultSetChange::Refresh {
            self.await_index_refresh(cx);
            return;
        }
        if matches!(change, ResultSetChange::Replace | ResultSetChange::Refresh) && !local_surface {
            self.begin_table_replacement();
        }
        if index_loading && change == ResultSetChange::Replace {
            self.await_index_refresh(cx);
            return;
        }
        self.run_query(cx, change);
    }

    pub(crate) fn take_in_flight_query_cancels(&mut self) -> Option<Vec<u64>> {
        self.query.cancel_in_flight_page();
        if !self.query.coordinator.is_searching() {
            return None;
        }
        let mut transport = QueuedTransport::default();
        self.query.coordinator.cancel_in_flight(&mut transport);
        Some(transport.cancels)
    }

    pub(crate) fn supersede_index_query(&mut self) -> bool {
        let Some(cancels) = self.take_in_flight_query_cancels() else {
            return false;
        };
        self.spawn_queued_cancels(cancels);
        true
    }

    pub(crate) fn take_table_for_local_rows(&mut self) {
        self.supersede_index_query();
        self.query.coordinator.set_cancelled(false);
        self.query.active_session_id = None;
        self.query.degraded = None;
        self.results.snippet_preview = None;
    }

    pub(crate) fn normalize_local_listing_sort(&mut self) {
        let (column, ascending) = self.results.table.primary_sort();
        let supported =
            crate::shell::location::LocationProfile::RECYCLE_BIN.supports_sort_column(column);
        let target_col = if supported {
            column
        } else {
            crate::table::columns::SortColumn::DateModified
        };
        if !supported || self.results.table.sort_spec.keys.len() > 1 {
            self.results.table.set_primary_sort(target_col, ascending);
            self.settings.columns.sort_spec = self.results.table.sort_spec.to_clause();
            self.save_settings();
        }
    }

    fn await_index_refresh(&mut self, cx: &mut Context<'_, Self>) {
        self.supersede_index_query();
        self.query.rejection = None;
        self.query.degraded = None;
        self.query.coordinator.set_cancelled(false);
        self.reconcile_index_watch(cx);
        cx.notify();
    }

    fn note_service_error(&mut self, error: &cairn_client::client::ClientError) {
        self.service.connection.note_client_error(error);
        if !self.service.connection.is_connected() {
            self.stop_index_watch();
        }
    }

    pub fn cancel_in_flight_query(&mut self, cx: &mut Context<'_, Self>) {
        if !self.supersede_index_query() {
            return;
        }
        self.note_table_empty(cx);
        self.maybe_schedule_live_refresh(cx);
        cx.notify();
    }

    pub fn refresh_results(&mut self, cx: &mut Context<'_, Self>) {
        if !self.query.coordinator.can_background_refresh()
            || self.location_profile().is_local_listing
            || self.query.rejection.is_some()
        {
            return;
        }
        self.run_query(cx, ResultSetChange::Background);
    }

    pub(crate) fn query_defaults(&self) -> cairn_protocol::message::QueryDefaults {
        self.query
            .to_query_defaults(self.settings.exclude_hidden, self.settings.exclude_system)
    }

    fn build_search_command(&self, reset_scroll_on_apply: bool) -> SearchCommand {
        let raw_text = self.query.search_input.text.trim().to_string();
        let query_defaults = self.query_defaults();
        let mut query = raw_text;
        if let Some(mac) = self.query.active_filter.query_macro() {
            query = format!("{mac} {query}");
        }
        SearchCommand {
            query,
            defaults: query_defaults,
            sort_spec: self.results.table.sort_spec.clone(),
            page_size: layout::RESULT_PAGE_SIZE,
            reset_scroll_on_apply,
            source_scope: self.query.source_scope,
        }
    }

    fn run_query(&mut self, cx: &mut Context<'_, Self>, change: ResultSetChange) {
        self.run_query_inner(cx, change, false);
    }

    pub(crate) fn run_query_for_live_refresh(
        &mut self,
        change: ResultSetChange,
        cx: &mut Context<'_, Self>,
    ) {
        self.run_query_inner(cx, change, true);
    }

    fn run_query_inner(
        &mut self,
        cx: &mut Context<'_, Self>,
        change: ResultSetChange,
        is_live_background: bool,
    ) {
        if self.location_profile().is_local_listing {
            self.reconcile_index_watch(cx);
            self.filter_recycle_bin(cx);
            return;
        }
        let command = self.build_search_command(change != ResultSetChange::Background);
        let mut transport = QueuedTransport::default();
        self.query
            .coordinator
            .dispatch_immediate(command, Instant::now(), &mut transport);
        self.apply_coordinator_dispatch(transport, is_live_background, cx);
    }

    pub(crate) fn spawn_queued_cancels(&self, cancels: Vec<u64>) {
        if cancels.is_empty() {
            return;
        }
        let session = self.service.session.clone();
        get_tokio_runtime().spawn(async move {
            for cancelled_id in cancels {
                if let Err(err) = session.cancel(cancelled_id).await {
                    tracing::warn!("cancel request for query {cancelled_id} failed: {err}");
                }
            }
        });
    }

    fn apply_coordinator_dispatch(
        &mut self,
        transport: QueuedTransport,
        is_live_background: bool,
        cx: &mut Context<'_, Self>,
    ) {
        if !is_live_background {
            self.note_user_query_dispatched();
            self.query.cancel_in_flight_page();
            self.query.rejection = None;
            self.query.degraded = None;
        }
        self.recycle_bin.leave();
        self.spawn_queued_cancels(transport.cancels);

        let Some((qid, cmd)) = transport.query else {
            cx.notify();
            return;
        };

        if is_live_background {
            self.note_background_refresh_dispatched();
        } else {
            cx.notify();
        }
        let session = self.service.session.clone();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let (tx, rx) = tokio::sync::oneshot::channel();
            crate::shell::perf::mark("query start");
            get_tokio_runtime().spawn(async move {
                let started = std::time::Instant::now();
                let res = session
                    .query(
                        qid,
                        &cmd.query,
                        cmd.defaults,
                        &cmd.sort_spec,
                        cmd.page_size,
                        cmd.source_scope,
                    )
                    .await;
                crate::shell::perf::mark(&format!(
                    "query ipc {:.3}ms",
                    started.elapsed().as_secs_f64() * 1000.0
                ));
                let _ = tx.send(res);
            });

            let res = rx.await;
            this.update(cx, |this: &mut CairnApp, cx| {
                if qid != this.query.query_id() {
                    return;
                }
                let res = match res {
                    Ok(res) => res,
                    Err(e) => {
                        this.query.coordinator.abort_waiting_on_error(qid);
                        tracing::warn!("Cairn query response task lost: {e}");
                        if is_live_background {
                            this.note_background_refresh_failed();
                        }
                        this.note_table_empty(cx);
                        this.maybe_schedule_live_refresh(cx);
                        cx.notify();
                        return;
                    }
                };
                let mut should_notify = true;
                match res {
                    Ok(envelope) => {
                        let Some(reset_scroll) = this.query.coordinator.accept_response(qid) else {
                            this.maybe_schedule_live_refresh(cx);
                            return;
                        };
                        let was_connected = this.service.connection.is_connected();
                        let payload_is_error = matches!(
                            envelope.payload,
                            cairn_protocol::message::ResponsePayload::Error { .. }
                        );
                        let volume_changed = !payload_is_error
                            && crate::service::live_refresh::volume_status_visibility_changed(
                                &this.service.status.volumes,
                                &envelope.volumes,
                            );
                        this.service.connection.mark_connected();
                        if !payload_is_error {
                            this.apply_volume_statuses(envelope.volumes, cx);
                        }
                        this.reconcile_index_watch(cx);
                        let payload_changed =
                            this.apply_query_payload(reset_scroll, envelope.payload, cx);
                        this.finish_live_refresh(cx);
                        should_notify = reset_scroll
                            || !was_connected
                            || volume_changed
                            || payload_changed
                            || this.results.table.needs_revalidation();
                    }
                    Err(e) => {
                        tracing::warn!("Cairn IPC query error: {}", e);
                        let Some(reset_scroll) = this.query.coordinator.accept_response(qid) else {
                            this.maybe_schedule_live_refresh(cx);
                            return;
                        };
                        if is_live_background {
                            this.note_background_refresh_failed();
                        }
                        match e.server_protocol_code() {
                            Some(code) => {
                                this.service.connection.mark_connected();
                                this.reconcile_index_watch(cx);
                                this.apply_query_error(reset_scroll, code, cx);
                                this.finish_live_refresh(cx);
                            }
                            None => {
                                this.note_service_error(&e);
                                this.note_table_empty(cx);
                                if this.service.connection.is_connected() {
                                    this.maybe_schedule_live_refresh(cx);
                                }
                            }
                        }
                    }
                }
                if should_notify {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn apply_query_payload(
        &mut self,
        reset_scroll: bool,
        payload: cairn_protocol::message::ResponsePayload,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        if let cairn_protocol::message::ResponsePayload::QueryResult {
            query_id,
            session_id,
            total_matches,
            total_bytes,
            first_page,
            applied_sort,
            degraded,
            index_cursor,
        } = payload
        {
            self.note_query_cursor_applied(index_cursor);
            self.query.cancel_in_flight_page();
            let summary_changed = !self.results.summary.is_known()
                || self.results.table.total_rows() != total_matches
                || self.results.summary.bytes() != total_bytes;
            let meta_changed = self.query.rejection.is_some()
                || self.query.degraded != degraded
                || !self.results.has_presented_results
                || self.results.table.sort_spec != applied_sort;
            let degraded_transition = self.query.degraded != degraded;
            self.query.rejection = None;
            self.query.degraded = degraded;
            if degraded_transition && self.query.degraded.is_some() {
                let notice = self.cached_text("query_degraded_property_index");
                self.show_error_toast(notice, "", cx);
            }
            self.query.active_session_id = Some(session_id);
            self.results.has_presented_results = true;
            self.results.table.sort_spec = applied_sort;
            if reset_scroll && self.table_reveal.is_initial() {
                self.begin_table_session();
            }
            let rows_changed = if reset_scroll {
                self.results.snippet_preview = None;
                self.results.rows_scroll.handle.set_offset(Point::default());
                self.results.table.scroll_top = 0.0;
                self.results.table.set_rows(first_page, total_matches);
                true
            } else {
                let changed = self.results.table.refresh_rows(first_page, total_matches);
                if changed {
                    self.prune_stale_snippet_preview();
                }
                changed
            };
            self.discard_rename_if_row_unloaded(cx);
            crate::shell::perf::mark(&format!(
                "query applied id={query_id} total={total_matches}"
            ));
            self.note_table_content(cx);
            if total_matches == 0 {
                self.note_table_empty(cx);
            }
            self.results.summary.set(total_matches, total_bytes);
            return rows_changed || summary_changed || meta_changed;
        }
        false
    }

    fn prune_stale_snippet_preview(&mut self) {
        let Some(preview_path) = self
            .results
            .snippet_preview
            .as_ref()
            .map(|preview| preview.row_path.as_str())
        else {
            return;
        };
        let check_range = if !self.results.table.needs_revalidation() {
            self.results.table.loaded_range()
        } else if self.results.table.top_page_covers_viewport() {
            0..self.results.table.fresh_top_end()
        } else {
            return;
        };
        let still_present = check_range
            .filter_map(|ix| self.results.table.row(ix))
            .any(|row| {
                !row.snippets.is_empty()
                    && row_matches_joined_path(&row.path, &row.name, preview_path)
            });
        if !still_present {
            self.results.snippet_preview = None;
        }
    }

    fn apply_query_error(&mut self, reset_scroll: bool, code: u32, cx: &mut Context<'_, Self>) {
        self.query.cancel_in_flight_page();
        if code == cairn_protocol::message::ERROR_CODE_INVALID_REQUEST
            && self.query.source_scope.is_some()
        {
            self.query.source_scope = None;
            self.query.rejection = None;
            self.query.degraded = None;
            self.refresh_sources(cx);
            self.request_result_set(ResultSetChange::Replace, cx);
            return;
        }
        self.query.rejection = QueryRejection::from_error_code(code);
        self.query.degraded = None;
        self.results.snippet_preview = None;
        if self.query.rejection.is_none() {
            self.note_table_empty(cx);
        }
        if self.query.rejection.is_some() {
            self.results.has_presented_results = true;
            if reset_scroll && self.table_reveal.is_initial() {
                self.begin_table_session();
            }
            self.results.table.set_rows(Vec::new(), 0);
            self.query.active_session_id = None;
            self.results.summary.clear();
            self.note_table_empty(cx);
        }
    }

    pub(crate) fn apply_rows_page(
        &mut self,
        offset: usize,
        rows: Vec<cairn_protocol::message::FileRowData>,
        row_height: Pixels,
        cx: &mut Context<'_, Self>,
    ) {
        let arrived_end = offset.saturating_add(rows.len());
        let arrived_empty = rows.is_empty();
        self.results.table.apply_page(offset, rows);
        if !self.results.table.needs_revalidation() {
            self.prune_stale_snippet_preview();
        }
        self.results
            .table
            .set_scroll_top(self.scrolled_pixels(), f32::from(row_height));
        let current_visible = self.visible_rows(row_height);
        let follow_up_started =
            if !arrived_empty && self.needs_visible_rows_page(current_visible.clone()) {
                self.ensure_visible_rows_loaded(row_height, cx);
                self.query.is_fetching_more
            } else {
                false
            };
        if !follow_up_started {
            self.maybe_schedule_live_refresh(cx);
        }
        if should_notify_after_page(offset..arrived_end, &current_visible, follow_up_started) {
            cx.notify();
        }
    }

    pub fn fetch_rows(
        &mut self,
        offset: usize,
        limit: usize,
        row_height: Pixels,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(session_id) = self.query.active_session_id else {
            return;
        };
        let page_req_id = self.query.begin_page_request();
        let current_qid = self.query.query_id();
        self.results.table.note_page_request(offset);

        let session = self.service.session.clone();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let (tx, rx) = tokio::sync::oneshot::channel();
            get_tokio_runtime().spawn(async move {
                let res = session.get_rows(session_id, offset, limit).await;
                let _ = tx.send(res);
            });

            let res = rx.await;
            this.update(cx, |this: &mut CairnApp, cx| {
                if !this.query.finish_page_request(page_req_id)
                    || !page_response_is_current(
                        current_qid,
                        this.query.query_id(),
                        session_id,
                        this.query.active_session_id,
                    )
                {
                    return;
                }
                match res {
                    Ok(Ok(envelope)) => {
                        if let cairn_protocol::message::ResponsePayload::RowsResult {
                            rows, ..
                        } = envelope.payload
                        {
                            this.apply_rows_page(offset, rows, row_height, cx);
                            return;
                        }
                    }
                    Ok(Err(e))
                        if e.server_protocol_code()
                            .is_some_and(rows_error_requires_refresh) =>
                    {
                        this.results.table.clear_empty_pages();
                        this.refresh_results(cx);
                        return;
                    }
                    Ok(Err(e)) => {
                        tracing::warn!("Cairn page fetch error: {e}");
                        this.results.table.discard_pending_selection();
                        if !page_error_keeps_service_connected(&e) {
                            this.note_service_error(&e);
                        }
                        if this.service.connection.is_connected() {
                            this.maybe_schedule_live_refresh(cx);
                        }
                    }
                    Err(e) => {
                        tracing::warn!("Cairn page fetch task lost: {e}");
                        this.results.table.discard_pending_selection();
                        this.service.connection.mark_lost_running();
                        this.stop_index_watch();
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

fn row_matches_joined_path(parent: &str, name: &str, joined: &str) -> bool {
    if parent.is_empty() {
        return joined.eq_ignore_ascii_case(name);
    }
    let candidate = crate::app::join_row_path(parent, name);
    candidate.eq_ignore_ascii_case(joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joined_path_matching_ignores_drive_and_name_case() {
        assert!(row_matches_joined_path(
            r"C:\Work",
            "Notes.TXT",
            r"c:\work\notes.txt"
        ));
        assert!(row_matches_joined_path("", "Notes.TXT", "notes.txt"));
        assert!(!row_matches_joined_path(
            r"C:\Work",
            "Notes.TXT",
            r"C:\Work\other.txt"
        ));
    }

    #[test]
    fn test_split_name_highlights_empty_and_no_match() {
        assert_eq!(split_name_highlights("", &[]), Vec::new());
        assert_eq!(split_name_highlights("", &[(0, 1)]), Vec::new());

        let spans = split_name_highlights("test.rs", &[]);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].text, "test.rs");
        assert!(!spans[0].is_highlight);
    }

    const CJK_FILE_NAME: &str = "\u{9879}\u{76EE}\u{67B6}\u{6784}\u{8BBE}\u{8BA1}.pdf";
    const CJK_PREFIX: &str = "\u{9879}\u{76EE}";
    const CJK_MATCH: &str = "\u{67B6}\u{6784}";
    const CJK_SUFFIX: &str = "\u{8BBE}\u{8BA1}.pdf";

    #[test]
    fn test_split_name_highlights_utf8_chinese() {
        let spans = split_name_highlights(CJK_FILE_NAME, &[(6, 12)]);
        assert_eq!(
            spans,
            vec![
                HighlightSpan {
                    text: CJK_PREFIX,
                    is_highlight: false,
                },
                HighlightSpan {
                    text: CJK_MATCH,
                    is_highlight: true,
                },
                HighlightSpan {
                    text: CJK_SUFFIX,
                    is_highlight: false,
                },
            ]
        );
    }

    const CJK_BOUNDARY_NAME: &str = "\u{4E2D}\u{6587}\u{6D4B}\u{8BD5}";

    #[test]
    fn test_split_name_highlights_merges_overlapping_spans() {
        let spans = split_name_highlights("test.rs", &[(0, 2), (1, 4)]);
        assert_eq!(spans.len(), 2, "{spans:?}");
        assert_eq!(spans[0].text, "test");
        assert!(spans[0].is_highlight);
        assert_eq!(spans[1].text, ".rs");
        assert!(!spans[1].is_highlight);
    }

    #[test]
    fn test_split_name_highlights_invalid_boundaries() {
        let spans = split_name_highlights(CJK_BOUNDARY_NAME, &[(1, 4), (0, 999)]);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].text, CJK_BOUNDARY_NAME);
        assert!(!spans[0].is_highlight);
    }

    #[test]
    fn only_a_real_content_term_asks_for_the_content_index() {
        use super::query_has_content;

        assert!(query_has_content("content:架构"));
        assert!(query_has_content("ext:md content:<two words>"));
        assert!(
            !query_has_content("\"content:架构\""),
            "a quoted literal is a file-name term, not a content constraint"
        );
        assert!(!query_has_content("notes"));
        assert!(!query_has_content(""));
    }

    #[test]
    fn a_type_filter_counts_as_a_query_without_any_text() {
        assert!(
            narrows_the_result_set("", Some("exe:")),
            "可执行文件 with an empty box is still a constraint"
        );
        assert!(narrows_the_result_set("report", None));
        assert!(
            !narrows_the_result_set("", None),
            "no text and no filter is the idle state"
        );
        assert!(
            !narrows_the_result_set("   ", None),
            "whitespace alone is not a query"
        );
    }

    #[test]
    fn page_response_requires_current_query_and_session() {
        assert!(super::page_response_is_current(7, 7, 42, Some(42)));
        assert!(!super::page_response_is_current(7, 8, 42, Some(42)));
        assert!(!super::page_response_is_current(7, 7, 42, Some(43)));
        assert!(!super::page_response_is_current(7, 7, 42, None));
    }

    #[test]
    fn a_page_needs_a_connected_idle_session() {
        assert!(rows_page_ready(true, false, false, false, true));
        assert!(
            !rows_page_ready(false, false, false, false, true),
            "a stopped service cannot answer a page"
        );
        assert!(
            !rows_page_ready(true, false, true, false, true),
            "probing owns the connection until it finishes"
        );
        assert!(!rows_page_ready(true, true, false, false, true));
        assert!(!rows_page_ready(true, false, false, true, true));
        assert!(!rows_page_ready(true, false, false, false, false));
    }

    #[test]
    fn only_the_complexity_code_names_a_query_rejection() {
        assert_eq!(
            QueryRejection::from_error_code(cairn_protocol::message::ERROR_CODE_QUERY_TOO_COMPLEX),
            Some(QueryRejection::TooManyContentTerms)
        );
        assert_eq!(
            QueryRejection::from_error_code(cairn_protocol::message::ERROR_CODE_SESSION_EXPIRED),
            None,
            "a session failure is not a refusal of the query itself"
        );
        assert_eq!(QueryRejection::from_error_code(0), None);
        assert_eq!(
            QueryRejection::TooManyContentTerms.message_key(),
            "query_too_complex_title"
        );
    }

    #[test]
    fn every_query_rejection_speaks_a_message_the_result_band_registers() {
        let result_state = crate::shell::accessibility::KEY_CONTROLS
            .iter()
            .find(|entry| entry.key == "result-state")
            .expect("the result band is a registered control");
        let rejection = QueryRejection::TooManyContentTerms;
        assert!(
            result_state.messages.contains(&rejection.message_key()),
            "{rejection:?} states {:?}, which the result band does not register",
            rejection.message_key()
        );
    }

    #[test]
    fn a_server_protocol_error_keeps_the_service_connection() {
        assert!(page_error_keeps_service_connected(
            &cairn_client::client::ClientError::ServerProtocolError {
                code: cairn_protocol::message::ERROR_CODE_INVALID_REQUEST,
                message: "invalid page".to_string(),
            }
        ));
        assert!(!page_error_keeps_service_connected(
            &cairn_client::client::ClientError::Timeout
        ));
    }

    #[test]
    fn only_a_session_expiration_error_reasks_the_query() {
        assert!(rows_error_requires_refresh(
            cairn_protocol::message::ERROR_CODE_SESSION_EXPIRED
        ));
        assert!(!rows_error_requires_refresh(
            cairn_protocol::message::ERROR_CODE_UNAUTHORIZED
        ));
        assert!(!rows_error_requires_refresh(0));
    }

    #[test]
    fn a_cancelled_query_is_not_revived_by_a_status_refresh() {
        use gpui_kit::gpui::AppContext as _;
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let _ = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..gpui_kit::gpui::WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let app = cx.new(|cx| CairnApp::new(window, cx));

                    app.update(cx, |this, cx| {
                        this.query.coordinator.set_cancelled(true);
                        let id = this.query.query_id();
                        this.refresh_results(cx);
                        assert!(!this.query.is_searching());
                        assert_eq!(
                            this.query.query_id(),
                            id,
                            "a status refresh must not issue a query behind a stop"
                        );

                        this.query.coordinator.set_cancelled(false);
                        this.refresh_results(cx);
                        assert!(
                            this.query.is_searching(),
                            "an explicit state resumes the query"
                        );
                    });

                    cx.quit();
                    app
                },
            );
        });
    }

    #[test]
    fn cancelling_a_query_marks_it_stopped_and_moves_the_id() {
        use gpui_kit::gpui::AppContext as _;
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let _ = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..gpui_kit::gpui::WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let app = cx.new(|cx| CairnApp::new(window, cx));

                    app.update(cx, |this, cx| {
                        this.query.search_input.set_text("report");
                        this.request_result_set(ResultSetChange::InPlace, cx);
                        assert!(this.query.is_searching());
                        let before = this.query.query_id();
                        this.cancel_in_flight_query(cx);
                        assert!(!this.query.is_searching());
                        assert!(this.query.is_cancelled());
                        assert_eq!(
                            this.query.query_id(),
                            before + 1,
                            "the late answer belongs to a superseded id"
                        );
                    });

                    cx.quit();
                    app
                },
            );
        });
    }

    #[test]
    fn build_search_command_forwards_exclusion_settings() {
        use gpui_kit::gpui::AppContext as _;
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let _ = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..gpui_kit::gpui::WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let app = cx.new(|cx| CairnApp::new(window, cx));

                    app.update(cx, |this, _cx| {
                        this.settings.exclude_hidden = true;
                        this.settings.exclude_system = true;
                        let cmd = this.build_search_command(true);
                        assert!(cmd.defaults.exclude_hidden);
                        assert!(cmd.defaults.exclude_system);

                        this.settings.exclude_hidden = false;
                        this.settings.exclude_system = false;
                        let cmd = this.build_search_command(true);
                        assert!(!cmd.defaults.exclude_hidden);
                        assert!(!cmd.defaults.exclude_system);
                    });

                    cx.quit();
                    app
                },
            );
        });
    }

    #[test]
    fn build_search_command_forwards_an_empty_query_scope() {
        use cairn_protocol::message::SourceId;
        use cairn_protocol::status::{SourceKind, SourceStatusSummary, VolumeState};
        use gpui_kit::gpui::AppContext as _;

        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let _ = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..gpui_kit::gpui::WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let app = cx.new(|cx| CairnApp::new(window, cx));

                    app.update(cx, |this, _cx| {
                        this.service.sources = vec![SourceStatusSummary {
                            source_id: SourceId(1000),
                            kind: SourceKind::Folder,
                            root_path: r"D:\Work".to_string(),
                            volume_guid: String::new(),
                            status: VolumeState::Synced,
                            indexed_count: 1,
                            live_watch_enabled: true,
                        }];
                        this.query.source_scope = Some(SourceId(1000));

                        let command = this.build_search_command(true);
                        assert_eq!(command.query, "");
                        assert_eq!(command.source_scope, Some(SourceId(1000)));
                    });

                    cx.quit();
                    app
                },
            );
        });
    }

    #[test]
    fn protocol_query_errors_drive_rejection_and_scope_recovery() {
        use cairn_protocol::message::SourceId;
        use cairn_protocol::message::{ERROR_CODE_INVALID_REQUEST, ERROR_CODE_QUERY_TOO_COMPLEX};
        use gpui_kit::gpui::AppContext as _;

        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let _ = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..gpui_kit::gpui::WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let app = cx.new(|cx| CairnApp::new(window, cx));

                    app.update(cx, |this, cx| {
                        this.results.summary.set(3, 300);
                        this.apply_query_error(true, ERROR_CODE_QUERY_TOO_COMPLEX, cx);
                        assert_eq!(
                            this.query.rejection,
                            Some(QueryRejection::TooManyContentTerms)
                        );
                        assert!(this.results.table.total_rows() == 0);
                        assert!(!this.results.summary.is_known());

                        this.query.source_scope = Some(SourceId(7));
                        this.apply_query_error(true, ERROR_CODE_INVALID_REQUEST, cx);
                        assert_eq!(
                            this.query.source_scope, None,
                            "an invalid source scope is dropped before the replacement query"
                        );
                    });

                    cx.quit();
                    app
                },
            );
        });
    }

    #[test]
    fn degraded_query_result_sets_notice_and_syncs_applied_sort_until_cleared() {
        use cairn_core::property_store::PropertyKind;
        use cairn_core::sort::{SortColumn, SortDirection, SortSpec};
        use cairn_protocol::message::{QueryDegradedReason, ResponsePayload};
        use gpui_kit::gpui::AppContext as _;

        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let _ = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..gpui_kit::gpui::WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let app = cx.new(|cx| CairnApp::new(window, cx));

                    app.update(cx, |this, cx| {
                        this.results.table.sort_spec =
                            SortSpec::single(SortColumn::Length, SortDirection::Descending);
                        let degraded = QueryDegradedReason::PropertyIndexDisabled {
                            requested: vec![PropertyKind::Length],
                        };
                        let fallback_sort =
                            SortSpec::single(SortColumn::Name, SortDirection::Ascending);
                        this.apply_query_payload(
                            true,
                            ResponsePayload::QueryResult {
                                query_id: 1,
                                session_id: 9,
                                total_matches: 1,
                                total_bytes: 42,
                                first_page: Vec::new(),
                                applied_sort: fallback_sort.clone(),
                                degraded: Some(degraded.clone()),
                                index_cursor: cairn_protocol::message::IndexCursor::ZERO,
                            },
                            cx,
                        );
                        assert_eq!(this.query.degraded, Some(degraded));
                        assert_eq!(this.results.table.sort_spec, fallback_sort);

                        this.apply_query_payload(
                            true,
                            ResponsePayload::QueryResult {
                                query_id: 2,
                                session_id: 10,
                                total_matches: 0,
                                total_bytes: 0,
                                first_page: Vec::new(),
                                applied_sort: SortSpec::default(),
                                degraded: None,
                                index_cursor: cairn_protocol::message::IndexCursor::ZERO,
                            },
                            cx,
                        );
                        assert_eq!(this.query.degraded, None);
                    });

                    cx.quit();
                    app
                },
            );
        });
    }

    #[test]
    fn stale_disjoint_page_with_follow_up_skips_redundant_notify() {
        assert!(!should_notify_after_page(100..300, &(500..520), true));
        assert!(should_notify_after_page(100..300, &(290..310), true));
        assert!(should_notify_after_page(100..300, &(500..520), false));
        assert!(should_notify_after_page(100..100, &(500..520), true));
    }
}

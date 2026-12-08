// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Live index change watching and coalesced background table refresh orchestration.
//!
//! Keeps one dedicated Named Pipe connection parked on `WaitForIndexChange` while the main window
//! is visible and connected. Every observed index revision updates volume statuses immediately and
//! schedules a bounded, coalesced background refresh once loading and foreground edits settle.

use crate::app::CairnApp;
use crate::search::ResultSetChange;
use cairn_client::client::ClientError;
use cairn_protocol::message::ResponsePayload;
use cairn_protocol::status::VolumeStatusSummary;
use gpui_kit::gpui::{AsyncApp, Context, Task};
use std::time::{Duration, Instant};

const LIVE_WAIT_TIMEOUT_MS: u32 = 25_000;
const LIVE_RETRY_INTERVAL: Duration = Duration::from_millis(250);
const LIVE_REFRESH_COALESCE: Duration = Duration::from_millis(100);
const LIVE_REFRESH_MIN_INTERVAL: Duration = Duration::from_millis(300);
const STATUS_MAX_CONSECUTIVE_FAILURES: u32 = 3;
const STATUS_MAX_CONNECT_FAILURES: u32 = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WatchFailure {
    Connect,
    Request,
}

fn failure_limit(kind: WatchFailure) -> u32 {
    match kind {
        WatchFailure::Connect => STATUS_MAX_CONNECT_FAILURES,
        WatchFailure::Request => STATUS_MAX_CONSECUTIVE_FAILURES,
    }
}

fn failure_is_terminal(kind: WatchFailure, consecutive_failures: u32) -> bool {
    consecutive_failures >= failure_limit(kind)
}

pub(crate) fn volume_status_visibility_changed(
    previous: &[VolumeStatusSummary],
    next: &[VolumeStatusSummary],
) -> bool {
    previous.len() != next.len()
        || previous.iter().zip(next).any(|(old, new)| {
            old.drive_letter != new.drive_letter
                || old.volume_guid != new.volume_guid
                || old.status != new.status
                || old.usn_enabled != new.usn_enabled
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RefreshContext {
    pub table_visible: bool,
    pub can_background_refresh: bool,
    pub ui_busy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LiveRefreshAction {
    None,
    RefreshNow,
    Schedule(Duration),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LiveIndexTracker {
    observed_revision: Option<u64>,
    synced_revision: Option<u64>,
    was_loading: bool,
    last_refresh_at: Option<Instant>,
    timer_armed: bool,
}

impl LiveIndexTracker {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn reset_for_watch(&mut self, currently_loading: bool) {
        self.observed_revision = None;
        self.synced_revision = None;
        self.was_loading = currently_loading;
        self.timer_armed = false;
    }

    pub(crate) fn is_stale(&self) -> bool {
        self.observed_revision.is_some() && self.observed_revision != self.synced_revision
    }

    pub(crate) fn note_query_dispatched(&mut self, is_live_background: bool, now: Instant) {
        self.synced_revision = self.observed_revision;
        if is_live_background {
            self.last_refresh_at = Some(now);
        }
        self.timer_armed = false;
    }

    pub(crate) fn on_revision_observed(
        &mut self,
        revision: u64,
        now_loading: bool,
        ctx: RefreshContext,
        now: Instant,
    ) -> LiveRefreshAction {
        let settled_from_load = self.was_loading && !now_loading;
        self.was_loading = now_loading;

        let Some(previous) = self.observed_revision else {
            self.observed_revision = Some(revision);
            if settled_from_load {
                return self.plan_if_stale(now_loading, ctx, now, true);
            }
            self.synced_revision = Some(revision);
            return LiveRefreshAction::None;
        };

        self.observed_revision = Some(revision);
        if revision == previous && !settled_from_load {
            return self.plan_if_stale(now_loading, ctx, now, false);
        }
        self.plan_if_stale(now_loading, ctx, now, settled_from_load)
    }

    pub(crate) fn plan_pending(
        &mut self,
        now_loading: bool,
        ctx: RefreshContext,
        now: Instant,
    ) -> LiveRefreshAction {
        self.plan_if_stale(now_loading, ctx, now, false)
    }

    pub(crate) fn on_timer_fired(
        &mut self,
        now_loading: bool,
        ctx: RefreshContext,
    ) -> LiveRefreshAction {
        self.timer_armed = false;
        if !self.is_stale()
            || now_loading
            || !ctx.table_visible
            || !ctx.can_background_refresh
            || ctx.ui_busy
        {
            return LiveRefreshAction::None;
        }
        LiveRefreshAction::RefreshNow
    }

    fn plan_if_stale(
        &mut self,
        now_loading: bool,
        ctx: RefreshContext,
        now: Instant,
        immediate: bool,
    ) -> LiveRefreshAction {
        if !self.is_stale()
            || now_loading
            || !ctx.table_visible
            || !ctx.can_background_refresh
            || ctx.ui_busy
        {
            return LiveRefreshAction::None;
        }
        if immediate {
            self.timer_armed = false;
            return LiveRefreshAction::RefreshNow;
        }
        if self.timer_armed {
            return LiveRefreshAction::None;
        }
        let since_last = self
            .last_refresh_at
            .map(|at| now.saturating_duration_since(at))
            .unwrap_or(LIVE_REFRESH_MIN_INTERVAL);
        let delay = LIVE_REFRESH_MIN_INTERVAL
            .saturating_sub(since_last)
            .max(LIVE_REFRESH_COALESCE);
        self.timer_armed = true;
        LiveRefreshAction::Schedule(delay)
    }
}

pub(crate) struct LiveIndexWatch {
    generation: u64,
    _ui_task: Task<()>,
    tokio_abort: tokio::task::AbortHandle,
}

impl Drop for LiveIndexWatch {
    fn drop(&mut self) {
        self.tokio_abort.abort();
    }
}

enum WatchEvent {
    Revision {
        revision: u64,
        volumes: Vec<VolumeStatusSummary>,
    },
    Error(ClientError),
    Unsupported,
}

impl CairnApp {
    fn live_refresh_context(&self) -> RefreshContext {
        RefreshContext {
            table_visible: !self.location_profile().is_local_listing,
            can_background_refresh: self.query.coordinator.can_background_refresh()
                && self.query.rejection.is_none(),
            ui_busy: self.rename.draft.is_some()
                || self.rename.in_flight
                || self.delete_in_flight
                || self.results.column_drag.is_some(),
        }
    }

    pub(crate) fn stop_index_watch(&mut self) {
        self.service.index_watch = None;
        self.service.live_refresh_timer = None;
        self.service.live_refresh.reset();
    }

    pub(crate) fn note_index_query_dispatched(&mut self, is_live_background: bool) {
        self.service.live_refresh_timer = None;
        self.service
            .live_refresh
            .note_query_dispatched(is_live_background, Instant::now());
    }

    pub(crate) fn ensure_index_watch(&mut self, cx: &mut Context<'_, Self>) {
        if self.service.index_watch.is_some() || !self.service_polling_allowed() {
            return;
        }
        let generation = self.service.next_index_watch_generation();
        self.service
            .live_refresh
            .reset_for_watch(self.service.status.is_any_loading());

        let runtime = crate::service::ipc_tasks::get_tokio_runtime();
        let session = self.service.session.clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let watch_task = runtime.spawn(async move {
            let mut client: Option<cairn_client::client::CairnClient> = None;
            let mut since_revision = 0u64;
            let mut fresh_connection = false;
            let mut consecutive_failures = 0u32;

            loop {
                if client.is_none() {
                    match session.connect_dedicated().await {
                        Ok(connected) => {
                            client = Some(connected);
                            since_revision = 0;
                            fresh_connection = true;
                            consecutive_failures = 0;
                        }
                        Err(error) => {
                            if error.is_protocol_incompatible() || error.is_unauthorized() {
                                let _ = tx.send(WatchEvent::Error(error));
                                break;
                            }
                            consecutive_failures += 1;
                            if failure_is_terminal(WatchFailure::Connect, consecutive_failures) {
                                let _ = tx.send(WatchEvent::Error(error));
                                break;
                            }
                            tokio::time::sleep(LIVE_RETRY_INTERVAL).await;
                            continue;
                        }
                    }
                }

                let outcome = client
                    .as_mut()
                    .expect("watcher client was just connected")
                    .wait_for_index_change(since_revision, LIVE_WAIT_TIMEOUT_MS)
                    .await;
                let was_fresh = fresh_connection;
                fresh_connection = false;

                match outcome {
                    Ok(envelope) => {
                        consecutive_failures = 0;
                        let ResponsePayload::IndexRevision { revision } = envelope.payload else {
                            let _ = tx.send(WatchEvent::Error(ClientError::UnexpectedResponse));
                            break;
                        };
                        since_revision = revision;
                        if tx
                            .send(WatchEvent::Revision {
                                revision,
                                volumes: envelope.volumes,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(error) => {
                        client = None;
                        since_revision = 0;
                        if error.is_protocol_incompatible() || error.is_unauthorized() {
                            let _ = tx.send(WatchEvent::Error(error));
                            break;
                        }
                        if was_fresh
                            && !matches!(error, ClientError::Timeout)
                            && session.get_status().await.is_ok()
                        {
                            let _ = tx.send(WatchEvent::Unsupported);
                            break;
                        }
                        consecutive_failures += 1;
                        if failure_is_terminal(WatchFailure::Request, consecutive_failures) {
                            let _ = tx.send(WatchEvent::Error(error));
                            break;
                        }
                        tokio::time::sleep(LIVE_RETRY_INTERVAL).await;
                    }
                }
            }
        });
        let tokio_abort = watch_task.abort_handle();

        let ui_task = cx.spawn(async move |this, cx: &mut AsyncApp| {
            while let Some(event) = rx.recv().await {
                let keep_going = this
                    .update(cx, |this: &mut CairnApp, cx| {
                        if !this.service_polling_allowed() {
                            return false;
                        }
                        match event {
                            WatchEvent::Revision { revision, volumes } => {
                                let visible_change = volume_status_visibility_changed(
                                    &this.service.status.volumes,
                                    &volumes,
                                );
                                this.apply_volume_statuses(volumes, cx);
                                if visible_change {
                                    cx.notify();
                                }
                                if this.any_folder_source_loading() {
                                    this.refresh_sources(cx);
                                }
                                let action = this.service.live_refresh.on_revision_observed(
                                    revision,
                                    this.service.status.is_any_loading(),
                                    this.live_refresh_context(),
                                    Instant::now(),
                                );
                                this.apply_live_refresh_action(action, cx);
                                true
                            }
                            WatchEvent::Error(error) => {
                                this.service.connection.note_client_error(&error);
                                cx.notify();
                                false
                            }
                            WatchEvent::Unsupported => false,
                        }
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
            watch_task.abort();
            let _ = this.update(cx, |this: &mut CairnApp, _| {
                if this
                    .service
                    .index_watch
                    .as_ref()
                    .is_some_and(|watch| watch.generation == generation)
                {
                    this.service.index_watch = None;
                    this.service.live_refresh_timer = None;
                }
            });
        });

        self.service.index_watch = Some(LiveIndexWatch {
            generation,
            _ui_task: ui_task,
            tokio_abort,
        });
    }

    pub(crate) fn maybe_schedule_live_refresh(&mut self, cx: &mut Context<'_, Self>) {
        if !self.service_polling_allowed() {
            return;
        }
        let action = self.service.live_refresh.plan_pending(
            self.service.status.is_any_loading(),
            self.live_refresh_context(),
            Instant::now(),
        );
        self.apply_live_refresh_action(action, cx);
    }

    fn apply_live_refresh_action(&mut self, action: LiveRefreshAction, cx: &mut Context<'_, Self>) {
        match action {
            LiveRefreshAction::None => {}
            LiveRefreshAction::RefreshNow => {
                self.service.live_refresh_timer = None;
                self.run_live_background_refresh(cx);
            }
            LiveRefreshAction::Schedule(delay) => {
                self.service.live_refresh_timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(delay).await;
                    let _ = this.update(cx, |this: &mut CairnApp, cx| {
                        this.service.live_refresh_timer = None;
                        if !this.service_polling_allowed() {
                            return;
                        }
                        let next = this.service.live_refresh.on_timer_fired(
                            this.service.status.is_any_loading(),
                            this.live_refresh_context(),
                        );
                        if next == LiveRefreshAction::RefreshNow {
                            this.run_live_background_refresh(cx);
                        }
                    });
                }));
            }
        }
    }

    fn run_live_background_refresh(&mut self, cx: &mut Context<'_, Self>) {
        if !self.query.coordinator.can_background_refresh()
            || self.location_profile().is_local_listing
            || self.query.rejection.is_some()
        {
            return;
        }
        self.run_query_for_live_refresh(ResultSetChange::Background, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        LIVE_REFRESH_COALESCE, LIVE_REFRESH_MIN_INTERVAL, LiveIndexTracker, LiveRefreshAction,
        RefreshContext, WatchFailure, failure_is_terminal, volume_status_visibility_changed,
    };
    use cairn_protocol::status::{VolumeState, VolumeStatusSummary};
    use std::time::{Duration, Instant};

    fn ready_ctx() -> RefreshContext {
        RefreshContext {
            table_visible: true,
            can_background_refresh: true,
            ui_busy: false,
        }
    }

    fn volume(status: VolumeState, indexed_count: u64) -> VolumeStatusSummary {
        VolumeStatusSummary {
            drive_letter: 'C',
            volume_guid: "guid-c".to_string(),
            status,
            indexed_count,
            usn_enabled: true,
        }
    }

    #[test]
    fn each_status_failure_kind_has_its_own_terminal_window() {
        assert!(!failure_is_terminal(WatchFailure::Request, 2));
        assert!(failure_is_terminal(WatchFailure::Request, 3));
        assert!(!failure_is_terminal(WatchFailure::Connect, 39));
        assert!(failure_is_terminal(WatchFailure::Connect, 40));
    }

    #[test]
    fn a_growing_count_alone_does_not_repaint_the_window() {
        let previous = volume(VolumeState::CatchingUp(0), 8_192);
        let next = volume(VolumeState::CatchingUp(0), 16_384);
        assert!(
            !volume_status_visibility_changed(
                std::slice::from_ref(&previous),
                std::slice::from_ref(&next)
            ),
            "an indexed count that nothing renders must not schedule a frame"
        );

        let synced = volume(VolumeState::Synced, 16_384);
        assert!(
            volume_status_visibility_changed(
                std::slice::from_ref(&previous),
                std::slice::from_ref(&synced)
            ),
            "the visible volume state changing must repaint"
        );
        assert!(
            volume_status_visibility_changed(&[], std::slice::from_ref(&synced)),
            "a volume appearing must repaint"
        );
    }

    #[test]
    fn synced_revision_advance_schedules_coalesced_live_refresh() {
        let t0 = Instant::now();
        let mut tracker = LiveIndexTracker::default();
        tracker.reset_for_watch(false);

        assert_eq!(
            tracker.on_revision_observed(5, false, ready_ctx(), t0),
            LiveRefreshAction::None,
            "initial baseline observation must not duplicate the startup probe"
        );
        assert!(!tracker.is_stale());

        assert_eq!(
            tracker.on_revision_observed(6, false, ready_ctx(), t0 + Duration::from_secs(1)),
            LiveRefreshAction::Schedule(LIVE_REFRESH_COALESCE),
            "any post-sync index revision change must schedule a background table refresh"
        );
        assert_eq!(
            tracker.on_revision_observed(7, false, ready_ctx(), t0 + Duration::from_millis(1020)),
            LiveRefreshAction::None,
            "a burst while a timer is armed must coalesce instead of resetting forever"
        );
        assert_eq!(
            tracker.on_timer_fired(false, ready_ctx()),
            LiveRefreshAction::RefreshNow
        );
        tracker.note_query_dispatched(true, t0 + Duration::from_millis(1100));
        assert!(!tracker.is_stale());

        assert_eq!(
            tracker.on_revision_observed(8, false, ready_ctx(), t0 + Duration::from_millis(1150)),
            LiveRefreshAction::Schedule(LIVE_REFRESH_MIN_INTERVAL - Duration::from_millis(50)),
            "consecutive live bursts are throttled by the minimum refresh interval"
        );
    }

    #[test]
    fn loading_volumes_wait_and_refresh_immediately_once_synced() {
        let t0 = Instant::now();
        let mut tracker = LiveIndexTracker::default();
        tracker.reset_for_watch(true);

        assert_eq!(
            tracker.on_revision_observed(1, true, ready_ctx(), t0),
            LiveRefreshAction::None
        );
        assert_eq!(
            tracker.on_revision_observed(2, true, ready_ctx(), t0 + Duration::from_millis(100)),
            LiveRefreshAction::None,
            "a growing index must not be queried before loading settles"
        );
        assert_eq!(
            tracker.on_revision_observed(3, false, ready_ctx(), t0 + Duration::from_millis(200)),
            LiveRefreshAction::RefreshNow,
            "once loading ends, the final result set refreshes immediately"
        );
    }

    #[test]
    fn busy_ui_or_in_flight_query_defers_and_flushes_on_idle() {
        let t0 = Instant::now();
        let mut tracker = LiveIndexTracker::default();
        tracker.reset_for_watch(false);
        assert_eq!(
            tracker.on_revision_observed(10, false, ready_ctx(), t0),
            LiveRefreshAction::None
        );

        let renaming = RefreshContext {
            ui_busy: true,
            ..ready_ctx()
        };
        assert_eq!(
            tracker.on_revision_observed(11, false, renaming, t0 + Duration::from_secs(1)),
            LiveRefreshAction::None,
            "an active rename must not be disrupted by a background refresh"
        );
        assert!(tracker.is_stale());

        assert_eq!(
            tracker.plan_pending(false, ready_ctx(), t0 + Duration::from_secs(2)),
            LiveRefreshAction::Schedule(LIVE_REFRESH_COALESCE),
            "clearing the busy state must flush the deferred revision"
        );
    }

    #[test]
    fn revision_arriving_during_in_flight_query_is_not_dropped() {
        let t0 = Instant::now();
        let mut tracker = LiveIndexTracker::default();
        tracker.reset_for_watch(false);
        tracker.on_revision_observed(20, false, ready_ctx(), t0);
        tracker.note_query_dispatched(false, t0 + Duration::from_millis(10));

        let searching = RefreshContext {
            can_background_refresh: false,
            ..ready_ctx()
        };
        assert_eq!(
            tracker.on_revision_observed(21, false, searching, t0 + Duration::from_millis(20)),
            LiveRefreshAction::None
        );
        assert!(
            tracker.is_stale(),
            "a revision observed after dispatch must remain stale until re-queried"
        );
        assert_eq!(
            tracker.plan_pending(false, ready_ctx(), t0 + Duration::from_millis(30)),
            LiveRefreshAction::Schedule(LIVE_REFRESH_COALESCE)
        );
    }

    #[test]
    fn service_restart_lowering_revision_still_triggers_refresh() {
        let t0 = Instant::now();
        let mut tracker = LiveIndexTracker::default();
        tracker.reset_for_watch(false);
        tracker.on_revision_observed(42, false, ready_ctx(), t0);

        assert_eq!(
            tracker.on_revision_observed(1, false, ready_ctx(), t0 + Duration::from_secs(1)),
            LiveRefreshAction::Schedule(LIVE_REFRESH_COALESCE),
            "a service restart that resets revision below the prior cursor must still refresh"
        );
    }

    #[test]
    fn hide_to_tray_stops_watch_and_noop_refresh_keeps_snippet_preview() {
        use crate::app::CairnApp;
        use crate::table::snippets::{SnippetPreviewState, SnippetPreviewTrigger};
        use cairn_protocol::message::{FileRowData, ResponsePayload};
        use gpui_kit::gpui::AppContext as _;

        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(false);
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
                        let row = FileRowData {
                            name: "notes.txt".to_string(),
                            path: r"C:\work".to_string(),
                            size: 120,
                            snippets: vec!["matched line".to_string()],
                            ..Default::default()
                        };
                        let payload =
                            |session_id: u64, row: FileRowData| ResponsePayload::QueryResult {
                                query_id: 1,
                                session_id,
                                total_matches: 1,
                                total_bytes: row.size,
                                first_page: vec![row],
                                applied_sort: Default::default(),
                                degraded: None,
                            };
                        assert!(this.apply_query_payload(true, payload(1, row.clone()), cx));
                        this.results.table.select_row(0, false);
                        this.results.snippet_preview = Some(SnippetPreviewState {
                            row_path: r"C:\work\notes.txt".to_string(),
                            trigger: SnippetPreviewTrigger::Pinned,
                            badge_hovered: false,
                            card_hovered: false,
                        });

                        assert!(
                            !this.apply_query_payload(false, payload(2, row.clone()), cx),
                            "an unchanged live refresh must report no visual change"
                        );
                        assert!(
                            this.results.snippet_preview.is_some(),
                            "an unchanged background refresh must keep the active snippet preview"
                        );
                        assert_eq!(
                            this.results.table.selected_indices,
                            std::collections::HashSet::from([0])
                        );

                        let mut updated = row;
                        updated.size = 240;
                        assert!(
                            this.apply_query_payload(false, payload(3, updated), cx),
                            "a file size update must report a visible table change"
                        );
                        assert_eq!(this.results.table.row(0).map(|r| r.size), Some(240));
                        assert_eq!(
                            this.results.table.selected_indices,
                            std::collections::HashSet::from([0]),
                            "the updated file keeps its selection"
                        );

                        this.service.connection.mark_connected();
                        this.ensure_index_watch(cx);
                        assert!(this.service.index_watch.is_some());
                        this.hide_to_tray(cx);
                        assert!(
                            this.service.index_watch.is_none(),
                            "hiding to tray must immediately tear down the live watcher"
                        );
                    });
                    app
                },
            );
            cx.quit();
        });
    }
}

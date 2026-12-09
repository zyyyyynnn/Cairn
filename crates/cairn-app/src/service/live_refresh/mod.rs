// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Live index change watching and coalesced background table refresh orchestration.
//!
//! Keeps one dedicated Named Pipe connection parked on `WaitForIndexChange` while the main window
//! is visible, connected, and viewing an indexed location. Updates flow through a single-slot
//! latest-only watch channel so bursts never queue unbounded volume snapshots. The controller owns
//! both the watch task and the single coalesce timer so armed state can never desynchronize.

mod tracker;

pub(crate) use tracker::{
    LiveIndexTracker, LiveRefreshAction, RefreshContext, volume_status_visibility_changed,
};

use self::tracker::{WatchRetryDecision, WatchRetryPolicy};
use crate::app::CairnApp;
use crate::search::ResultSetChange;
use cairn_client::client::ClientError;
use cairn_protocol::message::{
    ERROR_CODE_TOO_MANY_WATCHERS, IndexCursor, MAX_WAIT_FOR_INDEX_CHANGE_MS, ResponsePayload,
};
use cairn_protocol::status::VolumeStatusSummary;
use gpui_kit::gpui::{AsyncApp, Context, Task};
use std::sync::Arc;
use std::time::Instant;

struct LiveIndexWatch {
    generation: u64,
    _ui_task: Task<()>,
    tokio_abort: tokio::task::AbortHandle,
}

impl Drop for LiveIndexWatch {
    fn drop(&mut self) {
        self.tokio_abort.abort();
    }
}

#[derive(Default)]
pub(crate) struct LiveRefreshController {
    generation: u64,
    watch: Option<LiveIndexWatch>,
    timer: Option<Task<()>>,
    tracker: LiveIndexTracker,
}

impl LiveRefreshController {
    pub(crate) fn clear(&mut self) {
        self.watch = None;
        self.timer = None;
        self.tracker.reset();
    }

    pub(crate) fn stop_watch_keep_sync(&mut self) {
        self.watch = None;
        self.timer = None;
        self.tracker.set_timer_armed(false);
    }

    pub(crate) fn is_watching(&self) -> bool {
        self.watch.is_some()
    }

    fn begin_watch(&mut self, currently_loading: bool) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.tracker.reset_for_watch(currently_loading);
        self.generation
    }

    fn install_watch(&mut self, watch: LiveIndexWatch) {
        self.watch = Some(watch);
    }

    fn clear_watch_if_generation(&mut self, generation: u64) {
        if self
            .watch
            .as_ref()
            .is_some_and(|watch| watch.generation == generation)
        {
            self.watch = None;
            self.timer = None;
            self.tracker.set_timer_armed(false);
        }
    }

    fn note_background_refresh_dispatched(&mut self, now: Instant) {
        self.timer = None;
        self.tracker.note_background_refresh_dispatched(now);
    }

    fn note_background_refresh_failed(&mut self, now: Instant) {
        self.tracker.note_background_refresh_failed(now);
    }

    fn note_user_query_dispatched(&mut self) {
        self.tracker.note_user_query_dispatched();
    }

    fn note_query_applied(&mut self, cursor: IndexCursor) {
        self.timer = None;
        self.tracker.note_query_applied(cursor);
    }

    fn on_cursor_observed(
        &mut self,
        cursor: IndexCursor,
        now_loading: bool,
        ctx: RefreshContext,
        now: Instant,
    ) -> LiveRefreshAction {
        self.tracker
            .on_cursor_observed(cursor, now_loading, ctx, now)
    }

    fn plan_pending(
        &mut self,
        now_loading: bool,
        ctx: RefreshContext,
        now: Instant,
    ) -> LiveRefreshAction {
        self.tracker.plan_pending(now_loading, ctx, now)
    }

    fn on_timer_fired(&mut self, now_loading: bool, ctx: RefreshContext) -> LiveRefreshAction {
        self.timer = None;
        self.tracker.on_timer_fired(now_loading, ctx)
    }

    fn clear_timer(&mut self) {
        self.timer = None;
        self.tracker.set_timer_armed(false);
    }

    fn set_timer(&mut self, task: Task<()>) {
        self.timer = Some(task);
        self.tracker.set_timer_armed(true);
    }
}

enum WatchUpdate {
    Revision {
        cursor: IndexCursor,
        volumes: Vec<VolumeStatusSummary>,
    },
    Error(ClientError),
}

impl CairnApp {
    fn should_watch_index(&self) -> bool {
        self.service_polling_allowed() && !self.location_profile().is_local_listing
    }

    fn live_refresh_context(&self) -> RefreshContext {
        RefreshContext {
            table_visible: !self.location_profile().is_local_listing,
            can_background_refresh: self.query.coordinator.can_background_refresh()
                && self.query.rejection.is_none(),
            ui_busy: self.rename.draft.is_some()
                || self.rename.in_flight
                || self.delete_in_flight
                || self.results.column_drag.is_some()
                || self.results.rows_scroll.sync.is_dragging()
                || self.result_menu_dismiss.is_some()
                || self.open_group_menu.is_some()
                || self.modal_overlay_open
                || self.query.is_fetching_more,
        }
    }

    pub(crate) fn stop_index_watch(&mut self) {
        self.service.live_refresh.clear();
    }

    pub(crate) fn note_background_refresh_dispatched(&mut self) {
        self.service
            .live_refresh
            .note_background_refresh_dispatched(Instant::now());
    }

    pub(crate) fn note_background_refresh_failed(&mut self) {
        self.service
            .live_refresh
            .note_background_refresh_failed(Instant::now());
    }

    pub(crate) fn note_user_query_dispatched(&mut self) {
        self.service.live_refresh.note_user_query_dispatched();
    }

    pub(crate) fn note_query_cursor_applied(&mut self, cursor: IndexCursor) {
        self.service.live_refresh.note_query_applied(cursor);
    }

    pub(crate) fn reconcile_index_watch(&mut self, cx: &mut Context<'_, Self>) {
        if !self.should_watch_index() {
            self.service.live_refresh.stop_watch_keep_sync();
            return;
        }
        if self.service.live_refresh.is_watching() {
            return;
        }
        let generation = self
            .service
            .live_refresh
            .begin_watch(self.service.status.is_any_loading());

        let runtime = crate::service::ipc_tasks::get_tokio_runtime();
        let session = self.service.session.clone();
        let (tx, mut rx) = tokio::sync::watch::channel::<Option<Arc<WatchUpdate>>>(None);
        let watch_task = runtime.spawn(async move {
            let mut client: Option<cairn_client::client::CairnClient> = None;
            let mut since = IndexCursor::ZERO;
            let mut retry_policy = WatchRetryPolicy::default();

            loop {
                if client.is_none() {
                    match session.connect_dedicated().await {
                        Ok(connected) => {
                            client = Some(connected);
                            since = IndexCursor::ZERO;
                            retry_policy.on_connected();
                        }
                        Err(error) => {
                            if error.is_protocol_incompatible() || error.is_unauthorized() {
                                let _ = tx.send(Some(Arc::new(WatchUpdate::Error(error))));
                                break;
                            }
                            match retry_policy.on_connect_failure() {
                                WatchRetryDecision::Terminal => {
                                    let _ = tx.send(Some(Arc::new(WatchUpdate::Error(error))));
                                    break;
                                }
                                WatchRetryDecision::Retry(delay) => {
                                    tokio::time::sleep(delay).await;
                                }
                            }
                            continue;
                        }
                    }
                }

                let outcome = client
                    .as_mut()
                    .expect("watcher client was just connected")
                    .wait_for_index_change(since, MAX_WAIT_FOR_INDEX_CHANGE_MS)
                    .await;

                match outcome {
                    Ok(envelope) => {
                        if since == IndexCursor::ZERO {
                            retry_policy.on_baseline_response();
                        } else {
                            retry_policy.on_listener_response();
                        }
                        let ResponsePayload::IndexRevision { cursor } = envelope.payload else {
                            let _ = tx.send(Some(Arc::new(WatchUpdate::Error(
                                ClientError::UnexpectedResponse,
                            ))));
                            break;
                        };
                        since = cursor;
                        if tx
                            .send(Some(Arc::new(WatchUpdate::Revision {
                                cursor,
                                volumes: envelope.volumes,
                            })))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(error) => {
                        if error.server_protocol_code() == Some(ERROR_CODE_TOO_MANY_WATCHERS) {
                            tokio::time::sleep(retry_policy.on_throttled()).await;
                            continue;
                        }
                        client = None;
                        since = IndexCursor::ZERO;
                        if error.is_protocol_incompatible() || error.is_unauthorized() {
                            let _ = tx.send(Some(Arc::new(WatchUpdate::Error(error))));
                            break;
                        }
                        if matches!(error, ClientError::Timeout) {
                            tokio::time::sleep(retry_policy.on_throttled()).await;
                            continue;
                        }
                        match retry_policy.on_request_failure() {
                            WatchRetryDecision::Terminal => {
                                let _ = tx.send(Some(Arc::new(WatchUpdate::Error(error))));
                                break;
                            }
                            WatchRetryDecision::Retry(delay) => {
                                tokio::time::sleep(delay).await;
                            }
                        }
                    }
                }
            }
        });
        let tokio_abort = watch_task.abort_handle();

        let ui_task = cx.spawn(async move |this, cx: &mut AsyncApp| {
            while rx.changed().await.is_ok() {
                let Some(event) = rx.borrow_and_update().clone() else {
                    continue;
                };
                let keep_going = this
                    .update(cx, |this: &mut CairnApp, cx| {
                        if !this.should_watch_index() {
                            return false;
                        }
                        match event.as_ref() {
                            WatchUpdate::Revision { cursor, volumes } => {
                                let visible_change = volume_status_visibility_changed(
                                    &this.service.status.volumes,
                                    volumes,
                                );
                                this.apply_volume_statuses(volumes.clone(), cx);
                                if visible_change {
                                    cx.notify();
                                }
                                if this.any_folder_source_loading() {
                                    this.refresh_sources(cx);
                                }
                                let ctx = this.live_refresh_context();
                                let action = this.service.live_refresh.on_cursor_observed(
                                    *cursor,
                                    this.service.status.is_any_loading(),
                                    ctx,
                                    Instant::now(),
                                );
                                this.apply_live_refresh_action(action, cx);
                                this.mark_background_search_tabs_dirty();
                                true
                            }
                            WatchUpdate::Error(error) => {
                                this.service.connection.note_client_error(error);
                                cx.notify();
                                false
                            }
                        }
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
            watch_task.abort();
            let _ = this.update(cx, |this: &mut CairnApp, _| {
                this.service
                    .live_refresh
                    .clear_watch_if_generation(generation);
            });
        });

        self.service.live_refresh.install_watch(LiveIndexWatch {
            generation,
            _ui_task: ui_task,
            tokio_abort,
        });
    }

    pub(crate) fn maybe_schedule_live_refresh(&mut self, cx: &mut Context<'_, Self>) {
        self.reconcile_index_watch(cx);
        self.finish_live_refresh(cx);
    }

    pub(crate) fn finish_live_refresh(&mut self, cx: &mut Context<'_, Self>) {
        if !self.should_watch_index() {
            return;
        }
        let ctx = self.live_refresh_context();
        let action = self.service.live_refresh.plan_pending(
            self.service.status.is_any_loading(),
            ctx,
            Instant::now(),
        );
        self.apply_live_refresh_action(action, cx);
    }

    fn apply_live_refresh_action(&mut self, action: LiveRefreshAction, cx: &mut Context<'_, Self>) {
        match action {
            LiveRefreshAction::None => {}
            LiveRefreshAction::RefreshNow => {
                self.service.live_refresh.clear_timer();
                self.run_live_background_refresh(cx);
            }
            LiveRefreshAction::Schedule(delay) => {
                let task = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(delay).await;
                    let _ = this.update(cx, |this: &mut CairnApp, cx| {
                        let ctx = this.live_refresh_context();
                        let next = this
                            .service
                            .live_refresh
                            .on_timer_fired(this.service.status.is_any_loading(), ctx);
                        if !this.should_watch_index() {
                            return;
                        }
                        if next == LiveRefreshAction::RefreshNow {
                            this.run_live_background_refresh(cx);
                        }
                    });
                });
                self.service.live_refresh.set_timer(task);
            }
        }
    }

    fn run_live_background_refresh(&mut self, cx: &mut Context<'_, Self>) {
        if !self.query.coordinator.can_background_refresh()
            || self.location_profile().is_local_listing
            || self.query.rejection.is_some()
            || self.query.is_fetching_more
        {
            return;
        }
        self.run_query_for_live_refresh(ResultSetChange::Background, cx);
    }
}

#[cfg(test)]
mod tests {
    use cairn_protocol::message::{IndexCursor, SourceId};
    use cairn_protocol::status::{VolumeState, VolumeStatusSummary};
    use std::time::{Duration, Instant};

    #[cfg(windows)]
    #[test]
    fn live_index_watch_auto_refreshes_table_rows_on_revision_bump_and_cold_start_skew() {
        use crate::app::CairnApp;
        use cairn_protocol::framed::FramedPipeStream;
        use cairn_protocol::message::{
            ClientRequest, Envelope, FileRowData, PROTOCOL_VERSION, ResponsePayload,
        };
        use gpui_kit::AppContext as _;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU64, Ordering};
        use tokio::net::windows::named_pipe::ServerOptions;
        use tokio::sync::Notify;

        let pipe = format!(
            r"\\.\pipe\cairn-app-live-refresh-test-{}",
            std::process::id() ^ 0x5A3C
        );
        let epoch = 99u64;
        let revision = Arc::new(AtomicU64::new(1));
        let notify = Arc::new(Notify::new());
        let rt = crate::service::ipc_tasks::get_tokio_runtime();

        let srv_pipe = pipe.clone();
        let srv_rev = Arc::clone(&revision);
        let srv_notify = Arc::clone(&notify);
        let server_task = rt.spawn(async move {
            let mut server = ServerOptions::new()
                .first_pipe_instance(true)
                .create(&srv_pipe)
                .unwrap();
            loop {
                if server.connect().await.is_err() {
                    break;
                }
                let connected = server;
                server = match ServerOptions::new()
                    .first_pipe_instance(false)
                    .create(&srv_pipe)
                {
                    Ok(next) => next,
                    Err(_) => break,
                };
                let rev = Arc::clone(&srv_rev);
                let notify = Arc::clone(&srv_notify);
                tokio::spawn(async move {
                    let mut stream = FramedPipeStream::new(connected);
                    let mut buf = [0u8; 4096];
                    loop {
                        while let Some(req) = stream.try_decode::<ClientRequest>().unwrap_or(None) {
                            let cur = rev.load(Ordering::SeqCst);
                            let make_row = |size: u64| FileRowData {
                                frn: 10,
                                name: "notes.txt".to_string(),
                                path: r"C:\work".to_string(),
                                size,
                                modified_ts: size as i64,
                                created_ts: 1,
                                is_dir: false,
                                flags: 0,
                                name_highlights: Vec::new(),
                                path_highlights: Vec::new(),
                                snippets: Vec::new(),
                                properties: None,
                                source_id: SourceId(2),
                            };
                            let payload = match req {
                                ClientRequest::Hello { .. } => ResponsePayload::HelloAck {
                                    server_protocol_version: u32::from(PROTOCOL_VERSION),
                                    caller_is_admin: false,
                                },
                                ClientRequest::Query {
                                    query_id,
                                    sort_spec,
                                    ..
                                } => ResponsePayload::QueryResult {
                                    query_id,
                                    session_id: cur,
                                    total_matches: 1,
                                    total_bytes: cur * 100,
                                    first_page: vec![make_row(cur * 100)],
                                    applied_sort: sort_spec,
                                    degraded: None,
                                    index_cursor: IndexCursor {
                                        epoch,
                                        revision: cur,
                                    },
                                },
                                ClientRequest::WaitForIndexChange { since, timeout_ms } => {
                                    let notified = notify.notified();
                                    tokio::pin!(notified);
                                    notified.as_mut().enable();
                                    let now_cursor = IndexCursor {
                                        epoch,
                                        revision: rev.load(Ordering::SeqCst),
                                    };
                                    if now_cursor == since && timeout_ms > 0 {
                                        let _ = tokio::time::timeout(
                                            Duration::from_millis(u64::from(timeout_ms)),
                                            notified,
                                        )
                                        .await;
                                    }
                                    ResponsePayload::IndexRevision {
                                        cursor: IndexCursor {
                                            epoch,
                                            revision: rev.load(Ordering::SeqCst),
                                        },
                                    }
                                }
                                ClientRequest::GetStatus => ResponsePayload::StatusAck,
                                _ => ResponsePayload::StatusAck,
                            };
                            let envelope = Envelope {
                                volumes: vec![VolumeStatusSummary {
                                    drive_letter: 'C',
                                    volume_guid: "guid-c".to_string(),
                                    status: VolumeState::Synced,
                                    indexed_count: 1,
                                    usn_enabled: true,
                                }],
                                payload,
                            };
                            if stream
                                .write_frame(PROTOCOL_VERSION, &envelope)
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                        match stream.read_more(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(_) => {}
                        }
                    }
                });
            }
        });

        let app_rev = Arc::clone(&revision);
        let app_notify = Arc::clone(&notify);
        crate::app::test_support::with_test_app(move |cx: &mut gpui_kit::gpui::App| {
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
                        this.service.session = cairn_client::ServiceSession::for_pipe(pipe.clone());
                        this.service.connection.mark_connected();
                        this.apply_query_payload(
                            true,
                            ResponsePayload::QueryResult {
                                query_id: 1,
                                session_id: 1,
                                total_matches: 1,
                                total_bytes: 100,
                                first_page: vec![FileRowData {
                                    frn: 10,
                                    name: "notes.txt".to_string(),
                                    path: r"C:\work".to_string(),
                                    size: 100,
                                    modified_ts: 100,
                                    created_ts: 1,
                                    is_dir: false,
                                    flags: 0,
                                    name_highlights: Vec::new(),
                                    path_highlights: Vec::new(),
                                    snippets: Vec::new(),
                                    properties: None,
                                    source_id: SourceId(2),
                                }],
                                applied_sort: Default::default(),
                                degraded: None,
                                index_cursor: IndexCursor { epoch, revision: 1 },
                            },
                            cx,
                        );
                        this.results.table.select_row(0, false);
                        app_rev.store(2, Ordering::SeqCst);
                        this.reconcile_index_watch(cx);
                    });

                    let app_watch = app.clone();
                    cx.spawn(async move |cx| {
                        let deadline = Instant::now() + Duration::from_secs(5);
                        while Instant::now() < deadline {
                            let size = app_watch
                                .read_with(cx, |this, _| this.results.table.row(0).map(|r| r.size));
                            if size == Some(200) {
                                break;
                            }
                            cx.background_executor()
                                .timer(Duration::from_millis(20))
                                .await;
                        }
                        app_watch.read_with(cx, |this, _| {
                            assert_eq!(
                                this.results.table.row(0).map(|r| r.size),
                                Some(200),
                                "cold-start skew before watch connect must auto-refresh"
                            );
                            assert!(this.results.table.selected_indices.contains(&0));
                        });

                        app_rev.store(3, Ordering::SeqCst);
                        app_notify.notify_waiters();

                        let deadline = Instant::now() + Duration::from_secs(5);
                        while Instant::now() < deadline {
                            let size = app_watch
                                .read_with(cx, |this, _| this.results.table.row(0).map(|r| r.size));
                            if size == Some(300) {
                                break;
                            }
                            cx.background_executor()
                                .timer(Duration::from_millis(20))
                                .await;
                        }
                        app_watch.update(cx, |this, _| {
                            assert_eq!(
                                this.results.table.row(0).map(|r| r.size),
                                Some(300),
                                "subsequent live index change must auto-refresh table rows"
                            );
                            assert!(this.results.table.selected_indices.contains(&0));
                            this.stop_index_watch();
                        });
                        server_task.abort();
                        cx.update(|cx| cx.quit());
                    })
                    .detach();

                    app
                },
            );
        });
    }
}

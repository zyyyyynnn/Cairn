// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Pure state machine for live index cursor tracking and coalesced refresh scheduling.
//!
//! `observed_cursor` is updated exclusively by `WaitForIndexChange` notifications, while
//! `synced_cursor` is updated exclusively when a `QueryResult` is applied to the table. Separating
//! the two guarantees that changes arriving between an initial probe query and watch connection,
//! during an in-flight query, or across a service restart epoch boundary are never swallowed.

use cairn_protocol::message::IndexCursor;
use cairn_protocol::status::VolumeStatusSummary;
use std::time::{Duration, Instant};

pub(super) const LIVE_REFRESH_COALESCE: Duration = Duration::from_millis(100);
pub(super) const LIVE_REFRESH_MIN_INTERVAL: Duration = Duration::from_millis(300);
pub(super) const LIVE_REFRESH_MAX_BACKGROUND_FAILURES: u32 = 6;
pub(super) const LIVE_REFRESH_BACKOFF_MAX: Duration = Duration::from_secs(30);

fn background_backoff(failures: u32) -> Duration {
    if failures == 0 {
        return Duration::ZERO;
    }
    let shift = (failures - 1).min(6);
    LIVE_REFRESH_MIN_INTERVAL
        .saturating_mul(1u32 << shift)
        .min(LIVE_REFRESH_BACKOFF_MAX)
}
pub(super) const WATCH_MAX_CONSECUTIVE_FAILURES: u32 = 3;
pub(super) const WATCH_MAX_CONNECT_FAILURES: u32 = 40;
pub(super) const WATCH_RETRY_BASE: Duration = Duration::from_millis(250);
pub(super) const WATCH_RETRY_MAX: Duration = Duration::from_secs(2);

pub(super) fn backoff_delay(failures: u32) -> Duration {
    let shift = failures.saturating_sub(1).min(3);
    WATCH_RETRY_BASE
        .saturating_mul(1u32 << shift)
        .min(WATCH_RETRY_MAX)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WatchFailure {
    Connect,
    Request,
}

pub(super) fn failure_is_terminal(kind: WatchFailure, consecutive_failures: u32) -> bool {
    let limit = match kind {
        WatchFailure::Connect => WATCH_MAX_CONNECT_FAILURES,
        WatchFailure::Request => WATCH_MAX_CONSECUTIVE_FAILURES,
    };
    consecutive_failures >= limit
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WatchRetryDecision {
    Retry(Duration),
    Terminal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct WatchRetryPolicy {
    connect_failures: u32,
    request_failures: u32,
    throttled: u32,
}

impl WatchRetryPolicy {
    pub(super) fn on_connected(&mut self) {
        self.connect_failures = 0;
    }

    pub(super) fn on_baseline_response(&mut self) {
        self.reset_response_counters(false);
    }

    pub(super) fn on_listener_response(&mut self) {
        self.reset_response_counters(true);
    }

    fn reset_response_counters(&mut self, clear_throttled: bool) {
        self.connect_failures = 0;
        self.request_failures = 0;
        if clear_throttled {
            self.throttled = 0;
        }
    }

    pub(super) fn on_connect_failure(&mut self) -> WatchRetryDecision {
        self.connect_failures = self.connect_failures.saturating_add(1);
        if failure_is_terminal(WatchFailure::Connect, self.connect_failures) {
            WatchRetryDecision::Terminal
        } else {
            WatchRetryDecision::Retry(backoff_delay(self.connect_failures))
        }
    }

    pub(super) fn on_request_failure(&mut self) -> WatchRetryDecision {
        self.request_failures = self.request_failures.saturating_add(1);
        if failure_is_terminal(WatchFailure::Request, self.request_failures) {
            WatchRetryDecision::Terminal
        } else {
            WatchRetryDecision::Retry(backoff_delay(self.request_failures))
        }
    }

    pub(super) fn on_throttled(&mut self) -> Duration {
        self.throttled = self.throttled.saturating_add(1);
        backoff_delay(self.throttled)
    }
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

#[derive(Clone, Copy, Debug)]
struct BackgroundFailure {
    cursor: Option<IndexCursor>,
    failures: u32,
    backoff_until: Instant,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LiveIndexTracker {
    observed_cursor: Option<IndexCursor>,
    synced_cursor: Option<IndexCursor>,
    was_loading: bool,
    last_refresh_at: Option<Instant>,
    timer_armed: bool,
    background_failure: Option<BackgroundFailure>,
}

impl LiveIndexTracker {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn reset_for_watch(&mut self, currently_loading: bool) {
        self.observed_cursor = None;
        self.was_loading = currently_loading;
        self.timer_armed = false;
        self.reset_background_failures();
    }

    fn reset_background_failures(&mut self) {
        self.background_failure = None;
    }

    pub(crate) fn note_user_query_dispatched(&mut self) {
        self.reset_background_failures();
    }

    pub(crate) fn note_background_refresh_failed(&mut self, now: Instant) {
        let failures = match self.background_failure {
            Some(failure) if failure.cursor == self.observed_cursor => {
                failure.failures.saturating_add(1)
            }
            _ => 1,
        };
        self.background_failure = Some(BackgroundFailure {
            cursor: self.observed_cursor,
            failures,
            backoff_until: now + background_backoff(failures),
        });
    }

    fn background_circuit_open(&self) -> bool {
        self.background_failure
            .is_some_and(|failure| failure.failures >= LIVE_REFRESH_MAX_BACKGROUND_FAILURES)
    }

    pub(crate) fn is_stale(&self) -> bool {
        matches!(
            (self.observed_cursor, self.synced_cursor),
            (Some(observed), Some(synced)) if observed != synced
        )
    }

    pub(crate) fn set_timer_armed(&mut self, armed: bool) {
        self.timer_armed = armed;
    }

    pub(crate) fn note_background_refresh_dispatched(&mut self, now: Instant) {
        self.timer_armed = false;
        self.last_refresh_at = Some(now);
    }

    pub(crate) fn note_query_applied(&mut self, cursor: IndexCursor) {
        self.timer_armed = false;
        if cursor != IndexCursor::ZERO {
            self.synced_cursor = Some(cursor);
            if self.observed_cursor == Some(cursor) {
                self.reset_background_failures();
            }
        }
    }

    pub(crate) fn on_cursor_observed(
        &mut self,
        cursor: IndexCursor,
        now_loading: bool,
        ctx: RefreshContext,
        now: Instant,
    ) -> LiveRefreshAction {
        let settled_from_load = self.was_loading && !now_loading;
        self.was_loading = now_loading;
        if cursor != IndexCursor::ZERO {
            let advanced = self.observed_cursor != Some(cursor);
            self.observed_cursor = Some(cursor);
            if advanced {
                self.reset_background_failures();
            }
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
            || self.background_circuit_open()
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
        &self,
        now_loading: bool,
        ctx: RefreshContext,
        now: Instant,
        immediate: bool,
    ) -> LiveRefreshAction {
        if !self.is_stale()
            || self.background_circuit_open()
            || now_loading
            || !ctx.table_visible
            || !ctx.can_background_refresh
            || ctx.ui_busy
        {
            return LiveRefreshAction::None;
        }
        if immediate {
            return LiveRefreshAction::RefreshNow;
        }
        if self.timer_armed {
            return LiveRefreshAction::None;
        }
        let since_last = self
            .last_refresh_at
            .map(|at| now.saturating_duration_since(at))
            .unwrap_or(LIVE_REFRESH_MIN_INTERVAL);
        let mut delay = LIVE_REFRESH_MIN_INTERVAL
            .saturating_sub(since_last)
            .max(LIVE_REFRESH_COALESCE);
        if let Some(failure) = self.background_failure {
            delay = delay.max(failure.backoff_until.saturating_duration_since(now));
        }
        LiveRefreshAction::Schedule(delay)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        LIVE_REFRESH_COALESCE, LIVE_REFRESH_MIN_INTERVAL, LiveIndexTracker, LiveRefreshAction,
        RefreshContext, WatchRetryDecision, WatchRetryPolicy, volume_status_visibility_changed,
    };
    use cairn_protocol::message::IndexCursor;
    use cairn_protocol::status::{VolumeState, VolumeStatusSummary};
    use std::time::{Duration, Instant};

    fn ready_ctx() -> RefreshContext {
        RefreshContext {
            table_visible: true,
            can_background_refresh: true,
            ui_busy: false,
        }
    }

    fn cursor(epoch: u64, revision: u64) -> IndexCursor {
        IndexCursor { epoch, revision }
    }

    #[test]
    fn cold_start_change_between_probe_and_watch_connect_triggers_refresh() {
        let mut tracker = LiveIndexTracker::default();
        let t0 = Instant::now();

        tracker.note_query_applied(cursor(10, 1));
        assert_eq!(
            tracker.on_cursor_observed(cursor(10, 1), false, ready_ctx(), t0),
            LiveRefreshAction::None,
            "matching baseline cursor must not schedule a redundant refresh"
        );

        let mut lagged = LiveIndexTracker::default();
        lagged.note_query_applied(cursor(10, 1));
        assert_eq!(
            lagged.on_cursor_observed(cursor(10, 2), false, ready_ctx(), t0),
            LiveRefreshAction::Schedule(LIVE_REFRESH_COALESCE),
            "a mutation that occurred before watch connected must not be swallowed as baseline"
        );
    }

    #[test]
    fn watch_arriving_before_probe_query_reconciles_on_query_apply() {
        let mut tracker = LiveIndexTracker::default();
        let t0 = Instant::now();

        assert_eq!(
            tracker.on_cursor_observed(cursor(10, 2), false, ready_ctx(), t0),
            LiveRefreshAction::None,
            "do not refresh before the initial query establishes synced_cursor"
        );

        tracker.note_query_applied(cursor(10, 1));
        assert_eq!(
            tracker.plan_pending(false, ready_ctx(), t0),
            LiveRefreshAction::Schedule(LIVE_REFRESH_COALESCE),
            "an initial query that ran before cursor 2 must refresh immediately on completion"
        );

        tracker.note_query_applied(cursor(10, 2));
        assert_eq!(
            tracker.plan_pending(false, ready_ctx(), t0),
            LiveRefreshAction::None
        );
    }

    #[test]
    fn service_restart_with_identical_revision_number_triggers_refresh() {
        let mut tracker = LiveIndexTracker::default();
        let t0 = Instant::now();
        tracker.note_query_applied(cursor(10, 5));
        assert_eq!(
            tracker.on_cursor_observed(cursor(10, 5), false, ready_ctx(), t0),
            LiveRefreshAction::None
        );

        assert_eq!(
            tracker.on_cursor_observed(cursor(11, 5), false, ready_ctx(), t0),
            LiveRefreshAction::Schedule(LIVE_REFRESH_COALESCE),
            "a new service epoch with the same revision number must still refresh"
        );
    }

    #[test]
    fn tracker_coalesces_bursts_throttles_and_defers_while_busy() {
        let mut tracker = LiveIndexTracker::default();
        let t0 = Instant::now();
        tracker.note_query_applied(cursor(1, 10));

        assert_eq!(
            tracker.on_cursor_observed(cursor(1, 11), false, ready_ctx(), t0),
            LiveRefreshAction::Schedule(LIVE_REFRESH_COALESCE)
        );
        tracker.set_timer_armed(true);
        assert_eq!(
            tracker.on_cursor_observed(cursor(1, 12), false, ready_ctx(), t0),
            LiveRefreshAction::None,
            "an already-armed timer coalesces bursts without rescheduling"
        );
        assert_eq!(
            tracker.on_timer_fired(false, ready_ctx()),
            LiveRefreshAction::RefreshNow
        );

        let t1 = t0 + LIVE_REFRESH_COALESCE;
        tracker.note_background_refresh_dispatched(t1);
        tracker.note_query_applied(cursor(1, 12));

        let t2 = t1 + Duration::from_millis(40);
        assert_eq!(
            tracker.on_cursor_observed(cursor(1, 13), false, ready_ctx(), t2),
            LiveRefreshAction::Schedule(LIVE_REFRESH_MIN_INTERVAL - Duration::from_millis(40))
        );

        let busy = RefreshContext {
            ui_busy: true,
            ..ready_ctx()
        };
        assert_eq!(
            tracker.on_timer_fired(false, busy),
            LiveRefreshAction::None,
            "busy UI defers refresh until editing, menus, or paging finish"
        );
        assert!(tracker.is_stale());
        assert_eq!(
            tracker.plan_pending(false, ready_ctx(), t2 + LIVE_REFRESH_MIN_INTERVAL),
            LiveRefreshAction::Schedule(LIVE_REFRESH_COALESCE)
        );
    }

    #[test]
    fn tracker_refreshes_immediately_when_initial_loading_finishes() {
        let mut tracker = LiveIndexTracker::default();
        let t0 = Instant::now();
        tracker.reset_for_watch(true);
        tracker.note_query_applied(cursor(1, 3));

        assert_eq!(
            tracker.on_cursor_observed(cursor(1, 4), true, ready_ctx(), t0),
            LiveRefreshAction::None
        );
        assert_eq!(
            tracker.on_cursor_observed(cursor(1, 5), false, ready_ctx(), t0),
            LiveRefreshAction::RefreshNow
        );
    }

    #[test]
    fn watch_retry_policy_separates_connect_and_request_budgets() {
        let mut policy = WatchRetryPolicy::default();
        assert_eq!(
            policy.on_connect_failure(),
            WatchRetryDecision::Retry(Duration::from_millis(250))
        );
        assert_eq!(
            policy.on_connect_failure(),
            WatchRetryDecision::Retry(Duration::from_millis(500))
        );
        policy.on_connected();
        assert_eq!(
            policy.on_connect_failure(),
            WatchRetryDecision::Retry(Duration::from_millis(250))
        );
        assert_eq!(
            policy.on_request_failure(),
            WatchRetryDecision::Retry(Duration::from_millis(250))
        );
        assert_eq!(
            policy.on_request_failure(),
            WatchRetryDecision::Retry(Duration::from_millis(500))
        );
        assert_eq!(policy.on_request_failure(), WatchRetryDecision::Terminal);
        policy.on_listener_response();
        assert_eq!(
            policy.on_request_failure(),
            WatchRetryDecision::Retry(Duration::from_millis(250))
        );
    }

    #[test]
    fn watch_retry_policy_connect_budget_is_terminal_at_the_limit() {
        let mut policy = WatchRetryPolicy::default();
        for _ in 1..40 {
            assert!(matches!(
                policy.on_connect_failure(),
                WatchRetryDecision::Retry(_)
            ));
        }
        assert_eq!(policy.on_connect_failure(), WatchRetryDecision::Terminal);
    }

    #[test]
    fn watch_retry_policy_throttle_backoff_caps_without_terminating() {
        let mut policy = WatchRetryPolicy::default();
        assert_eq!(policy.on_throttled(), Duration::from_millis(250));
        assert_eq!(policy.on_throttled(), Duration::from_millis(500));
        assert_eq!(policy.on_throttled(), Duration::from_millis(1000));
        assert_eq!(policy.on_throttled(), Duration::from_millis(2000));
        assert_eq!(policy.on_throttled(), Duration::from_millis(2000));
    }

    #[test]
    fn watch_retry_throttle_survives_baseline_probes_and_resets_on_progress() {
        let mut policy = WatchRetryPolicy::default();
        assert_eq!(policy.on_throttled(), Duration::from_millis(250));
        assert_eq!(policy.on_throttled(), Duration::from_millis(500));

        policy.on_baseline_response();
        assert_eq!(
            policy.on_throttled(),
            Duration::from_millis(1000),
            "a baseline probe response (since at zero) must not reset the throttle counter"
        );

        policy.on_listener_response();
        assert_eq!(
            policy.on_throttled(),
            Duration::from_millis(250),
            "a real listener success resets the throttle counter"
        );

        let mut policy = WatchRetryPolicy::default();
        assert_eq!(
            policy.on_request_failure(),
            WatchRetryDecision::Retry(Duration::from_millis(250))
        );
        policy.on_baseline_response();
        assert_eq!(
            policy.on_request_failure(),
            WatchRetryDecision::Retry(Duration::from_millis(250)),
            "connect/request counters keep resetting on any Ok response, probes included"
        );
    }

    #[test]
    fn background_failure_backoff_grows_then_circuit_opens_at_the_ceiling() {
        let mut tracker = LiveIndexTracker::default();
        let t0 = Instant::now();
        tracker.note_query_applied(cursor(1, 1));
        assert_eq!(
            tracker.on_cursor_observed(cursor(1, 2), false, ready_ctx(), t0),
            LiveRefreshAction::Schedule(LIVE_REFRESH_COALESCE)
        );

        let mut now = t0;
        for expected in [300u64, 600, 1200, 2400, 4800] {
            tracker.note_background_refresh_dispatched(now);
            tracker.note_background_refresh_failed(now);
            assert_eq!(
                tracker.plan_pending(false, ready_ctx(), now),
                LiveRefreshAction::Schedule(Duration::from_millis(expected)),
                "consecutive failures for the same observed cursor must back off"
            );
            now += Duration::from_millis(expected);
        }

        tracker.note_background_refresh_dispatched(now);
        tracker.note_background_refresh_failed(now);
        assert_eq!(
            tracker.plan_pending(false, ready_ctx(), now),
            LiveRefreshAction::None,
            "the circuit-breaker ceiling stops automatic retries for this cursor"
        );
        assert_eq!(
            tracker.on_timer_fired(false, ready_ctx()),
            LiveRefreshAction::None,
            "an armed timer must not bypass the open circuit"
        );
    }

    #[test]
    fn background_failure_state_resets_on_cursor_advance_and_user_query() {
        let mut tracker = LiveIndexTracker::default();
        let t0 = Instant::now();
        tracker.note_query_applied(cursor(1, 1));
        tracker.on_cursor_observed(cursor(1, 2), false, ready_ctx(), t0);
        tracker.note_background_refresh_dispatched(t0);
        tracker.note_background_refresh_failed(t0);
        tracker.note_background_refresh_failed(t0);
        assert_eq!(
            tracker.plan_pending(false, ready_ctx(), t0),
            LiveRefreshAction::Schedule(Duration::from_millis(600))
        );

        tracker.on_cursor_observed(
            cursor(1, 3),
            false,
            ready_ctx(),
            t0 + Duration::from_secs(10),
        );
        tracker.note_background_refresh_failed(t0 + Duration::from_secs(10));
        assert_eq!(
            tracker.plan_pending(false, ready_ctx(), t0 + Duration::from_secs(10)),
            LiveRefreshAction::Schedule(Duration::from_millis(300)),
            "an advanced observed cursor starts the backoff from the base delay"
        );

        tracker.note_background_refresh_failed(t0 + Duration::from_secs(10));
        tracker.note_user_query_dispatched();
        tracker.note_background_refresh_failed(t0 + Duration::from_secs(20));
        assert_eq!(
            tracker.plan_pending(false, ready_ctx(), t0 + Duration::from_secs(20)),
            LiveRefreshAction::Schedule(Duration::from_millis(300)),
            "a user-initiated query dispatch resets the failure streak"
        );
        assert!(tracker.is_stale());
    }

    #[test]
    fn volume_status_visibility_ignores_indexed_count_churn() {
        let before = vec![VolumeStatusSummary {
            drive_letter: 'C',
            volume_guid: "guid-c".to_string(),
            status: VolumeState::Synced,
            indexed_count: 100,
            usn_enabled: true,
        }];
        let mut count_only = before.clone();
        count_only[0].indexed_count = 101;
        assert!(!volume_status_visibility_changed(&before, &count_only));

        let mut state_change = before.clone();
        state_change[0].status = VolumeState::Rebuilding;
        assert!(volume_status_visibility_changed(&before, &state_change));
    }
}

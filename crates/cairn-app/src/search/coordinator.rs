// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Search query coordinator: short-window debounce, stale-timer token checks, explicit
//! immediate dispatch, and prior in-flight `Cancel` issuance before dispatching a newer query.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use cairn_protocol::message::{QueryDefaults, SortSpec, SourceId};

pub(crate) const SEARCH_COALESCE_WINDOW: Duration = Duration::from_millis(50);

static NEXT_QUERY_ID: AtomicU64 = AtomicU64::new(1);

static NEXT_DEBOUNCE_TOKEN: AtomicU64 = AtomicU64::new(1);

fn next_debounce_token() -> u64 {
    loop {
        let token = NEXT_DEBOUNCE_TOKEN.fetch_add(1, Ordering::Relaxed);
        if token != 0 {
            return token;
        }
    }
}

fn next_query_id() -> u64 {
    loop {
        let id = NEXT_QUERY_ID.fetch_add(1, Ordering::Relaxed);
        if id != 0 {
            return id;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SearchCommand {
    pub query: String,
    pub defaults: QueryDefaults,
    pub sort_spec: SortSpec,
    pub page_size: usize,
    pub reset_scroll_on_apply: bool,
    pub source_scope: Option<SourceId>,
}

pub(crate) trait ServiceTransport {
    fn send_cancel(&mut self, query_id: u64);
    fn send_query(&mut self, query_id: u64, command: SearchCommand);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SearchPlan {
    Dispatched { query_id: u64 },
    Debounced { token: u64, delay: Duration },
}

#[derive(Clone, Debug)]
struct PendingSearch {
    token: u64,
    command: SearchCommand,
}

#[derive(Debug)]
pub(crate) struct SearchCoordinator {
    debounce_window: Duration,
    current_query_id: u64,
    in_flight_query_id: Option<u64>,
    last_dispatch_at: Option<Instant>,
    debounce_token: u64,
    pending: Option<PendingSearch>,
    cancelled: bool,
    reset_scroll_pending: bool,
}

impl Default for SearchCoordinator {
    fn default() -> Self {
        Self::new(SEARCH_COALESCE_WINDOW)
    }
}

impl SearchCoordinator {
    pub fn new(debounce_window: Duration) -> Self {
        Self {
            debounce_window,
            current_query_id: 0,
            in_flight_query_id: None,
            last_dispatch_at: None,
            debounce_token: 0,
            pending: None,
            cancelled: false,
            reset_scroll_pending: false,
        }
    }

    pub fn current_query_id(&self) -> u64 {
        self.current_query_id
    }

    pub fn in_flight_query_id(&self) -> Option<u64> {
        self.in_flight_query_id
    }

    pub fn is_searching(&self) -> bool {
        self.in_flight_query_id.is_some() || self.pending.is_some()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    pub fn set_cancelled(&mut self, cancelled: bool) {
        self.cancelled = cancelled;
    }

    pub fn can_background_refresh(&self) -> bool {
        !self.cancelled && !self.is_searching()
    }

    pub fn schedule_text_edit(
        &mut self,
        command: SearchCommand,
        now: Instant,
        transport: &mut dyn ServiceTransport,
    ) -> SearchPlan {
        self.cancelled = false;
        let within_cooldown = self
            .last_dispatch_at
            .is_some_and(|prev| now.saturating_duration_since(prev) < self.debounce_window);

        if !within_cooldown && self.pending.is_none() && self.in_flight_query_id.is_none() {
            let query_id = self.dispatch_now(command, now, transport);
            return SearchPlan::Dispatched { query_id };
        }

        self.debounce_token = next_debounce_token();
        let token = self.debounce_token;
        self.pending = Some(PendingSearch { token, command });
        SearchPlan::Debounced {
            token,
            delay: self.debounce_window,
        }
    }

    pub fn dispatch_immediate(
        &mut self,
        command: SearchCommand,
        now: Instant,
        transport: &mut dyn ServiceTransport,
    ) -> u64 {
        self.cancelled = false;
        self.debounce_token = next_debounce_token();
        self.pending = None;
        self.dispatch_now(command, now, transport)
    }

    pub fn flush_debounced(
        &mut self,
        token: u64,
        now: Instant,
        transport: &mut dyn ServiceTransport,
    ) -> Option<u64> {
        let pending = self.pending.as_ref()?;
        if pending.token != token {
            return None;
        }
        let pending = self.pending.take().expect("checked pending");
        Some(self.dispatch_now(pending.command, now, transport))
    }

    pub fn cancel_in_flight(&mut self, transport: &mut dyn ServiceTransport) -> Option<u64> {
        self.debounce_token = next_debounce_token();
        self.pending = None;
        self.cancelled = true;
        self.reset_scroll_pending = false;
        self.current_query_id = next_query_id();
        let previous = self.in_flight_query_id.take();
        if let Some(old_qid) = previous {
            transport.send_cancel(old_qid);
        }
        previous
    }

    pub fn accept_response(&mut self, query_id: u64) -> Option<bool> {
        if query_id != self.current_query_id || self.cancelled {
            return None;
        }
        self.in_flight_query_id = None;
        Some(std::mem::take(&mut self.reset_scroll_pending))
    }

    fn dispatch_now(
        &mut self,
        command: SearchCommand,
        now: Instant,
        transport: &mut dyn ServiceTransport,
    ) -> u64 {
        if let Some(old_qid) = self.in_flight_query_id.take() {
            transport.send_cancel(old_qid);
        }
        self.current_query_id = next_query_id();
        let query_id = self.current_query_id;
        self.in_flight_query_id = Some(query_id);
        self.last_dispatch_at = Some(now);
        self.reset_scroll_pending = command.reset_scroll_on_apply;
        transport.send_query(query_id, command);
        query_id
    }

    pub fn invalidate_in_flight(&mut self) {
        self.debounce_token = next_debounce_token();
        self.pending = None;
        self.cancelled = true;
        self.reset_scroll_pending = false;
        self.current_query_id = next_query_id();
        self.in_flight_query_id = None;
    }

    pub fn abort_waiting_on_error(&mut self, query_id: u64) -> bool {
        if query_id != self.current_query_id {
            return false;
        }
        self.in_flight_query_id = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    struct ManualClock {
        origin: Instant,
        elapsed: Cell<Duration>,
    }

    impl ManualClock {
        fn new() -> Self {
            Self {
                origin: Instant::now(),
                elapsed: Cell::new(Duration::ZERO),
            }
        }

        fn advance(&self, delta: Duration) {
            self.elapsed.set(self.elapsed.get() + delta);
        }

        fn now(&self) -> Instant {
            self.origin + self.elapsed.get()
        }
    }

    #[derive(Default)]
    struct RecordingTransport {
        events: Vec<TransportEvent>,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum TransportEvent {
        Cancel(u64),
        Query { query_id: u64, text: String },
    }

    impl ServiceTransport for RecordingTransport {
        fn send_cancel(&mut self, query_id: u64) {
            self.events.push(TransportEvent::Cancel(query_id));
        }

        fn send_query(&mut self, query_id: u64, command: SearchCommand) {
            self.events.push(TransportEvent::Query {
                query_id,
                text: command.query,
            });
        }
    }

    fn cmd(text: &str, reset_scroll: bool) -> SearchCommand {
        SearchCommand {
            query: text.to_string(),
            defaults: QueryDefaults::default(),
            sort_spec: SortSpec::default(),
            page_size: 100,
            reset_scroll_on_apply: reset_scroll,
            source_scope: None,
        }
    }

    #[test]
    fn leading_edit_dispatches_immediately_and_burst_edits_coalesce_with_cancel() {
        let clock = ManualClock::new();
        let mut transport = RecordingTransport::default();
        let mut coord = SearchCoordinator::new(Duration::from_millis(50));

        let first = coord.schedule_text_edit(cmd("c", true), clock.now(), &mut transport);
        let first_id = match first {
            SearchPlan::Dispatched { query_id } => query_id,
            other => panic!("expected immediate dispatch, got {other:?}"),
        };
        assert_ne!(first_id, 0);
        assert!(coord.is_searching());

        clock.advance(Duration::from_millis(15));
        let second = coord.schedule_text_edit(cmd("ca", true), clock.now(), &mut transport);
        let token1 = match second {
            SearchPlan::Debounced { token, delay } => {
                assert_eq!(delay, Duration::from_millis(50));
                token
            }
            other => panic!("expected debounce on rapid keystroke, got {other:?}"),
        };

        clock.advance(Duration::from_millis(15));
        let third = coord.schedule_text_edit(cmd("car", true), clock.now(), &mut transport);
        let token2 = match third {
            SearchPlan::Debounced { token, .. } => token,
            other => panic!("expected debounce on rapid keystroke, got {other:?}"),
        };
        assert_ne!(token1, token2);

        clock.advance(Duration::from_millis(50));
        assert_eq!(
            coord.flush_debounced(token1, clock.now(), &mut transport),
            None
        );

        let second_id = coord
            .flush_debounced(token2, clock.now(), &mut transport)
            .expect("latest debounce token flushes");
        assert_ne!(second_id, first_id);
        assert_eq!(
            transport.events,
            vec![
                TransportEvent::Query {
                    query_id: first_id,
                    text: "c".to_string()
                },
                TransportEvent::Cancel(first_id),
                TransportEvent::Query {
                    query_id: second_id,
                    text: "car".to_string()
                },
            ]
        );
        assert_eq!(coord.accept_response(first_id), None);
        assert_eq!(coord.accept_response(second_id), Some(true));
        assert!(!coord.is_searching());
    }

    #[test]
    fn immediate_trigger_supersedes_pending_debounce_and_cancels_in_flight() {
        let clock = ManualClock::new();
        let mut transport = RecordingTransport::default();
        let mut coord = SearchCoordinator::new(Duration::from_millis(50));

        let first_id = coord.dispatch_immediate(cmd("alpha", true), clock.now(), &mut transport);
        clock.advance(Duration::from_millis(10));
        let debounced = coord.schedule_text_edit(cmd("alpha b", true), clock.now(), &mut transport);
        let stale_token = match debounced {
            SearchPlan::Debounced { token, .. } => token,
            other => panic!("expected debounce while in flight, got {other:?}"),
        };

        let qid = coord.dispatch_immediate(cmd("beta", true), clock.now(), &mut transport);
        assert_ne!(qid, first_id);
        assert_eq!(
            coord.flush_debounced(stale_token, clock.now(), &mut transport),
            None
        );
        assert_eq!(
            transport.events,
            vec![
                TransportEvent::Query {
                    query_id: first_id,
                    text: "alpha".to_string()
                },
                TransportEvent::Cancel(first_id),
                TransportEvent::Query {
                    query_id: qid,
                    text: "beta".to_string()
                },
            ]
        );
    }

    #[test]
    fn cancelling_query_advances_id_and_blocks_background_refresh() {
        let clock = ManualClock::new();
        let mut transport = RecordingTransport::default();
        let mut coord = SearchCoordinator::new(Duration::from_millis(50));

        let first_id = coord.dispatch_immediate(cmd("report", true), clock.now(), &mut transport);
        assert_eq!(coord.cancel_in_flight(&mut transport), Some(first_id));
        assert!(coord.is_cancelled());
        assert!(!coord.is_searching());
        assert!(!coord.can_background_refresh());
        assert_ne!(coord.current_query_id(), first_id);
        assert_eq!(coord.accept_response(first_id), None);

        coord.set_cancelled(false);
        assert!(coord.can_background_refresh());
        let third_id = coord.dispatch_immediate(cmd("report", false), clock.now(), &mut transport);
        assert_ne!(third_id, first_id);
        assert_eq!(coord.accept_response(third_id), Some(false));
    }
}

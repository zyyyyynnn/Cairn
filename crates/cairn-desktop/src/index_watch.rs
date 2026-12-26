// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

//! One dedicated service connection with a latest-only revision stream.

use cairn_client::ServiceSession;
use cairn_client::client::ClientError;
use cairn_protocol::message::{
    ERROR_CODE_TOO_MANY_WATCHERS, IndexCursor, MAX_WAIT_FOR_INDEX_CHANGE_MS, ResponsePayload,
};
use cairn_protocol::status::VolumeStatusSummary;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

pub enum WatchUpdate {
    Revision {
        cursor: IndexCursor,
        baseline: bool,
        volumes: Vec<VolumeStatusSummary>,
    },
    Error(ClientError),
}

pub async fn watch_index(session: ServiceSession, tx: watch::Sender<Option<Arc<WatchUpdate>>>) {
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
                let baseline = since == IndexCursor::ZERO;
                if baseline {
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
                        baseline,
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
}

const WATCH_MAX_CONSECUTIVE_FAILURES: u32 = 3;
const WATCH_MAX_CONNECT_FAILURES: u32 = 40;
const WATCH_RETRY_BASE: Duration = Duration::from_millis(250);
const WATCH_RETRY_MAX: Duration = Duration::from_secs(2);

fn backoff_delay(failures: u32) -> Duration {
    let shift = failures.saturating_sub(1).min(3);
    WATCH_RETRY_BASE
        .saturating_mul(1u32 << shift)
        .min(WATCH_RETRY_MAX)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WatchFailure {
    Connect,
    Request,
}

fn failure_is_terminal(kind: WatchFailure, consecutive_failures: u32) -> bool {
    let limit = match kind {
        WatchFailure::Connect => WATCH_MAX_CONNECT_FAILURES,
        WatchFailure::Request => WATCH_MAX_CONSECUTIVE_FAILURES,
    };
    consecutive_failures >= limit
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WatchRetryDecision {
    Retry(Duration),
    Terminal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct WatchRetryPolicy {
    connect_failures: u32,
    request_failures: u32,
    throttled: u32,
}

impl WatchRetryPolicy {
    fn on_connected(&mut self) {
        self.connect_failures = 0;
    }

    fn on_baseline_response(&mut self) {
        self.reset_response_counters(false);
    }

    fn on_listener_response(&mut self) {
        self.reset_response_counters(true);
    }

    fn reset_response_counters(&mut self, clear_throttled: bool) {
        self.connect_failures = 0;
        self.request_failures = 0;
        if clear_throttled {
            self.throttled = 0;
        }
    }

    fn on_connect_failure(&mut self) -> WatchRetryDecision {
        self.connect_failures = self.connect_failures.saturating_add(1);
        if failure_is_terminal(WatchFailure::Connect, self.connect_failures) {
            WatchRetryDecision::Terminal
        } else {
            WatchRetryDecision::Retry(backoff_delay(self.connect_failures))
        }
    }

    fn on_request_failure(&mut self) -> WatchRetryDecision {
        self.request_failures = self.request_failures.saturating_add(1);
        if failure_is_terminal(WatchFailure::Request, self.request_failures) {
            WatchRetryDecision::Terminal
        } else {
            WatchRetryDecision::Retry(backoff_delay(self.request_failures))
        }
    }

    fn on_throttled(&mut self) -> Duration {
        self.throttled = self.throttled.saturating_add(1);
        backoff_delay(self.throttled)
    }
}

#[cfg(test)]
mod tests {
    use super::{WatchRetryDecision, WatchRetryPolicy};
    use std::time::Duration;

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

    #[cfg(windows)]
    mod reconnect {
        use super::super::{WatchUpdate, watch_index};
        use cairn_client::{FramedPipeStream, ServiceSession};
        use cairn_protocol::message::{
            ClientRequest, Envelope, IndexCursor, PROTOCOL_VERSION, ResponsePayload,
        };
        use std::time::Duration;
        use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
        use tokio::sync::watch;

        type Pipe = FramedPipeStream<NamedPipeServer>;

        async fn request(pipe: &mut Pipe) -> ClientRequest {
            loop {
                if let Some(req) = pipe.try_decode().unwrap() {
                    return req;
                }
                assert_ne!(pipe.read_more(&mut [0; 512]).await.unwrap(), 0);
            }
        }

        async fn respond(pipe: &mut Pipe, payload: ResponsePayload) {
            pipe.write_frame(
                PROTOCOL_VERSION,
                &Envelope {
                    volumes: Vec::new(),
                    payload,
                },
            )
            .await
            .unwrap();
        }

        async fn expect_poll(pipe: &mut Pipe, expected: IndexCursor) {
            let ClientRequest::WaitForIndexChange { since, .. } = request(pipe).await else {
                panic!("expected an index poll");
            };
            assert_eq!(since, expected);
        }

        #[tokio::test]
        async fn reconnect_distinguishes_a_fresh_baseline_from_an_idle_poll() {
            tokio::time::timeout(Duration::from_secs(10), async {
                let name = format!(r"\\.\pipe\cairn.watch.{}", std::process::id());
                let mut server = ServerOptions::new()
                    .first_pipe_instance(true)
                    .create(&name)
                    .unwrap();
                let (tx, mut rx) = watch::channel(None);
                let listener = tokio::spawn(watch_index(ServiceSession::for_pipe(&name), tx));
                for epoch in [17, 17, 22] {
                    server.connect().await.unwrap();
                    let mut pipe = FramedPipeStream::new(server);
                    server = ServerOptions::new().create(&name).unwrap();
                    assert!(matches!(
                        request(&mut pipe).await,
                        ClientRequest::Hello { .. }
                    ));
                    respond(
                        &mut pipe,
                        ResponsePayload::HelloAck {
                            server_protocol_version: PROTOCOL_VERSION.into(),
                            caller_is_admin: false,
                        },
                    )
                    .await;
                    let cursor = IndexCursor { epoch, revision: 9 };
                    expect_poll(&mut pipe, IndexCursor::ZERO).await;
                    for first in [true, false] {
                        respond(&mut pipe, ResponsePayload::IndexRevision { cursor }).await;
                        rx.changed().await.unwrap();
                        assert!(matches!(
                            rx.borrow_and_update().as_deref(),
                            Some(WatchUpdate::Revision {
                                cursor: actual,
                                baseline,
                                ..
                            }) if *actual == cursor && *baseline == first
                        ));
                        expect_poll(&mut pipe, cursor).await;
                    }
                    pipe.inner().disconnect().unwrap();
                }
                listener.abort();
            })
            .await
            .expect("watcher did not renew the pipe");
        }
    }
}

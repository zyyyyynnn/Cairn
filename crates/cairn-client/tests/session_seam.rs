// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![cfg(windows)]

use cairn_client::client::ClientError;
use cairn_client::codec::{encode_frame, try_decode_frame};
use cairn_client::message::{
    ClientRequest, Envelope, IndexCursor, PROTOCOL_VERSION, QueryDefaults, ResponsePayload,
    SortColumn, SortDirection, SortKey, SortSpec, SourceId,
};
use cairn_client::status::{
    IndexJournalStatus, PropertyIndexStatus, SourceKind, SourceStatusSummary, VolumeState,
};
use cairn_client::{CairnClient, ServiceSession};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::{Mutex, oneshot};

type SentQuery = (
    u64,
    String,
    QueryDefaults,
    SortSpec,
    usize,
    Option<SourceId>,
);

async fn with_test_timeout<T>(fut: impl Future<Output = T>) -> T {
    match tokio::time::timeout(Duration::from_secs(30), fut).await {
        Ok(value) => value,
        Err(_) => panic!("test future timed out after 30 seconds"),
    }
}

fn unique_pipe_name(tag: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    format!(
        r"\\.\pipe\cairn.client.seam.{tag}.{}.{seq}",
        std::process::id()
    )
}

async fn read_one_request(
    server: &mut NamedPipeServer,
    buf: &mut Vec<u8>,
) -> Option<ClientRequest> {
    let mut tmp = [0u8; 8192];
    loop {
        if let Some((consumed, req)) = try_decode_frame::<ClientRequest>(buf).expect("decode req") {
            buf.drain(0..consumed);
            return Some(req);
        }
        let n = server.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
}

async fn write_response(server: &mut NamedPipeServer, payload: ResponsePayload) {
    let frame = encode_frame(&Envelope {
        volumes: Vec::new(),
        payload,
    })
    .expect("encode response");
    server.write_all(&frame).await.expect("write response");
    server.flush().await.expect("flush response");
}

#[tokio::test]
async fn session_reuses_one_connection_per_slot_across_rpcs() {
    with_test_timeout(session_reuses_one_connection_per_slot_across_rpcs_body()).await;
}

async fn session_reuses_one_connection_per_slot_across_rpcs_body() {
    let pipe = unique_pipe_name("reuse");
    let server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&pipe)
        .expect("create server");

    let accepts = Arc::new(AtomicUsize::new(0));
    let hellos = Arc::new(AtomicUsize::new(0));
    let accepts_srv = accepts.clone();
    let hellos_srv = hellos.clone();
    let pipe_srv = pipe.clone();

    let server_task = tokio::spawn(async move {
        let mut server = server;
        let mut handlers = Vec::new();
        for _ in 0..2 {
            server.connect().await.expect("accept conn");
            accepts_srv.fetch_add(1, Ordering::SeqCst);
            let next = ServerOptions::new()
                .first_pipe_instance(false)
                .create(&pipe_srv)
                .expect("spare pipe");
            let hellos = hellos_srv.clone();
            handlers.push(tokio::spawn(async move {
                let mut buf = Vec::new();
                while let Some(req) = read_one_request(&mut server, &mut buf).await {
                    let reply = match req {
                        ClientRequest::Hello { .. } => {
                            hellos.fetch_add(1, Ordering::SeqCst);
                            ResponsePayload::HelloAck {
                                server_protocol_version: PROTOCOL_VERSION as u32,
                                caller_is_admin: false,
                            }
                        }
                        ClientRequest::GetStatus => ResponsePayload::StatusAck,
                        ClientRequest::Query {
                            query_id,
                            sort_spec,
                            ..
                        } => ResponsePayload::QueryResult {
                            query_id,
                            session_id: 77,
                            total_matches: 1,
                            total_bytes: 128,
                            first_page: Vec::new(),
                            applied_sort: sort_spec,
                            degraded: None,
                            index_cursor: IndexCursor::ZERO,
                        },
                        ClientRequest::GetSources => ResponsePayload::SourcesResult {
                            sources: vec![SourceStatusSummary {
                                source_id: SourceId(2),
                                kind: SourceKind::NtfsVolume,
                                root_path: r"C:\".to_string(),
                                volume_guid: "guid-c".to_string(),
                                status: VolumeState::Synced,
                                indexed_count: 100,
                                live_watch_enabled: true,
                            }],
                        },
                        ClientRequest::Rescan { volume_id } => ResponsePayload::RescanAck {
                            volume_id,
                            success: true,
                        },
                        ClientRequest::GetPropertyIndexStatus => {
                            ResponsePayload::PropertyIndexStatus {
                                status: PropertyIndexStatus::default(),
                            }
                        }
                        ClientRequest::GetIndexJournal { .. } => {
                            ResponsePayload::IndexJournalResult {
                                status: IndexJournalStatus::default(),
                                entries: Vec::new(),
                            }
                        }
                        ClientRequest::GetRows {
                            session_id, offset, ..
                        } => ResponsePayload::RowsResult {
                            session_id,
                            offset,
                            rows: Vec::new(),
                        },
                        other => panic!("unexpected request: {other:?}"),
                    };
                    write_response(&mut server, reply).await;
                }
            }));
            server = next;
        }
        for handler in handlers {
            let _ = handler.await;
        }
    });

    let session = ServiceSession::for_pipe(pipe);
    session.get_status().await.expect("status");
    session
        .query(
            1,
            "notes",
            QueryDefaults::default(),
            &SortSpec::default(),
            50,
            None,
        )
        .await
        .expect("query");
    session.get_rows(77, 50, 50).await.expect("get_rows");
    session.get_sources().await.expect("get_sources");
    session.rescan(None).await.expect("rescan");
    session
        .get_property_index_status()
        .await
        .expect("get_property_index_status");
    session
        .get_index_journal(0, 10)
        .await
        .expect("get_index_journal");
    drop(session);

    server_task.await.expect("server finish");
    assert_eq!(
        accepts.load(Ordering::SeqCst),
        2,
        "one query slot and one control slot"
    );
    assert_eq!(
        hellos.load(Ordering::SeqCst),
        2,
        "each slot greets its connection once and reuses it"
    );
}

#[tokio::test]
async fn session_reconnects_once_after_cached_pipe_closes() {
    with_test_timeout(session_reconnects_once_after_cached_pipe_closes_body()).await;
}

async fn session_reconnects_once_after_cached_pipe_closes_body() {
    let pipe = unique_pipe_name("reconnect");
    let first_server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&pipe)
        .expect("first server");

    let accepts = Arc::new(AtomicUsize::new(0));
    let hellos = Arc::new(AtomicUsize::new(0));
    let accepts_srv = accepts.clone();
    let hellos_srv = hellos.clone();
    let pipe_srv = pipe.clone();

    let server_task = tokio::spawn(async move {
        let mut s1 = first_server;
        s1.connect().await.expect("accept 1");
        accepts_srv.fetch_add(1, Ordering::SeqCst);
        let mut s2 = ServerOptions::new()
            .first_pipe_instance(false)
            .create(&pipe_srv)
            .expect("second server");

        let mut buf = Vec::new();
        while let Some(req) = read_one_request(&mut s1, &mut buf).await {
            match req {
                ClientRequest::Hello { .. } => {
                    hellos_srv.fetch_add(1, Ordering::SeqCst);
                    write_response(
                        &mut s1,
                        ResponsePayload::HelloAck {
                            server_protocol_version: PROTOCOL_VERSION as u32,
                            caller_is_admin: false,
                        },
                    )
                    .await;
                }
                ClientRequest::GetStatus => {
                    write_response(&mut s1, ResponsePayload::StatusAck).await;
                    break;
                }
                other => panic!("unexpected req on conn 1: {other:?}"),
            }
        }
        drop(s1);

        s2.connect().await.expect("accept 2");
        accepts_srv.fetch_add(1, Ordering::SeqCst);
        buf.clear();
        while let Some(req) = read_one_request(&mut s2, &mut buf).await {
            let reply = match req {
                ClientRequest::Hello { .. } => {
                    hellos_srv.fetch_add(1, Ordering::SeqCst);
                    ResponsePayload::HelloAck {
                        server_protocol_version: PROTOCOL_VERSION as u32,
                        caller_is_admin: false,
                    }
                }
                ClientRequest::GetRows {
                    session_id, offset, ..
                } => ResponsePayload::RowsResult {
                    session_id,
                    offset,
                    rows: Vec::new(),
                },
                other => panic!("unexpected req on conn 2: {other:?}"),
            };
            write_response(&mut s2, reply).await;
        }
    });

    let session = ServiceSession::for_pipe(pipe);
    session.get_status().await.expect("initial status");
    let rows = session
        .get_rows(9, 100, 50)
        .await
        .expect("get_rows should transparently reconnect");
    assert!(matches!(
        rows.payload,
        ResponsePayload::RowsResult {
            session_id: 9,
            offset: 100,
            ..
        }
    ));
    drop(session);

    server_task.await.expect("server finish");
    assert_eq!(accepts.load(Ordering::SeqCst), 2);
    assert_eq!(hellos.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_retried_query_carries_the_same_request() {
    with_test_timeout(a_retried_query_carries_the_same_request_body()).await;
}

async fn a_retried_query_carries_the_same_request_body() {
    let pipe = unique_pipe_name("query_replay");
    let first_server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&pipe)
        .expect("first server");

    let queries: Arc<Mutex<Vec<SentQuery>>> = Arc::new(Mutex::new(Vec::new()));
    let queries_srv = queries.clone();
    let pipe_srv = pipe.clone();

    let server_task = tokio::spawn(async move {
        let mut s1 = first_server;
        s1.connect().await.expect("accept 1");
        let mut s2 = ServerOptions::new()
            .first_pipe_instance(false)
            .create(&pipe_srv)
            .expect("second server");

        let mut buf = Vec::new();
        let mut cached_query_answered = false;
        while let Some(req) = read_one_request(&mut s1, &mut buf).await {
            match req {
                ClientRequest::Hello { .. } => {
                    write_response(
                        &mut s1,
                        ResponsePayload::HelloAck {
                            server_protocol_version: PROTOCOL_VERSION as u32,
                            caller_is_admin: false,
                        },
                    )
                    .await;
                }
                ClientRequest::Query {
                    query_id,
                    raw_query,
                    defaults,
                    sort_spec,
                    first_page_limit,
                    source_scope,
                } => {
                    if !cached_query_answered {
                        cached_query_answered = true;
                        write_response(
                            &mut s1,
                            ResponsePayload::QueryResult {
                                query_id,
                                session_id: 11,
                                total_matches: 1,
                                total_bytes: 32,
                                first_page: Vec::new(),
                                applied_sort: sort_spec,
                                degraded: None,
                                index_cursor: IndexCursor::ZERO,
                            },
                        )
                        .await;
                        continue;
                    }
                    queries_srv.lock().await.push((
                        query_id,
                        raw_query,
                        defaults,
                        sort_spec,
                        first_page_limit,
                        source_scope,
                    ));
                    break;
                }
                other => panic!("unexpected req on conn 1: {other:?}"),
            }
        }
        drop(s1);

        s2.connect().await.expect("accept 2");
        buf.clear();
        while let Some(req) = read_one_request(&mut s2, &mut buf).await {
            let reply = match req {
                ClientRequest::Hello { .. } => ResponsePayload::HelloAck {
                    server_protocol_version: PROTOCOL_VERSION as u32,
                    caller_is_admin: false,
                },
                ClientRequest::Query {
                    query_id,
                    raw_query,
                    defaults,
                    sort_spec,
                    first_page_limit,
                    source_scope,
                } => {
                    queries_srv.lock().await.push((
                        query_id,
                        raw_query,
                        defaults,
                        sort_spec.clone(),
                        first_page_limit,
                        source_scope,
                    ));
                    ResponsePayload::QueryResult {
                        query_id,
                        session_id: 12,
                        total_matches: 1,
                        total_bytes: 64,
                        first_page: Vec::new(),
                        applied_sort: sort_spec,
                        degraded: None,
                        index_cursor: IndexCursor::ZERO,
                    }
                }
                other => panic!("unexpected req on conn 2: {other:?}"),
            };
            write_response(&mut s2, reply).await;
        }
    });

    let session = ServiceSession::for_pipe(pipe);
    let warm = session
        .query(
            8,
            "warm",
            QueryDefaults::default(),
            &SortSpec::default(),
            10,
            None,
        )
        .await
        .expect("the first query caches the primary connection");
    assert!(matches!(
        warm.payload,
        ResponsePayload::QueryResult { session_id: 11, .. }
    ));
    let requested_sort = SortSpec {
        keys: vec![
            SortKey::new(SortColumn::Size, SortDirection::Descending),
            SortKey::new(SortColumn::Name, SortDirection::Ascending),
        ],
    };
    let requested_scope = Some(SourceId(1_000));
    let query = session
        .query(
            9,
            "notes",
            QueryDefaults::default(),
            &requested_sort,
            25,
            requested_scope,
        )
        .await
        .expect("the retried query answers on the new connection");
    assert!(matches!(
        query.payload,
        ResponsePayload::QueryResult { session_id: 12, .. }
    ));
    drop(session);

    server_task.await.expect("server finish");
    let seen = queries.lock().await;
    assert_eq!(
        seen.len(),
        2,
        "the request is sent once per connection attempt"
    );
    assert_eq!(seen[0], seen[1], "the retry carries the same query fields");
    assert_eq!(
        seen[1],
        (
            9,
            "notes".to_string(),
            QueryDefaults::default(),
            requested_sort,
            25,
            requested_scope,
        ),
        "the replay carries the request the caller sent"
    );
}

#[tokio::test]
async fn cancel_uses_independent_connection_while_query_is_in_flight() {
    with_test_timeout(cancel_uses_independent_connection_while_query_is_in_flight_body()).await;
}

async fn cancel_uses_independent_connection_while_query_is_in_flight_body() {
    let pipe = unique_pipe_name("cancel_split");
    let s1 = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&pipe)
        .expect("primary pipe");

    let (query_arrived_tx, query_arrived_rx) = oneshot::channel::<()>();
    let (release_query_tx, release_query_rx) = oneshot::channel::<()>();
    let release_rx = Arc::new(Mutex::new(Some(release_query_rx)));
    let pipe_srv = pipe.clone();

    let primary_task = tokio::spawn(async move {
        let mut s1 = s1;
        s1.connect().await.expect("accept primary");
        let s2 = ServerOptions::new()
            .first_pipe_instance(false)
            .create(&pipe_srv)
            .expect("cancel pipe");

        let cancel_task = tokio::spawn(async move {
            let mut s2 = s2;
            s2.connect().await.expect("accept cancel");
            let mut buf = Vec::new();
            while let Some(req) = read_one_request(&mut s2, &mut buf).await {
                match req {
                    ClientRequest::Hello { .. } => {
                        write_response(
                            &mut s2,
                            ResponsePayload::HelloAck {
                                server_protocol_version: PROTOCOL_VERSION as u32,
                                caller_is_admin: false,
                            },
                        )
                        .await;
                    }
                    ClientRequest::Cancel { query_id } => {
                        assert_eq!(query_id, 42);
                        write_response(&mut s2, ResponsePayload::CancelAck).await;
                        break;
                    }
                    other => panic!("unexpected req on cancel pipe: {other:?}"),
                }
            }
        });

        let mut buf = Vec::new();
        let mut query_arrived_tx = Some(query_arrived_tx);
        while let Some(req) = read_one_request(&mut s1, &mut buf).await {
            match req {
                ClientRequest::Hello { .. } => {
                    write_response(
                        &mut s1,
                        ResponsePayload::HelloAck {
                            server_protocol_version: PROTOCOL_VERSION as u32,
                            caller_is_admin: false,
                        },
                    )
                    .await;
                }
                ClientRequest::Query { query_id, .. } => {
                    if let Some(tx) = query_arrived_tx.take() {
                        let _ = tx.send(());
                    }
                    if let Some(rx) = release_rx.lock().await.take() {
                        let _ = rx.await;
                    }
                    write_response(
                        &mut s1,
                        ResponsePayload::QueryResult {
                            query_id,
                            session_id: 1,
                            total_matches: 0,
                            total_bytes: 0,
                            first_page: Vec::new(),
                            applied_sort: SortSpec::default(),
                            degraded: None,
                            index_cursor: IndexCursor::ZERO,
                        },
                    )
                    .await;
                    break;
                }
                other => panic!("unexpected req on primary pipe: {other:?}"),
            }
        }
        cancel_task.await.expect("cancel server task");
    });

    let session = ServiceSession::for_pipe(pipe);
    let q_session = session.clone();
    let query_fut = tokio::spawn(async move {
        q_session
            .query(
                42,
                "slow",
                QueryDefaults::default(),
                &SortSpec::default(),
                200,
                None,
            )
            .await
    });

    query_arrived_rx.await.expect("query reached server");
    let cancel_res = tokio::time::timeout(Duration::from_secs(2), session.cancel(42))
        .await
        .expect("cancel must not deadlock behind active query")
        .expect("cancel succeeds");
    assert!(matches!(cancel_res.payload, ResponsePayload::CancelAck));

    let _ = release_query_tx.send(());
    query_fut.await.expect("query join").expect("query ok");
    primary_task.await.expect("server join");
}

#[tokio::test]
async fn timed_out_primary_evicts_poisoned_connection() {
    with_test_timeout(timed_out_primary_evicts_poisoned_connection_body()).await;
}

async fn timed_out_primary_evicts_poisoned_connection_body() {
    let pipe = unique_pipe_name("timeout_evict");
    let s1 = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&pipe)
        .expect("first server");

    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_srv = accepts.clone();
    let pipe_srv = pipe.clone();

    let server_task = tokio::spawn(async move {
        let mut s1 = s1;
        s1.connect().await.expect("accept 1");
        accepts_srv.fetch_add(1, Ordering::SeqCst);
        let mut s2 = ServerOptions::new()
            .first_pipe_instance(false)
            .create(&pipe_srv)
            .expect("second server");

        let mut buf = Vec::new();
        let hello = read_one_request(&mut s1, &mut buf)
            .await
            .expect("first handshake");
        assert!(matches!(hello, ClientRequest::Hello { .. }));
        write_response(
            &mut s1,
            ResponsePayload::HelloAck {
                server_protocol_version: PROTOCOL_VERSION as u32,
                caller_is_admin: false,
            },
        )
        .await;

        s2.connect().await.expect("accept 2");
        accepts_srv.fetch_add(1, Ordering::SeqCst);
        drop(s1);
        buf.clear();
        while let Some(req) = read_one_request(&mut s2, &mut buf).await {
            let reply = match req {
                ClientRequest::Hello { .. } => ResponsePayload::HelloAck {
                    server_protocol_version: PROTOCOL_VERSION as u32,
                    caller_is_admin: false,
                },
                ClientRequest::GetStatus => ResponsePayload::StatusAck,
                other => panic!("unexpected req on conn 2: {other:?}"),
            };
            write_response(&mut s2, reply).await;
        }
    });

    let session = ServiceSession::for_pipe(pipe).with_io_timeout(Duration::from_millis(100));
    let err = session.get_status().await.expect_err("first must time out");
    assert!(matches!(err, ClientError::Timeout));

    session
        .get_status()
        .await
        .expect("next call must reconnect on a fresh pipe");
    drop(session);

    server_task.await.expect("server join");
    assert_eq!(accepts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn handshake_uses_the_session_io_timeout() {
    with_test_timeout(handshake_uses_the_session_io_timeout_body()).await;
}

async fn handshake_uses_the_session_io_timeout_body() {
    let pipe = unique_pipe_name("handshake_timeout");
    let server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&pipe)
        .expect("first server");
    let (release_tx, release_rx) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        server.connect().await.expect("accept");
        let _ = release_rx.await;
    });

    let session = ServiceSession::for_pipe(pipe).with_io_timeout(Duration::from_millis(50));
    let started = Instant::now();
    let error = session
        .get_status()
        .await
        .expect_err("the handshake never answers");
    assert!(matches!(error, ClientError::Timeout), "got {error:?}");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the configured handshake deadline was not applied"
    );

    let _ = release_tx.send(());
    server_task.await.expect("server join");
}

#[tokio::test]
async fn oversized_frames_roundtrip_and_the_connection_remains_usable() {
    with_test_timeout(oversized_frames_roundtrip_and_the_connection_remains_usable_body()).await;
}

async fn oversized_frames_roundtrip_and_the_connection_remains_usable_body() {
    let pipe = unique_pipe_name("buf_shrink");
    let mut server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&pipe)
        .expect("server");

    let huge_text = "x".repeat(2 * 1024 * 1024);
    let server_task = tokio::spawn(async move {
        server.connect().await.expect("accept");
        let mut buf = Vec::new();
        while let Some(req) = read_one_request(&mut server, &mut buf).await {
            let reply = match req {
                ClientRequest::Hello { .. } => ResponsePayload::HelloAck {
                    server_protocol_version: PROTOCOL_VERSION as u32,
                    caller_is_admin: false,
                },
                ClientRequest::GetConfig => ResponsePayload::ConfigResult {
                    config_toml: huge_text.clone(),
                    revision: 41,
                },
                ClientRequest::SetConfig {
                    config_toml,
                    expected_revision: _,
                } => ResponsePayload::SetConfigAck {
                    success: !config_toml.is_empty(),
                    message: String::new(),
                },
                ClientRequest::GetStatus => ResponsePayload::StatusAck,
                other => panic!("unexpected request: {other:?}"),
            };
            write_response(&mut server, reply).await;
        }
    });

    let mut client = CairnClient::connect_to(&pipe).await.expect("connect");
    let config_env = client.get_config().await.expect("huge config frame");
    assert!(matches!(
        config_env.payload,
        ResponsePayload::ConfigResult {
            ref config_toml,
            revision: 41,
        } if config_toml.len() == 2 * 1024 * 1024
    ));

    let (ok, _) = client
        .submit_service_config(&"y".repeat(256 * 1024), 41)
        .await
        .expect("large set_config");
    assert!(ok);
    client.get_status().await.expect("status");

    drop(client);
    server_task.await.expect("server join");
}

#[tokio::test]
async fn non_idempotent_control_mutation_does_not_retry_after_cached_connection_drop() {
    with_test_timeout(
        non_idempotent_control_mutation_does_not_retry_after_cached_connection_drop_body(),
    )
    .await;
}

async fn non_idempotent_control_mutation_does_not_retry_after_cached_connection_drop_body() {
    let pipe = unique_pipe_name("no_retry_mut");
    let s1 = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&pipe)
        .expect("first server");

    let rescan_calls = Arc::new(AtomicUsize::new(0));
    let rescan_srv = rescan_calls.clone();
    let pipe_srv = pipe.clone();

    let server_task = tokio::spawn(async move {
        let mut s1 = s1;
        s1.connect().await.expect("accept 1");
        let mut s2 = ServerOptions::new()
            .first_pipe_instance(false)
            .create(&pipe_srv)
            .expect("second server");

        let mut buf = Vec::new();
        while let Some(req) = read_one_request(&mut s1, &mut buf).await {
            match req {
                ClientRequest::Hello { .. } => {
                    write_response(
                        &mut s1,
                        ResponsePayload::HelloAck {
                            server_protocol_version: PROTOCOL_VERSION as u32,
                            caller_is_admin: false,
                        },
                    )
                    .await;
                }
                ClientRequest::GetStatus => {
                    write_response(&mut s1, ResponsePayload::StatusAck).await;
                }
                ClientRequest::Rescan { .. } => {
                    rescan_srv.fetch_add(1, Ordering::SeqCst);
                    break;
                }
                other => panic!("unexpected req on conn 1: {other:?}"),
            }
        }
        drop(s1);

        s2.connect().await.expect("accept 2");
        buf.clear();
        while let Some(req) = read_one_request(&mut s2, &mut buf).await {
            let reply = match req {
                ClientRequest::Hello { .. } => ResponsePayload::HelloAck {
                    server_protocol_version: PROTOCOL_VERSION as u32,
                    caller_is_admin: false,
                },
                ClientRequest::GetStatus => ResponsePayload::StatusAck,
                other => panic!("unexpected req on conn 2 (must not retry rescan): {other:?}"),
            };
            write_response(&mut s2, reply).await;
        }
    });

    let session = ServiceSession::for_pipe(pipe);
    session
        .get_status()
        .await
        .expect("prime cached control slot");
    let err = session
        .rescan(None)
        .await
        .expect_err("mutating call must surface disconnect without automatic retry");
    assert!(matches!(err, ClientError::ConnectionClosed));

    session
        .get_status()
        .await
        .expect("follow-up idempotent status must reconnect");
    drop(session);
    server_task.await.expect("server join");
    assert_eq!(rescan_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cancelling_an_in_flight_rpc_discards_the_partially_used_connection() {
    with_test_timeout(cancelling_an_in_flight_rpc_discards_the_partially_used_connection_body())
        .await;
}

async fn cancelling_an_in_flight_rpc_discards_the_partially_used_connection_body() {
    let pipe = unique_pipe_name("cancel_rpc");
    let first = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&pipe)
        .expect("first server");
    let (request_tx, request_rx) = oneshot::channel();
    let pipe_srv = pipe.clone();

    let server_task = tokio::spawn(async move {
        let mut first = first;
        first.connect().await.expect("accept first");
        let mut second = ServerOptions::new()
            .first_pipe_instance(false)
            .create(&pipe_srv)
            .expect("second server");
        let mut buf = Vec::new();
        let mut status_calls = 0usize;
        while let Some(req) = read_one_request(&mut first, &mut buf).await {
            match req {
                ClientRequest::Hello { .. } => {
                    write_response(
                        &mut first,
                        ResponsePayload::HelloAck {
                            server_protocol_version: PROTOCOL_VERSION as u32,
                            caller_is_admin: false,
                        },
                    )
                    .await;
                }
                ClientRequest::GetStatus if status_calls == 0 => {
                    status_calls += 1;
                    write_response(&mut first, ResponsePayload::StatusAck).await;
                }
                ClientRequest::GetStatus => {
                    let _ = request_tx.send(());
                    break;
                }
                other => panic!("unexpected request on first connection: {other:?}"),
            }
        }

        second.connect().await.expect("accept replacement");
        buf.clear();
        while let Some(req) = read_one_request(&mut second, &mut buf).await {
            let reply = match req {
                ClientRequest::Hello { .. } => ResponsePayload::HelloAck {
                    server_protocol_version: PROTOCOL_VERSION as u32,
                    caller_is_admin: false,
                },
                ClientRequest::GetStatus => ResponsePayload::StatusAck,
                other => panic!("unexpected request on replacement: {other:?}"),
            };
            write_response(&mut second, reply).await;
        }
    });

    let session = ServiceSession::for_pipe(pipe).with_io_timeout(Duration::from_millis(100));
    session.get_status().await.expect("prime control slot");
    let pending = {
        let session = session.clone();
        tokio::spawn(async move { session.get_status().await })
    };
    request_rx.await.expect("server received cancelled request");
    pending.abort();
    let _ = pending.await;

    session
        .get_status()
        .await
        .expect("cancelled RPC must force a fresh connection");
    drop(session);
    server_task.await.expect("server join");
}

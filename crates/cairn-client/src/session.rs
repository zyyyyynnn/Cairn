// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Long-lived Named Pipe session management with transparent reconnect and independent cancellation.

use crate::client::{CairnClient, ClientError};
use cairn_protocol::message::{
    Envelope, PIPE_NAME, QueryDefaults, ResponsePayload, SortSpec, SourceId,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

#[derive(Debug)]
struct SessionInner {
    pipe_name: String,
    io_timeout: Duration,
    primary: Mutex<Option<CairnClient>>,
    control: Mutex<Option<CairnClient>>,
    cancel: Mutex<Option<CairnClient>>,
}

/// Persistent IPC session over Named Pipes.
///
/// Reuses a handshaken primary connection for queries and pages, a separate control
/// connection for status and configuration requests, and a third for `Cancel`, so a long
/// query never stalls a settings request and cancellation never stalls behind either.
#[derive(Clone, Debug)]
pub struct ServiceSession {
    inner: Arc<SessionInner>,
}

impl Default for ServiceSession {
    fn default() -> Self {
        Self::new()
    }
}

impl ServiceSession {
    /// Creates a session targeting the installed Cairn service pipe.
    pub fn new() -> Self {
        Self::for_pipe(PIPE_NAME)
    }

    /// Creates a session targeting an explicit Named Pipe endpoint.
    pub fn for_pipe(pipe_name: impl Into<String>) -> Self {
        Self {
            inner: Arc::new(SessionInner {
                pipe_name: pipe_name.into(),
                io_timeout: CairnClient::DEFAULT_IO_TIMEOUT,
                primary: Mutex::new(None),
                control: Mutex::new(None),
                cancel: Mutex::new(None),
            }),
        }
    }

    /// Overrides the deadline for one request exchange (write/flush and response read) used on new
    /// connections from this session.
    pub fn with_io_timeout(self, io_timeout: Duration) -> Self {
        Self {
            inner: Arc::new(SessionInner {
                pipe_name: self.inner.pipe_name.clone(),
                io_timeout,
                primary: Mutex::new(None),
                control: Mutex::new(None),
                cancel: Mutex::new(None),
            }),
        }
    }

    /// Closes every underlying pipe. The next request reconnects lazily.
    pub async fn disconnect(&self) {
        *self.inner.primary.lock().await = None;
        *self.inner.control.lock().await = None;
        *self.inner.cancel.lock().await = None;
    }

    pub async fn get_status(&self) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_control(true, |client| Box::pin(client.get_status()))
            .await
    }

    pub async fn query(
        &self,
        query_id: u64,
        raw_query: &str,
        defaults: QueryDefaults,
        sort_spec: &SortSpec,
        first_page_limit: usize,
        source_scope: Option<SourceId>,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let raw_query = raw_query.to_string();
        let sort_spec = sort_spec.clone();
        self.call_primary(true, |client| {
            let raw_query = raw_query.clone();
            let sort_spec = sort_spec.clone();
            Box::pin(async move {
                client
                    .query(
                        query_id,
                        &raw_query,
                        defaults,
                        &sort_spec,
                        first_page_limit,
                        source_scope,
                    )
                    .await
            })
        })
        .await
    }

    pub async fn get_rows(
        &self,
        session_id: u64,
        offset: usize,
        limit: usize,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_primary(true, |client| {
            Box::pin(client.get_rows(session_id, offset, limit))
        })
        .await
    }

    pub async fn get_content_index_status(&self) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_control(true, |client| Box::pin(client.get_content_index_status()))
            .await
    }

    pub async fn clear_content_index(&self) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_control(false, |client| Box::pin(client.clear_content_index()))
            .await
    }

    pub async fn rescan(
        &self,
        volume_id: Option<u16>,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_control(false, |client| Box::pin(client.rescan(volume_id)))
            .await
    }

    pub async fn get_sources(&self) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_control(true, |client| Box::pin(client.get_sources()))
            .await
    }

    pub async fn add_folder_source(
        &self,
        path: &str,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let path = path.to_string();
        self.call_control(false, |client| {
            let path = path.clone();
            Box::pin(async move { client.add_folder_source(&path).await })
        })
        .await
    }

    pub async fn remove_folder_source(
        &self,
        path: &str,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let path = path.to_string();
        self.call_control(false, |client| {
            let path = path.clone();
            Box::pin(async move { client.remove_folder_source(&path).await })
        })
        .await
    }

    pub async fn rescan_source(
        &self,
        source_id: SourceId,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_control(false, |client| Box::pin(client.rescan_source(source_id)))
            .await
    }

    pub async fn get_property_index_status(
        &self,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_control(true, |client| Box::pin(client.get_property_index_status()))
            .await
    }

    pub async fn set_property_index_enabled(
        &self,
        enabled: bool,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_control(false, |client| {
            Box::pin(client.set_property_index_enabled(enabled))
        })
        .await
    }

    pub async fn get_index_journal(
        &self,
        after_seq: u64,
        limit: usize,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_control(true, |client| {
            Box::pin(client.get_index_journal(after_seq, limit))
        })
        .await
    }

    pub async fn set_index_journal_enabled(
        &self,
        enabled: bool,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_control(false, |client| {
            Box::pin(client.set_index_journal_enabled(enabled))
        })
        .await
    }

    pub async fn get_config(&self) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_control(true, |client| Box::pin(client.get_config()))
            .await
    }

    pub async fn reload_service_config(&self) -> Result<(bool, String), ClientError> {
        self.call_control(false, |client| Box::pin(client.reload_service_config()))
            .await
    }

    pub async fn submit_service_config(
        &self,
        config_toml: &str,
        expected_revision: u64,
    ) -> Result<(bool, String), ClientError> {
        let config_toml = config_toml.to_string();
        self.call_control(false, |client| {
            let config_toml = config_toml.clone();
            Box::pin(async move {
                client
                    .submit_service_config(&config_toml, expected_revision)
                    .await
            })
        })
        .await
    }

    /// Sends query cancellation on a connection independent of the primary slot.
    pub async fn cancel(&self, query_id: u64) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_slot(&self.inner.cancel, true, |client| {
            Box::pin(client.cancel(query_id))
        })
        .await
    }

    async fn call_primary<T, F>(&self, idempotent: bool, op: F) -> Result<T, ClientError>
    where
        F: for<'a> FnMut(
            &'a mut CairnClient,
        ) -> std::pin::Pin<
            Box<dyn Future<Output = Result<T, ClientError>> + Send + 'a>,
        >,
    {
        self.call_slot(&self.inner.primary, idempotent, op).await
    }

    async fn call_control<T, F>(&self, idempotent: bool, op: F) -> Result<T, ClientError>
    where
        F: for<'a> FnMut(
            &'a mut CairnClient,
        ) -> std::pin::Pin<
            Box<dyn Future<Output = Result<T, ClientError>> + Send + 'a>,
        >,
    {
        self.call_slot(&self.inner.control, idempotent, op).await
    }

    async fn call_slot<T, F>(
        &self,
        slot: &Mutex<Option<CairnClient>>,
        idempotent: bool,
        mut op: F,
    ) -> Result<T, ClientError>
    where
        F: for<'a> FnMut(
            &'a mut CairnClient,
        ) -> std::pin::Pin<
            Box<dyn Future<Output = Result<T, ClientError>> + Send + 'a>,
        >,
    {
        let mut guard = slot.lock().await;

        loop {
            let (mut client, used_cached) = match guard.take() {
                Some(client) => (client, true),
                None => {
                    let client = CairnClient::connect_to_with_timeout(
                        &self.inner.pipe_name,
                        self.inner.io_timeout,
                    )
                    .await?;
                    (client, false)
                }
            };
            match op(&mut client).await {
                Ok(value) => {
                    *guard = Some(client);
                    return Ok(value);
                }
                Err(err) => {
                    let can_retry = idempotent && used_cached && should_retry_cached(&err);
                    if can_retry {
                        continue;
                    }
                    if !is_connection_poisoned(&err) {
                        *guard = Some(client);
                    }
                    return Err(err);
                }
            }
        }
    }
}

fn is_connection_poisoned(err: &ClientError) -> bool {
    matches!(
        err,
        ClientError::ConnectFailed(_)
            | ClientError::ConnectionClosed
            | ClientError::ConnectionPoisoned
            | ClientError::Timeout
            | ClientError::Codec(_)
            | ClientError::IncompatibleProtocolVersion { .. }
            | ClientError::HandshakeRejected { .. }
            | ClientError::UnexpectedResponse
            | ClientError::ResponseMismatch { .. }
    )
}

fn should_retry_cached(err: &ClientError) -> bool {
    matches!(
        err,
        ClientError::ConnectFailed(_) | ClientError::ConnectionClosed
    )
}

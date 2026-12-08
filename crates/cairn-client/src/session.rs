// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Long-lived Named Pipe session management with transparent reconnect and independent cancellation.

use crate::client::{CairnClient, ClientError};
use cairn_protocol::message::{
    ClientRequest, Envelope, PIPE_NAME, QueryDefaults, ResponsePayload, SortSpec, SourceId,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Channel {
    Primary,
    Control,
    Cancel,
}

impl Channel {
    fn for_request(req: &ClientRequest) -> Self {
        match req {
            ClientRequest::Hello { .. }
            | ClientRequest::Query { .. }
            | ClientRequest::GetRows { .. } => Self::Primary,
            ClientRequest::Cancel { .. } => Self::Cancel,
            _ => Self::Control,
        }
    }
}

fn is_idempotent(req: &ClientRequest) -> bool {
    matches!(
        req,
        ClientRequest::Hello { .. }
            | ClientRequest::Query { .. }
            | ClientRequest::Cancel { .. }
            | ClientRequest::GetRows { .. }
            | ClientRequest::GetStatus
            | ClientRequest::GetConfig
            | ClientRequest::GetContentIndexStatus
            | ClientRequest::GetSources
            | ClientRequest::GetPropertyIndexStatus
            | ClientRequest::GetIndexJournal { .. }
            | ClientRequest::WaitForIndexChange { .. }
    )
}

#[derive(Debug)]
struct SessionInner {
    pipe_name: String,
    io_timeout: Duration,
    primary: Mutex<Option<CairnClient>>,
    control: Mutex<Option<CairnClient>>,
    cancel: Mutex<Option<CairnClient>>,
}

impl SessionInner {
    fn slot(&self, channel: Channel) -> &Mutex<Option<CairnClient>> {
        match channel {
            Channel::Primary => &self.primary,
            Channel::Control => &self.control,
            Channel::Cancel => &self.cancel,
        }
    }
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

    /// Opens an independent handshaken connection to this session's pipe endpoint for long-lived
    /// streaming or waiting calls that must not block the shared query or control channels.
    pub async fn connect_dedicated(&self) -> Result<CairnClient, ClientError> {
        CairnClient::connect_to_with_timeout(&self.inner.pipe_name, self.inner.io_timeout).await
    }

    /// Closes every underlying pipe. The next request reconnects lazily.
    pub async fn disconnect(&self) {
        *self.inner.primary.lock().await = None;
        *self.inner.control.lock().await = None;
        *self.inner.cancel.lock().await = None;
    }

    pub async fn get_status(&self) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_variant(&ClientRequest::GetStatus, |payload| {
            matches!(payload, ResponsePayload::StatusAck)
        })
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
        let req = ClientRequest::Query {
            query_id,
            raw_query: raw_query.to_string(),
            defaults,
            sort_spec: sort_spec.clone(),
            first_page_limit,
            source_scope,
        };
        let envelope = self
            .call_validated(&req, |payload| match payload {
                ResponsePayload::QueryResult {
                    query_id: echoed, ..
                } => CairnClient::expect_echoed("query_id", query_id, echoed),
                _ => Err(ClientError::UnexpectedResponse),
            })
            .await?;
        match &envelope.payload {
            ResponsePayload::QueryResult { .. } => Ok(envelope),
            _ => Err(ClientError::UnexpectedResponse),
        }
    }

    pub async fn get_rows(
        &self,
        session_id: u64,
        offset: usize,
        limit: usize,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let req = ClientRequest::GetRows {
            session_id,
            offset,
            limit,
        };
        let envelope = self
            .call_validated(&req, |payload| match payload {
                ResponsePayload::RowsResult {
                    session_id: echoed_session,
                    offset: echoed_offset,
                    ..
                } => {
                    CairnClient::expect_echoed("session_id", session_id, echoed_session)?;
                    CairnClient::expect_echoed("offset", offset, echoed_offset)
                }
                _ => Err(ClientError::UnexpectedResponse),
            })
            .await?;
        match &envelope.payload {
            ResponsePayload::RowsResult { .. } => Ok(envelope),
            _ => Err(ClientError::UnexpectedResponse),
        }
    }

    pub async fn get_content_index_status(&self) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_variant(&ClientRequest::GetContentIndexStatus, |payload| {
            matches!(payload, ResponsePayload::ContentIndexStatus { .. })
        })
        .await
    }

    pub async fn clear_content_index(&self) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_variant(&ClientRequest::ClearContentIndex, |payload| {
            matches!(payload, ResponsePayload::ClearContentIndexAck { .. })
        })
        .await
    }

    pub async fn rescan(
        &self,
        volume_id: Option<u16>,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let req = ClientRequest::Rescan { volume_id };
        let envelope = self
            .call_validated(&req, |payload| match payload {
                ResponsePayload::RescanAck {
                    volume_id: echoed, ..
                } => CairnClient::expect_echoed("volume_id", volume_id, echoed),
                _ => Err(ClientError::UnexpectedResponse),
            })
            .await?;
        match &envelope.payload {
            ResponsePayload::RescanAck { .. } => Ok(envelope),
            _ => Err(ClientError::UnexpectedResponse),
        }
    }

    pub async fn get_sources(&self) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_variant(&ClientRequest::GetSources, |payload| {
            matches!(payload, ResponsePayload::SourcesResult { .. })
        })
        .await
    }

    pub async fn add_folder_source(
        &self,
        path: &str,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_variant(
            &ClientRequest::AddFolderSource {
                path: path.to_string(),
            },
            |payload| matches!(payload, ResponsePayload::SourcesResult { .. }),
        )
        .await
    }

    pub async fn remove_folder_source(
        &self,
        path: &str,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_variant(
            &ClientRequest::RemoveFolderSource {
                path: path.to_string(),
            },
            |payload| matches!(payload, ResponsePayload::SourcesResult { .. }),
        )
        .await
    }

    pub async fn rescan_source(
        &self,
        source_id: SourceId,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let req = ClientRequest::RescanSource { source_id };
        let envelope = self
            .call_validated(&req, |payload| match payload {
                ResponsePayload::RescanSourceAck {
                    source_id: echoed, ..
                } => CairnClient::expect_echoed("source_id", source_id, echoed),
                _ => Err(ClientError::UnexpectedResponse),
            })
            .await?;
        match &envelope.payload {
            ResponsePayload::RescanSourceAck { .. } => Ok(envelope),
            _ => Err(ClientError::UnexpectedResponse),
        }
    }

    pub async fn get_property_index_status(
        &self,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_variant(&ClientRequest::GetPropertyIndexStatus, |payload| {
            matches!(payload, ResponsePayload::PropertyIndexStatus { .. })
        })
        .await
    }

    pub async fn set_property_index_enabled(
        &self,
        enabled: bool,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_variant(
            &ClientRequest::SetPropertyIndexEnabled { enabled },
            |payload| matches!(payload, ResponsePayload::PropertyIndexStatus { .. }),
        )
        .await
    }

    pub async fn get_index_journal(
        &self,
        after_seq: u64,
        limit: usize,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_variant(
            &ClientRequest::GetIndexJournal { after_seq, limit },
            |payload| matches!(payload, ResponsePayload::IndexJournalResult { .. }),
        )
        .await
    }

    pub async fn set_index_journal_enabled(
        &self,
        enabled: bool,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_variant(
            &ClientRequest::SetIndexJournalEnabled { enabled },
            |payload| matches!(payload, ResponsePayload::IndexJournalStatus { .. }),
        )
        .await
    }

    pub async fn get_config(&self) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_variant(&ClientRequest::GetConfig, |payload| {
            matches!(payload, ResponsePayload::ConfigResult { .. })
        })
        .await
    }

    pub async fn submit_service_config(
        &self,
        config_toml: &str,
        expected_revision: u64,
    ) -> Result<(bool, String), ClientError> {
        let req = ClientRequest::SetConfig {
            config_toml: config_toml.to_string(),
            expected_revision,
        };
        let envelope = self
            .call_validated(&req, |payload| {
                if matches!(payload, ResponsePayload::SetConfigAck { .. }) {
                    Ok(())
                } else {
                    Err(ClientError::UnexpectedResponse)
                }
            })
            .await?;
        match envelope.payload {
            ResponsePayload::SetConfigAck { success, message } => Ok((success, message)),
            _ => Err(ClientError::UnexpectedResponse),
        }
    }

    /// Sends query cancellation on a connection independent of the primary slot.
    pub async fn cancel(&self, query_id: u64) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_variant(&ClientRequest::Cancel { query_id }, |payload| {
            matches!(payload, ResponsePayload::CancelAck)
        })
        .await
    }

    async fn call_variant(
        &self,
        req: &ClientRequest,
        accepted: impl Fn(&ResponsePayload) -> bool,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.call_validated(req, |payload| {
            if accepted(payload) {
                Ok(())
            } else {
                Err(ClientError::UnexpectedResponse)
            }
        })
        .await
    }

    async fn call_validated(
        &self,
        req: &ClientRequest,
        validate: impl Fn(&ResponsePayload) -> Result<(), ClientError>,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let slot = self.inner.slot(Channel::for_request(req));
        let idempotent = is_idempotent(req);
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
            match client.send_request(req).await {
                Ok(envelope) => {
                    validate(&envelope.payload)?;
                    *guard = Some(client);
                    return Ok(envelope);
                }
                Err(err) => {
                    if idempotent && used_cached && should_retry_cached(&err) {
                        continue;
                    }
                    if !client.is_poisoned()
                        && !matches!(err, ClientError::HandshakeRejected { .. })
                    {
                        *guard = Some(client);
                    }
                    return Err(err);
                }
            }
        }
    }
}

fn should_retry_cached(err: &ClientError) -> bool {
    matches!(
        err,
        ClientError::ConnectFailed(_) | ClientError::ConnectionClosed
    )
}

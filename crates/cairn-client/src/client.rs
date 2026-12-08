// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Named Pipe IPC client for Cairn GUI and CLI applications.

use cairn_protocol::codec::CodecError;
use cairn_protocol::framed::{BASE_IO_TIMEOUT, FramedPipeStream};
use cairn_protocol::message::{
    ClientRequest, ERROR_CODE_ADMIN_ONLY_QUERY, ERROR_CODE_CONFIG_REVISION_CONFLICT,
    ERROR_CODE_HANDSHAKE_REQUIRED, ERROR_CODE_PROTOCOL_VERSION_MISMATCH, ERROR_CODE_UNAUTHORIZED,
    Envelope, IndexCursor, MAX_WAIT_FOR_INDEX_CHANGE_MS, PIPE_NAME, PROTOCOL_VERSION,
    QueryDefaults, ResponsePayload, SortSpec, SourceId,
};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};

#[derive(Error, Debug)]
pub enum ClientError {
    #[error("Service connection failed (pipe not available): {0}")]
    ConnectFailed(#[from] std::io::Error),
    #[error("Codec error: {0}")]
    Codec(#[from] CodecError),
    #[error("Server returned protocol error {code}: {message}")]
    ServerProtocolError { code: u32, message: String },
    #[error(
        "The Cairn service speaks protocol version {server_protocol_version}; this app speaks protocol version {client_protocol_version}. Update the app and the service together."
    )]
    IncompatibleProtocolVersion {
        /// The protocol version the service declared in its frame header or handshake.
        server_protocol_version: u32,
        /// The protocol version this build declares.
        client_protocol_version: u32,
    },
    #[error("The Cairn service refused the protocol handshake: {message}")]
    HandshakeRejected { message: String },
    #[error("The Cairn service denied this request: {message}")]
    Unauthorized { message: String },
    /// The service configuration changed after the caller read it, so a `SetConfig` based on
    /// the older revision was refused without being applied. Re-read the configuration and
    /// resubmit against the fresh revision.
    #[error("The service configuration changed since it was read: {message}")]
    ConfigRevisionConflict { message: String },
    #[error("Unexpected response payload received from service")]
    UnexpectedResponse,
    /// A response whose echoed identifier differs from the one the request carried.
    #[error("The service response does not match the request: {detail}")]
    ResponseMismatch { detail: String },
    #[error("Service connection closed unexpectedly")]
    ConnectionClosed,
    /// The request stream is no longer trustworthy because a write may have stopped mid-frame.
    #[error("Service connection was poisoned by an incomplete write and can no longer be used")]
    ConnectionPoisoned,
    #[error("Connection timeout")]
    Timeout,
}

const ERROR_PIPE_BUSY: i32 = 231;

fn pipe_is_busy(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_PIPE_BUSY)
}

impl ClientError {
    /// The numeric service rejection code when the server answered with `ResponsePayload::Error`.
    pub fn server_protocol_code(&self) -> Option<u32> {
        match self {
            Self::ServerProtocolError { code, .. } => Some(*code),
            Self::ConfigRevisionConflict { .. } => Some(ERROR_CODE_CONFIG_REVISION_CONFLICT),
            _ => None,
        }
    }

    /// `true` when the service is reachable and healthy but speaks another protocol version, so a
    /// frontend can distinguish "service not running" from "service needs updating" (SVC-03, SVC-04).
    pub fn is_protocol_incompatible(&self) -> bool {
        matches!(
            self,
            ClientError::IncompatibleProtocolVersion { .. } | ClientError::HandshakeRejected { .. }
        )
    }

    /// `true` when the connected Windows account lacks the rights the request needs (SVC-05).
    pub fn is_unauthorized(&self) -> bool {
        matches!(self, ClientError::Unauthorized { .. })
    }

    /// `true` when a configuration submission was refused because its base revision was
    /// superseded, so the caller should re-read the configuration instead of treating the
    /// service as unreachable.
    pub fn is_config_revision_conflict(&self) -> bool {
        matches!(self, ClientError::ConfigRevisionConflict { .. })
    }
}

pub struct CairnClient {
    stream: FramedPipeStream<NamedPipeClient>,
    io_timeout: Duration,
    poisoned: bool,
    server_protocol_version: u32,
    caller_is_admin: bool,
}

impl std::fmt::Debug for CairnClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CairnClient")
            .field("io_timeout", &self.io_timeout)
            .field("poisoned", &self.poisoned)
            .field("server_protocol_version", &self.server_protocol_version)
            .field("caller_is_admin", &self.caller_is_admin)
            .finish_non_exhaustive()
    }
}

impl CairnClient {
    pub(crate) const DEFAULT_IO_TIMEOUT: Duration = BASE_IO_TIMEOUT;

    /// Connects to the running Cairn service and negotiates the protocol version.
    pub async fn connect() -> Result<Self, ClientError> {
        Self::connect_to(PIPE_NAME).await
    }

    /// Connects to a specific pipe name. Development runs and integration tests serve a pipe other
    /// than the installed service's, and must exercise the same handshake and authorization path.
    pub async fn connect_to(pipe_name: &str) -> Result<Self, ClientError> {
        Self::connect_to_with_timeout(pipe_name, Self::DEFAULT_IO_TIMEOUT).await
    }

    /// Connects with one deadline covering both the handshake and later request exchanges.
    pub async fn connect_to_with_timeout(
        pipe_name: &str,
        io_timeout: Duration,
    ) -> Result<Self, ClientError> {
        let max_retries = 10;
        let deadline = Instant::now() + io_timeout;
        let mut delay = Duration::from_millis(50);
        let mut attempt = 0;

        loop {
            match Self::open_pipe_to(pipe_name) {
                Ok(pipe) => {
                    let mut client = Self {
                        stream: FramedPipeStream::new(pipe),
                        io_timeout,
                        poisoned: false,
                        server_protocol_version: 0,
                        caller_is_admin: false,
                    };
                    client.hello().await?;
                    return Ok(client);
                }
                Err(e) => {
                    if !pipe_is_busy(&e) {
                        return Err(ClientError::ConnectFailed(e));
                    }
                    attempt += 1;
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if attempt >= max_retries || remaining.is_zero() {
                        return Err(ClientError::ConnectFailed(e));
                    }
                    tokio::time::sleep(delay.min(remaining)).await;
                    delay = (delay * 2).min(Duration::from_millis(500));
                }
            }
        }
    }

    fn open_pipe_to(pipe_name: &str) -> std::io::Result<NamedPipeClient> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Storage::FileSystem::{
                SECURITY_IMPERSONATION, SECURITY_SQOS_PRESENT,
            };
            // See docs/engineering/ipc-security.md#3-授权与协议
            ClientOptions::new()
                .security_qos_flags(SECURITY_IMPERSONATION | SECURITY_SQOS_PRESENT)
                .open(pipe_name)
        }
        #[cfg(not(windows))]
        {
            ClientOptions::new().open(pipe_name)
        }
    }

    /// Protocol version reported by the service during the handshake (0 before `hello`).
    pub fn server_protocol_version(&self) -> u32 {
        self.server_protocol_version
    }

    /// Whether the service classified *this process* as administrator or SYSTEM, derived from the
    /// access token on the server side. The service gates `admin_only_query` and other privileged
    /// requests on this identity (SVC-02, SVC-05).
    pub fn caller_is_admin(&self) -> bool {
        self.caller_is_admin
    }

    /// `true` when a completed or interrupted exchange left the stream unusable, so the
    /// connection must be discarded instead of reused.
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    pub(crate) async fn hello(&mut self) -> Result<Envelope<ResponsePayload>, ClientError> {
        let pid = std::process::id();
        let resp = self
            .send_request(&ClientRequest::Hello {
                client_protocol_version: PROTOCOL_VERSION as u32,
                pid,
            })
            .await?;

        match &resp.payload {
            ResponsePayload::HelloAck {
                server_protocol_version,
                caller_is_admin,
            } => {
                if *server_protocol_version != PROTOCOL_VERSION as u32 {
                    return Err(ClientError::IncompatibleProtocolVersion {
                        server_protocol_version: *server_protocol_version,
                        client_protocol_version: u32::from(PROTOCOL_VERSION),
                    });
                }
                self.server_protocol_version = *server_protocol_version;
                self.caller_is_admin = *caller_is_admin;
                Ok(resp)
            }
            _ => Err(ClientError::UnexpectedResponse),
        }
    }

    fn service_error(code: u32, message: String) -> ClientError {
        match code {
            ERROR_CODE_PROTOCOL_VERSION_MISMATCH | ERROR_CODE_HANDSHAKE_REQUIRED => {
                ClientError::HandshakeRejected { message }
            }
            ERROR_CODE_UNAUTHORIZED | ERROR_CODE_ADMIN_ONLY_QUERY => {
                ClientError::Unauthorized { message }
            }
            ERROR_CODE_CONFIG_REVISION_CONFLICT => ClientError::ConfigRevisionConflict { message },
            other => ClientError::ServerProtocolError {
                code: other,
                message,
            },
        }
    }

    /// Sends a query request and retrieves the first page of results.
    ///
    /// `defaults` carries the UI match toggles and the hidden/system filter as query-wide
    /// defaults; they are not part of `raw_query`. `source_scope` restricts the search to one
    /// indexed source; `None` searches every indexed source.
    pub async fn query(
        &mut self,
        query_id: u64,
        raw_query: &str,
        defaults: QueryDefaults,
        sort_spec: &SortSpec,
        first_page_limit: usize,
        source_scope: Option<SourceId>,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self
            .send_request(&ClientRequest::Query {
                query_id,
                raw_query: raw_query.to_string(),
                defaults,
                sort_spec: sort_spec.clone(),
                first_page_limit,
                source_scope,
            })
            .await?;
        match &envelope.payload {
            ResponsePayload::QueryResult {
                query_id: echoed, ..
            } => {
                Self::expect_echoed("query_id", query_id, echoed)?;
                Ok(envelope)
            }
            _ => Err(ClientError::UnexpectedResponse),
        }
    }

    /// Cancels an in-flight query by id.
    ///
    /// The request must travel on its own connection: the service answers each connection in
    /// order, so a cancel queued behind the query it targets would not be read until that query
    /// finished.
    pub async fn cancel(
        &mut self,
        query_id: u64,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self
            .send_request(&ClientRequest::Cancel { query_id })
            .await?;
        Self::expect_variant(envelope, |payload| {
            matches!(payload, ResponsePayload::CancelAck)
        })
    }

    /// Fetches subsequent page of results for an active query session.
    pub async fn get_rows(
        &mut self,
        session_id: u64,
        offset: usize,
        limit: usize,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self
            .send_request(&ClientRequest::GetRows {
                session_id,
                offset,
                limit,
            })
            .await?;
        match &envelope.payload {
            ResponsePayload::RowsResult {
                session_id: echoed_session,
                offset: echoed_offset,
                ..
            } => {
                Self::expect_echoed("session_id", session_id, echoed_session)?;
                Self::expect_echoed("offset", offset, echoed_offset)?;
                Ok(envelope)
            }
            _ => Err(ClientError::UnexpectedResponse),
        }
    }

    /// Reads the current state of every volume the service indexes. The state rides in the
    /// envelope's volume list; the payload only acknowledges the read.
    pub async fn get_status(&mut self) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self.send_request(&ClientRequest::GetStatus).await?;
        Self::expect_variant(envelope, |payload| {
            matches!(payload, ResponsePayload::StatusAck)
        })
    }

    /// Waits on this connection until the service's [`IndexCursor`] differs from `since`, or until
    /// `timeout_ms` (clamped to [`MAX_WAIT_FOR_INDEX_CHANGE_MS`]) elapses. The call extends its
    /// read deadline by the clamped wait window so transport timeout does not cut the wait short.
    pub async fn wait_for_index_change(
        &mut self,
        since: IndexCursor,
        timeout_ms: u32,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let clamped_ms = timeout_ms.min(MAX_WAIT_FOR_INDEX_CHANGE_MS);
        let deadline = self
            .io_timeout
            .saturating_add(Duration::from_millis(u64::from(clamped_ms)));
        let envelope = self
            .send_request_with_timeout(
                &ClientRequest::WaitForIndexChange {
                    since,
                    timeout_ms: clamped_ms,
                },
                deadline,
            )
            .await?;
        Self::expect_variant(envelope, |payload| {
            matches!(payload, ResponsePayload::IndexRevision { .. })
        })
    }

    /// Reads the content-index lifecycle, including backfill progress and the last error.
    pub async fn get_content_index_status(
        &mut self,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self
            .send_request(&ClientRequest::GetContentIndexStatus)
            .await?;
        Self::expect_variant(envelope, |payload| {
            matches!(payload, ResponsePayload::ContentIndexStatus { .. })
        })
    }

    /// Clears the entire full-text content index (CNT-07).
    pub async fn clear_content_index(&mut self) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self.send_request(&ClientRequest::ClearContentIndex).await?;
        Self::expect_variant(envelope, |payload| {
            matches!(payload, ResponsePayload::ClearContentIndexAck { .. })
        })
    }

    /// Triggers an asynchronous rescan of one volume (`Some(volume_id)`) or all indexed sources.
    pub async fn rescan(
        &mut self,
        volume_id: Option<u16>,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self
            .send_request(&ClientRequest::Rescan { volume_id })
            .await?;
        match &envelope.payload {
            ResponsePayload::RescanAck {
                volume_id: echoed, ..
            } => {
                Self::expect_echoed("volume_id", volume_id, echoed)?;
                Ok(envelope)
            }
            _ => Err(ClientError::UnexpectedResponse),
        }
    }

    /// Lists all active indexed sources (NTFS volumes and folder sources).
    pub async fn get_sources(&mut self) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self.send_request(&ClientRequest::GetSources).await?;
        Self::expect_variant(envelope, |payload| {
            matches!(payload, ResponsePayload::SourcesResult { .. })
        })
    }

    /// Registers a folder path as an indexed folder source and persists the configuration.
    pub async fn add_folder_source(
        &mut self,
        path: &str,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self
            .send_request(&ClientRequest::AddFolderSource {
                path: path.to_string(),
            })
            .await?;
        Self::expect_variant(envelope, |payload| {
            matches!(payload, ResponsePayload::SourcesResult { .. })
        })
    }

    /// Unregisters a folder source by path and persists the configuration.
    pub async fn remove_folder_source(
        &mut self,
        path: &str,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self
            .send_request(&ClientRequest::RemoveFolderSource {
                path: path.to_string(),
            })
            .await?;
        Self::expect_variant(envelope, |payload| {
            matches!(payload, ResponsePayload::SourcesResult { .. })
        })
    }

    /// Triggers a targeted rescan of a single indexed source.
    pub async fn rescan_source(
        &mut self,
        source_id: SourceId,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self
            .send_request(&ClientRequest::RescanSource { source_id })
            .await?;
        match &envelope.payload {
            ResponsePayload::RescanSourceAck {
                source_id: echoed, ..
            } => {
                Self::expect_echoed("source_id", source_id, echoed)?;
                Ok(envelope)
            }
            _ => Err(ClientError::UnexpectedResponse),
        }
    }

    /// Reads the current status of the optional extended-property side-table index.
    pub async fn get_property_index_status(
        &mut self,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self
            .send_request(&ClientRequest::GetPropertyIndexStatus)
            .await?;
        Self::expect_variant(envelope, |payload| {
            matches!(payload, ResponsePayload::PropertyIndexStatus { .. })
        })
    }

    /// Enables or disables extended-property indexing and persists the setting.
    pub async fn set_property_index_enabled(
        &mut self,
        enabled: bool,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self
            .send_request(&ClientRequest::SetPropertyIndexEnabled { enabled })
            .await?;
        Self::expect_variant(envelope, |payload| {
            matches!(payload, ResponsePayload::PropertyIndexStatus { .. })
        })
    }

    /// Reads bounded index journal entries recorded strictly after `after_seq`.
    pub async fn get_index_journal(
        &mut self,
        after_seq: u64,
        limit: usize,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self
            .send_request(&ClientRequest::GetIndexJournal { after_seq, limit })
            .await?;
        Self::expect_variant(envelope, |payload| {
            matches!(payload, ResponsePayload::IndexJournalResult { .. })
        })
    }

    /// Enables or disables bounded index journal recording and persists the setting.
    pub async fn set_index_journal_enabled(
        &mut self,
        enabled: bool,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self
            .send_request(&ClientRequest::SetIndexJournalEnabled { enabled })
            .await?;
        Self::expect_variant(envelope, |payload| {
            matches!(payload, ResponsePayload::IndexJournalStatus { .. })
        })
    }

    /// Retrieves service configuration TOML string.
    pub async fn get_config(&mut self) -> Result<Envelope<ResponsePayload>, ClientError> {
        let envelope = self.send_request(&ClientRequest::GetConfig).await?;
        Self::expect_variant(envelope, |payload| {
            matches!(payload, ResponsePayload::ConfigResult { .. })
        })
    }

    /// Requests reloading configuration from `%ProgramData%\Cairn\service.toml`.
    ///
    /// Any authenticated local caller may ask; when `admin_only_query` is active the service
    /// refuses standard users, and the refusal arrives as [`ClientError::Unauthorized`]. A reload
    /// that is allowed but cannot read the file reports `Ok((false, message))`.
    pub async fn reload_service_config(&mut self) -> Result<(bool, String), ClientError> {
        let envelope = self.send_request(&ClientRequest::ReloadConfig).await?;
        match envelope.payload {
            ResponsePayload::ReloadConfigAck { success, message } => Ok((success, message)),
            _ => Err(ClientError::UnexpectedResponse),
        }
    }

    /// Submits a full service configuration to the service.
    ///
    /// Index configuration is a local-user operation: the service validates the document, persists
    /// it with its SYSTEM/Administrators descriptor and applies it without a UAC prompt.
    /// `expected_revision` must be the revision `ConfigResult` returned for the document this
    /// submission is based on; when another writer has since changed the configuration the
    /// service refuses the submission with [`ClientError::ConfigRevisionConflict`] and the
    /// document is not applied. `Ok((false, message))` carries a policy refusal (a standard
    /// user changing `admin_only_query`, for example) or an invalid document.
    pub async fn submit_service_config(
        &mut self,
        config_toml: &str,
        expected_revision: u64,
    ) -> Result<(bool, String), ClientError> {
        let envelope = self
            .send_request(&ClientRequest::SetConfig {
                config_toml: config_toml.to_string(),
                expected_revision,
            })
            .await?;
        match envelope.payload {
            ResponsePayload::SetConfigAck { success, message } => Ok((success, message)),
            _ => Err(ClientError::UnexpectedResponse),
        }
    }

    /// Overrides the deadline for one request exchange: the request write and flush, then the
    /// response read.
    pub fn set_io_timeout(&mut self, timeout: Duration) {
        self.io_timeout = timeout;
    }

    pub(crate) fn expect_variant(
        envelope: Envelope<ResponsePayload>,
        accepted: impl FnOnce(&ResponsePayload) -> bool,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        if accepted(&envelope.payload) {
            Ok(envelope)
        } else {
            Err(ClientError::UnexpectedResponse)
        }
    }

    pub(crate) fn expect_echoed<T: PartialEq + std::fmt::Debug>(
        field: &'static str,
        requested: T,
        echoed: &T,
    ) -> Result<(), ClientError> {
        if *echoed == requested {
            Ok(())
        } else {
            Err(ClientError::ResponseMismatch {
                detail: format!("{field}: requested {requested:?}, service echoed {echoed:?}"),
            })
        }
    }

    /// Sends one request frame and reads the matching response envelope.
    ///
    /// A service-level `ResponsePayload::Error` reply is reported through
    /// `ClientError::service_error` classification; payload validation against the request
    /// variant is left to the typed helpers in this module.
    pub async fn send_request(
        &mut self,
        req: &ClientRequest,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        self.send_request_with_timeout(req, self.io_timeout).await
    }

    async fn send_request_with_timeout(
        &mut self,
        req: &ClientRequest,
        timeout: Duration,
    ) -> Result<Envelope<ResponsePayload>, ClientError> {
        if self.poisoned {
            return Err(ClientError::ConnectionPoisoned);
        }
        if let Err(error) = self.stream.stage_frame(PROTOCOL_VERSION, req) {
            self.stream.discard_staged_frame();
            return Err(ClientError::Codec(error));
        }
        self.poisoned = true;
        let exchange = tokio::time::timeout(timeout, async {
            self.stream
                .write_staged_frame()
                .await
                .map_err(ClientError::ConnectFailed)?;
            self.read_response_inner().await
        })
        .await;
        let envelope = match exchange {
            Ok(Ok(envelope)) => {
                self.poisoned = false;
                envelope
            }
            Ok(Err(error)) => {
                self.poisoned = true;
                return Err(error);
            }
            Err(_) => {
                self.poisoned = true;
                self.stream.discard_staged_frame();
                self.stream.reset_read_buf();
                return Err(ClientError::Timeout);
            }
        };
        if let ResponsePayload::Error { code, message } = envelope.payload {
            return Err(Self::service_error(code, message));
        }
        Ok(envelope)
    }

    async fn read_response_inner(&mut self) -> Result<Envelope<ResponsePayload>, ClientError> {
        let mut temp_buf = [0u8; 8192];
        loop {
            match self.stream.try_decode::<Envelope<ResponsePayload>>() {
                Ok(Some(envelope)) => return Ok(envelope),
                Ok(None) => {}
                Err(CodecError::IncompatibleVersion { received }) => {
                    self.stream.reset_read_buf();
                    return Err(ClientError::IncompatibleProtocolVersion {
                        server_protocol_version: u32::from(received),
                        client_protocol_version: u32::from(PROTOCOL_VERSION),
                    });
                }
                Err(other) => {
                    self.stream.reset_read_buf();
                    return Err(ClientError::Codec(other));
                }
            }

            match self.stream.read_more(&mut temp_buf).await {
                Ok(0) => {
                    self.stream.reset_read_buf();
                    return Err(ClientError::ConnectionClosed);
                }
                Ok(_) => {}
                Err(error) => {
                    self.stream.reset_read_buf();
                    return Err(ClientError::ConnectFailed(error));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cairn_protocol::codec::{encode_frame, encode_frame_with_version, try_decode_frame};
    #[cfg(windows)]
    use cairn_protocol::message::ERROR_CODE_INVALID_REQUEST;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    #[cfg(windows)]
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    #[cfg(windows)]
    async fn with_test_timeout<T>(fut: impl Future<Output = T>) -> T {
        match tokio::time::timeout(Duration::from_secs(30), fut).await {
            Ok(value) => value,
            Err(_) => panic!("test future timed out after 30 seconds"),
        }
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn a_missing_pipe_fails_without_waiting_out_the_backoff() {
        with_test_timeout(a_missing_pipe_fails_without_waiting_out_the_backoff_body()).await;
    }

    #[cfg(windows)]
    async fn a_missing_pipe_fails_without_waiting_out_the_backoff_body() {
        let started = std::time::Instant::now();
        let pipe = format!(r"\\.\pipe\cairn.client.missing.{}", std::process::id());
        let Err(error) = CairnClient::connect_to(&pipe).await else {
            panic!("a missing pipe cannot connect");
        };
        assert!(matches!(error, ClientError::ConnectFailed(_)));
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "a missing pipe must fail immediately, not wait out the retry backoff"
        );
    }

    #[test]
    fn only_a_busy_pipe_counts_as_a_transient_open_failure() {
        assert!(pipe_is_busy(&std::io::Error::from_raw_os_error(231)));
        assert!(!pipe_is_busy(&std::io::Error::from_raw_os_error(2)));
        assert!(!pipe_is_busy(&std::io::Error::from(
            std::io::ErrorKind::NotFound
        )));
    }

    #[test]
    fn service_denials_are_classified_for_the_frontend() {
        let unauthorized = ClientError::Unauthorized {
            message: "denied".to_string(),
        };
        assert!(unauthorized.is_unauthorized());
        assert!(!unauthorized.is_protocol_incompatible());

        let incompatible = ClientError::IncompatibleProtocolVersion {
            server_protocol_version: 2,
            client_protocol_version: u32::from(PROTOCOL_VERSION),
        };
        assert!(incompatible.is_protocol_incompatible());
        assert!(!incompatible.is_unauthorized());

        let rejected = ClientError::HandshakeRejected {
            message: "send Hello first".to_string(),
        };
        assert!(rejected.is_protocol_incompatible());

        let admin_only = CairnClient::service_error(
            ERROR_CODE_ADMIN_ONLY_QUERY,
            "administrators-only query mode".to_string(),
        );
        assert!(matches!(admin_only, ClientError::Unauthorized { .. }));

        let conflict = CairnClient::service_error(
            ERROR_CODE_CONFIG_REVISION_CONFLICT,
            "service configuration changed since it was read".to_string(),
        );
        assert!(matches!(
            conflict,
            ClientError::ConfigRevisionConflict { .. }
        ));
        assert!(conflict.is_config_revision_conflict());
        assert!(!conflict.is_unauthorized());
        assert_eq!(
            conflict.server_protocol_code(),
            Some(ERROR_CODE_CONFIG_REVISION_CONFLICT)
        );

        let expired = CairnClient::service_error(
            cairn_protocol::message::ERROR_CODE_SESSION_EXPIRED,
            "query session expired".to_string(),
        );
        assert!(matches!(
            expired,
            ClientError::ServerProtocolError { code, .. } if code == cairn_protocol::message::ERROR_CODE_SESSION_EXPIRED
        ));
    }

    #[cfg(windows)]
    fn client_over(pipe: NamedPipeClient) -> CairnClient {
        CairnClient {
            stream: FramedPipeStream::new(pipe),
            io_timeout: CairnClient::DEFAULT_IO_TIMEOUT,
            poisoned: false,
            server_protocol_version: 0,
            caller_is_admin: false,
        }
    }

    #[cfg(windows)]
    async fn stub_pipe_pair(name: &str) -> (NamedPipeServer, CairnClient) {
        let server = ServerOptions::new()
            .first_pipe_instance(true)
            .create(name)
            .expect("create stub pipe");
        let owned = name.to_string();
        let pipe = tokio::task::spawn_blocking(move || CairnClient::open_pipe_to(&owned))
            .await
            .expect("client thread")
            .expect("open stub pipe");
        (server, client_over(pipe))
    }

    #[cfg(windows)]
    async fn read_stub_request(
        server: &mut NamedPipeServer,
        buf: &mut Vec<u8>,
    ) -> Option<ClientRequest> {
        let mut tmp = [0u8; 8192];
        loop {
            if let Some((consumed, request)) =
                try_decode_frame::<ClientRequest>(buf).expect("decode stub request")
            {
                buf.drain(0..consumed);
                return Some(request);
            }
            let n = server.read(&mut tmp).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
    }

    #[cfg(windows)]
    async fn write_stub_response(server: &mut NamedPipeServer, reply: ResponsePayload) {
        let frame = encode_frame(&Envelope {
            volumes: Vec::new(),
            payload: reply,
        })
        .expect("encode stub answer");
        server.write_all(&frame).await.expect("stub write");
        server.flush().await.expect("stub flush");
    }

    #[cfg(windows)]
    async fn answer_one_request(server: &mut NamedPipeServer, reply: ResponsePayload) {
        server.connect().await.expect("stub connect");
        let mut buf = [0u8; 4096];
        let read = server.read(&mut buf).await.expect("stub read");
        assert!(
            read > 0,
            "the client must have sent a request frame before awaiting a reply"
        );
        write_stub_response(server, reply).await;
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn query_sends_defaults_and_sort_spec_over_wire_and_decodes_rows() {
        with_test_timeout(query_sends_defaults_and_sort_spec_over_wire_and_decodes_rows_body())
            .await;
    }

    #[cfg(windows)]
    async fn query_sends_defaults_and_sort_spec_over_wire_and_decodes_rows_body() {
        use cairn_protocol::message::{
            FileRowData, PropertyKind, QueryDegradedReason, RecordPropertyData, SortColumn,
            SortDirection, SortKey,
        };

        let (mut server, mut client) = stub_pipe_pair(r"\\.\pipe\cairn.client.stub.query").await;
        let defaults = QueryDefaults {
            case_sensitive: true,
            match_path: true,
            exclude_hidden: true,
            exclude_system: true,
            ..Default::default()
        };
        let requested_sort = SortSpec {
            keys: vec![
                SortKey::new(SortColumn::Size, SortDirection::Descending),
                SortKey::new(SortColumn::Name, SortDirection::Ascending),
            ],
        };
        let raw = "报告 季度";
        let expected_sort = requested_sort.clone();
        let expected_scope = Some(SourceId(1_000));
        let task = tokio::spawn(async move {
            client
                .query(4, raw, defaults, &expected_sort, 10, expected_scope)
                .await
        });

        server.connect().await.expect("stub connect");
        let mut buf = [0u8; 4096];
        let read = server.read(&mut buf).await.expect("stub read");
        let (_, request) = try_decode_frame::<ClientRequest>(&buf[..read])
            .expect("stub decode")
            .expect("complete frame");

        match request {
            ClientRequest::Query {
                raw_query,
                defaults: received,
                sort_spec,
                first_page_limit,
                source_scope,
                ..
            } => {
                assert_eq!(raw_query, raw, "the text must reach the service as typed");
                assert!(
                    !raw_query.contains("case:") && !raw_query.contains("path:"),
                    "toggles must not be spliced into the text"
                );
                assert_eq!(received, defaults);
                assert_eq!(sort_spec, requested_sort);
                assert_eq!(first_page_limit, 10);
                assert_eq!(source_scope, expected_scope);
            }
            other => panic!("Expected a Query request, got {other:?}"),
        }

        let sample_row = FileRowData {
            frn: 42,
            name: "报告.docx".to_string(),
            path: r"C:\docs\报告.docx".to_string(),
            size: 4096,
            modified_ts: 1_700_000_000,
            created_ts: 1_690_000_000,
            is_dir: false,
            flags: 0,
            name_highlights: vec![(0, 2)],
            path_highlights: vec![],
            snippets: vec!["第一季度摘要".to_string(), "第二季度总结".to_string()],
            properties: Some(RecordPropertyData {
                length_ms: Some(12_000),
                author: Some("Alice".to_string()),
                tags: Some("finance".to_string()),
                dimensions: Some((1920, 1080)),
                framerate_mfps: Some(30_000),
            }),
            source_id: SourceId(2),
        };
        let fallback_sort = SortSpec::default();
        let degraded_reason = QueryDegradedReason::PropertyIndexDisabled {
            requested: vec![PropertyKind::Author],
        };
        let frame = encode_frame(&Envelope {
            volumes: Vec::new(),
            payload: ResponsePayload::QueryResult {
                query_id: 4,
                session_id: 1,
                total_matches: 1,
                total_bytes: 4096,
                first_page: vec![sample_row.clone()],
                applied_sort: fallback_sort.clone(),
                degraded: Some(degraded_reason.clone()),
                index_cursor: IndexCursor::ZERO,
            },
        })
        .expect("encode stub answer");
        server.write_all(&frame).await.expect("stub write");
        server.flush().await.expect("stub flush");
        let env = task
            .await
            .expect("query task")
            .expect("query must succeed over the stub");
        match env.payload {
            ResponsePayload::QueryResult {
                first_page,
                applied_sort,
                degraded,
                ..
            } => {
                assert_eq!(first_page, vec![sample_row]);
                assert_eq!(applied_sort, fallback_sort);
                assert_eq!(degraded, Some(degraded_reason));
            }
            other => panic!("Expected QueryResult, got {other:?}"),
        }
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn cancel_sends_the_query_id() {
        with_test_timeout(cancel_sends_the_query_id_body()).await;
    }

    #[cfg(windows)]
    async fn cancel_sends_the_query_id_body() {
        let (mut server, mut client) = stub_pipe_pair(r"\\.\pipe\cairn.client.stub.cancel").await;
        let task = tokio::spawn(async move { client.cancel(9).await });

        server.connect().await.expect("stub connect");
        let mut buf = [0u8; 4096];
        let read = server.read(&mut buf).await.expect("stub read");
        let (_, request) = try_decode_frame::<ClientRequest>(&buf[..read])
            .expect("stub decode")
            .expect("complete frame");
        match request {
            ClientRequest::Cancel { query_id } => assert_eq!(query_id, 9),
            other => panic!("Expected a Cancel request, got {other:?}"),
        }

        write_stub_response(&mut server, ResponsePayload::CancelAck).await;
        task.await
            .expect("cancel task")
            .expect("cancel must succeed over the stub");
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn hello_reports_a_service_of_another_version_as_incompatible() {
        with_test_timeout(hello_reports_a_service_of_another_version_as_incompatible_body()).await;
    }

    #[cfg(windows)]
    async fn hello_reports_a_service_of_another_version_as_incompatible_body() {
        let (mut server, mut client) = stub_pipe_pair(r"\\.\pipe\cairn.client.stub.version").await;
        let reply = ResponsePayload::HelloAck {
            server_protocol_version: 999,
            caller_is_admin: false,
        };
        let task = tokio::spawn(async move { client.hello().await });
        answer_one_request(&mut server, reply).await;

        let error = task
            .await
            .unwrap()
            .expect_err("version 999 must not be accepted");
        match error {
            ClientError::IncompatibleProtocolVersion {
                server_protocol_version,
                client_protocol_version,
            } => {
                assert_eq!(server_protocol_version, 999);
                assert_eq!(client_protocol_version, u32::from(PROTOCOL_VERSION));
            }
            other => panic!("expected IncompatibleProtocolVersion, got {other:?}"),
        }
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn a_foreign_frame_header_is_reported_as_incompatible() {
        with_test_timeout(a_foreign_frame_header_is_reported_as_incompatible_body()).await;
    }

    #[cfg(windows)]
    async fn a_foreign_frame_header_is_reported_as_incompatible_body() {
        let (mut server, mut client) =
            stub_pipe_pair(r"\\.\pipe\cairn.client.stub.foreign_frame").await;
        let task = tokio::spawn(async move { client.get_status().await });

        server.connect().await.expect("stub connect");
        let mut buf = [0u8; 4096];
        let read = server.read(&mut buf).await.expect("stub read");
        assert!(read > 0, "the client must send its request first");

        let peer_protocol_version = PROTOCOL_VERSION + 1;
        let frame = encode_frame_with_version(
            peer_protocol_version,
            &Envelope {
                volumes: Vec::new(),
                payload: ResponsePayload::CancelAck,
            },
        )
        .expect("encode foreign frame");
        server.write_all(&frame).await.expect("stub write");
        server.flush().await.expect("stub flush");

        let error = task
            .await
            .unwrap()
            .expect_err("the foreign frame header must be rejected");
        match error {
            ClientError::IncompatibleProtocolVersion {
                server_protocol_version,
                client_protocol_version,
            } => {
                assert_eq!(server_protocol_version, u32::from(peer_protocol_version));
                assert_eq!(client_protocol_version, u32::from(PROTOCOL_VERSION));
            }
            other => panic!("expected IncompatibleProtocolVersion, got {other:?}"),
        }
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn a_rejected_handshake_becomes_an_explainable_client_error() {
        with_test_timeout(a_rejected_handshake_becomes_an_explainable_client_error_body()).await;
    }

    #[cfg(windows)]
    async fn a_rejected_handshake_becomes_an_explainable_client_error_body() {
        let (mut server, mut client) = stub_pipe_pair(r"\\.\pipe\cairn.client.stub.rejected").await;
        let reply = ResponsePayload::Error {
            code: ERROR_CODE_PROTOCOL_VERSION_MISMATCH,
            message: "Incompatible protocol version: client=2, server=1".to_string(),
        };
        let task = tokio::spawn(async move { client.hello().await });
        answer_one_request(&mut server, reply).await;

        let error = task
            .await
            .unwrap()
            .expect_err("a rejected handshake is an error");
        assert!(error.is_protocol_incompatible(), "{error:?}");
        assert!(
            error.to_string().contains("client=2"),
            "the service reason must reach the user: {error}"
        );
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn reload_of_a_denied_request_surfaces_unauthorized() {
        with_test_timeout(reload_of_a_denied_request_surfaces_unauthorized_body()).await;
    }

    #[cfg(windows)]
    async fn reload_of_a_denied_request_surfaces_unauthorized_body() {
        let (mut server, mut client) = stub_pipe_pair(r"\\.\pipe\cairn.client.stub.denied").await;
        let reply = ResponsePayload::Error {
            code: ERROR_CODE_UNAUTHORIZED,
            message: "StandardUser may not change service configuration (SVC-05)".to_string(),
        };
        let task = tokio::spawn(async move { client.reload_service_config().await });
        answer_one_request(&mut server, reply).await;

        let error = task
            .await
            .unwrap()
            .expect_err("a denial is not a successful reload");
        assert!(error.is_unauthorized(), "{error:?}");
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn successful_handshake_keeps_the_privilege_the_service_observed() {
        with_test_timeout(successful_handshake_keeps_the_privilege_the_service_observed_body())
            .await;
    }

    #[cfg(windows)]
    async fn successful_handshake_keeps_the_privilege_the_service_observed_body() {
        let (mut server, client) = stub_pipe_pair(r"\\.\pipe\cairn.client.stub.privilege").await;
        let reply = ResponsePayload::HelloAck {
            server_protocol_version: PROTOCOL_VERSION as u32,
            caller_is_admin: false,
        };
        let task = tokio::spawn(async move {
            let mut client = client;
            client.hello().await?;
            Ok::<_, ClientError>(client)
        });
        answer_one_request(&mut server, reply).await;

        let client = task.await.unwrap().expect("compatible handshake");
        assert_eq!(client.server_protocol_version(), PROTOCOL_VERSION as u32);
        assert!(
            !client.caller_is_admin(),
            "the client must not invent a privilege the service did not confirm"
        );
    }

    #[tokio::test(start_paused = true)]
    #[cfg(windows)]
    async fn read_response_times_out_when_service_hangs() {
        let (mut server, mut client) =
            stub_pipe_pair(r"\\.\pipe\cairn.client.stub.read_timeout").await;
        let task = tokio::spawn(async move { client.get_status().await });

        server.connect().await.expect("stub connect");
        let mut buf = [0u8; 4096];
        let read = server.read(&mut buf).await.expect("stub read");
        assert!(read > 0);

        tokio::time::advance(CairnClient::DEFAULT_IO_TIMEOUT + Duration::from_secs(1)).await;

        let result = task.await.expect("task must complete");
        assert!(
            matches!(result, Err(ClientError::Timeout)),
            "expected Timeout, got {result:?}"
        );
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn every_request_surfaces_a_service_error() {
        with_test_timeout(every_request_surfaces_a_service_error_body()).await;
    }

    #[cfg(windows)]
    async fn every_request_surfaces_a_service_error_body() {
        let (mut server, mut client) =
            stub_pipe_pair(r"\\.\pipe\cairn.client.stub.every_request_error").await;
        let server_task = tokio::spawn(async move {
            server.connect().await.expect("stub connect");
            let mut buf = Vec::new();
            while read_stub_request(&mut server, &mut buf).await.is_some() {
                write_stub_response(
                    &mut server,
                    ResponsePayload::Error {
                        code: ERROR_CODE_INVALID_REQUEST,
                        message: "the service refused this request".to_string(),
                    },
                )
                .await;
            }
        });

        let defaults = QueryDefaults::default();
        let sort = SortSpec::default();
        let results: Vec<(&str, Result<(), ClientError>)> = vec![
            ("hello", client.hello().await.map(|_| ())),
            (
                "query",
                client
                    .query(1, "notes", defaults, &sort, 10, None)
                    .await
                    .map(|_| ()),
            ),
            ("cancel", client.cancel(1).await.map(|_| ())),
            ("get_rows", client.get_rows(1, 0, 50).await.map(|_| ())),
            ("get_status", client.get_status().await.map(|_| ())),
            (
                "get_content_index_status",
                client.get_content_index_status().await.map(|_| ()),
            ),
            (
                "clear_content_index",
                client.clear_content_index().await.map(|_| ()),
            ),
            ("rescan", client.rescan(None).await.map(|_| ())),
            ("get_sources", client.get_sources().await.map(|_| ())),
            (
                "add_folder_source",
                client.add_folder_source(r"C:\docs").await.map(|_| ()),
            ),
            (
                "remove_folder_source",
                client.remove_folder_source(r"C:\docs").await.map(|_| ()),
            ),
            (
                "rescan_source",
                client.rescan_source(SourceId(1_000)).await.map(|_| ()),
            ),
            (
                "get_property_index_status",
                client.get_property_index_status().await.map(|_| ()),
            ),
            (
                "set_property_index_enabled",
                client.set_property_index_enabled(true).await.map(|_| ()),
            ),
            (
                "get_index_journal",
                client.get_index_journal(0, 10).await.map(|_| ()),
            ),
            (
                "set_index_journal_enabled",
                client.set_index_journal_enabled(true).await.map(|_| ()),
            ),
            ("get_config", client.get_config().await.map(|_| ())),
            (
                "reload_service_config",
                client.reload_service_config().await.map(|_| ()),
            ),
            (
                "submit_service_config",
                client.submit_service_config("x = 1", 0).await.map(|_| ()),
            ),
        ];
        drop(client);
        server_task.await.expect("stub server");

        for (request, result) in results {
            match result {
                Err(ClientError::ServerProtocolError { code, .. }) => {
                    assert_eq!(
                        code, ERROR_CODE_INVALID_REQUEST,
                        "{request} lost the service code"
                    );
                }
                other => panic!("{request} must surface the service error, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn an_unexpected_payload_variant_is_rejected() {
        with_test_timeout(an_unexpected_payload_variant_is_rejected_body()).await;
    }

    #[cfg(windows)]
    async fn an_unexpected_payload_variant_is_rejected_body() {
        let (mut server, mut client) =
            stub_pipe_pair(r"\\.\pipe\cairn.client.stub.unexpected_variant").await;
        let server_task = tokio::spawn(async move {
            server.connect().await.expect("stub connect");
            let mut buf = Vec::new();
            while let Some(request) = read_stub_request(&mut server, &mut buf).await {
                let reply = match request {
                    ClientRequest::Query { .. } => ResponsePayload::StatusAck,
                    ClientRequest::GetStatus => ResponsePayload::CancelAck,
                    other => panic!("unexpected stub request: {other:?}"),
                };
                write_stub_response(&mut server, reply).await;
            }
        });

        let query = client
            .query(
                3,
                "notes",
                QueryDefaults::default(),
                &SortSpec::default(),
                10,
                None,
            )
            .await;
        assert!(
            matches!(query, Err(ClientError::UnexpectedResponse)),
            "a query answered with StatusAck must be rejected, got {query:?}"
        );
        let status = client.get_status().await;
        assert!(
            matches!(status, Err(ClientError::UnexpectedResponse)),
            "a status read answered with CancelAck must be rejected, got {status:?}"
        );

        drop(client);
        server_task.await.expect("stub server");
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn mismatched_echoed_identifiers_are_rejected() {
        with_test_timeout(mismatched_echoed_identifiers_are_rejected_body()).await;
    }

    #[cfg(windows)]
    async fn mismatched_echoed_identifiers_are_rejected_body() {
        let (mut server, mut client) =
            stub_pipe_pair(r"\\.\pipe\cairn.client.stub.echoed_ids").await;
        let server_task = tokio::spawn(async move {
            server.connect().await.expect("stub connect");
            let mut buf = Vec::new();
            while let Some(request) = read_stub_request(&mut server, &mut buf).await {
                let reply = match request {
                    ClientRequest::Query {
                        query_id,
                        sort_spec,
                        ..
                    } => ResponsePayload::QueryResult {
                        query_id: query_id + 1,
                        session_id: 1,
                        total_matches: 0,
                        total_bytes: 0,
                        first_page: Vec::new(),
                        applied_sort: sort_spec,
                        degraded: None,
                        index_cursor: IndexCursor::ZERO,
                    },
                    ClientRequest::GetRows {
                        session_id, offset, ..
                    } => ResponsePayload::RowsResult {
                        session_id,
                        offset: offset + 1,
                        rows: Vec::new(),
                    },
                    ClientRequest::Rescan { .. } => ResponsePayload::RescanAck {
                        volume_id: Some(9),
                        success: true,
                    },
                    ClientRequest::RescanSource { source_id } => ResponsePayload::RescanSourceAck {
                        source_id: SourceId(source_id.0 + 1),
                        success: true,
                    },
                    other => panic!("unexpected stub request: {other:?}"),
                };
                write_stub_response(&mut server, reply).await;
            }
        });

        let query = client
            .query(
                4,
                "notes",
                QueryDefaults::default(),
                &SortSpec::default(),
                10,
                None,
            )
            .await;
        assert!(
            matches!(query, Err(ClientError::ResponseMismatch { .. })),
            "a different query_id must be rejected, got {query:?}"
        );
        let rows = client.get_rows(7, 100, 50).await;
        assert!(
            matches!(rows, Err(ClientError::ResponseMismatch { .. })),
            "a different offset must be rejected, got {rows:?}"
        );
        let rescan = client.rescan(Some(2)).await;
        assert!(
            matches!(rescan, Err(ClientError::ResponseMismatch { .. })),
            "a different volume_id must be rejected, got {rescan:?}"
        );
        let rescan_source = client.rescan_source(SourceId(1_000)).await;
        assert!(
            matches!(rescan_source, Err(ClientError::ResponseMismatch { .. })),
            "a different source_id must be rejected, got {rescan_source:?}"
        );

        drop(client);
        server_task.await.expect("stub server");
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn dropping_an_in_flight_request_poisons_the_connection() {
        with_test_timeout(dropping_an_in_flight_request_poisons_the_connection_body()).await;
    }

    #[cfg(windows)]
    async fn dropping_an_in_flight_request_poisons_the_connection_body() {
        let (server, mut client) =
            stub_pipe_pair(r"\\.\pipe\cairn.client.stub.cancelled_request").await;
        server.connect().await.expect("stub connect");
        client.set_io_timeout(Duration::from_secs(30));

        let payload = "x".repeat(1024 * 1024);
        let mut pending = Box::pin(client.submit_service_config(&payload, 0));
        if tokio::time::timeout(Duration::from_millis(50), &mut pending)
            .await
            .is_ok()
        {
            panic!("the stub never answers the request");
        }
        drop(pending);

        let error = client.get_status().await;
        assert!(
            matches!(error, Err(ClientError::ConnectionPoisoned)),
            "a cancelled exchange must never leave a reusable connection, got {error:?}"
        );
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn a_timed_out_request_poisons_the_connection() {
        with_test_timeout(a_timed_out_request_poisons_the_connection_body()).await;
    }

    #[cfg(windows)]
    async fn a_timed_out_request_poisons_the_connection_body() {
        let (server, mut client) =
            stub_pipe_pair(r"\\.\pipe\cairn.client.stub.write_deadline").await;
        server.connect().await.expect("stub connect");
        client.set_io_timeout(Duration::from_millis(150));

        let unanswered = client
            .submit_service_config(&"x".repeat(1024 * 1024), 0)
            .await;
        assert!(
            matches!(unanswered, Err(ClientError::Timeout)),
            "a server that never reads must time out, got {unanswered:?}"
        );

        let fail_fast = client.get_status().await;
        assert!(
            matches!(fail_fast, Err(ClientError::ConnectionPoisoned)),
            "a poisoned connection must reject further requests, got {fail_fast:?}"
        );
        let still_fail_fast = client
            .query(
                1,
                "notes",
                QueryDefaults::default(),
                &SortSpec::default(),
                10,
                None,
            )
            .await;
        assert!(
            matches!(still_fail_fast, Err(ClientError::ConnectionPoisoned)),
            "poisoning must cover every request, got {still_fail_fast:?}"
        );

        drop(server);
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn platform_control_methods_round_trip_each_request_and_response() {
        with_test_timeout(platform_control_methods_round_trip_each_request_and_response_body())
            .await;
    }

    #[cfg(windows)]
    async fn platform_control_methods_round_trip_each_request_and_response_body() {
        use cairn_protocol::status::{
            ContentIndexState, IndexJournalEntry, IndexJournalStatus, JournalChangeKind,
            PropertyIndexStatus, SourceKind, SourceStatusSummary, VolumeState,
        };

        let pipe = r"\\.\pipe\cairn.client.stub.platform_controls";
        let mut server = ServerOptions::new()
            .first_pipe_instance(true)
            .create(pipe)
            .expect("create server");
        let pipe_name = pipe.to_string();
        let client_fut = tokio::spawn(async move {
            let mut client = CairnClient::connect_to(&pipe_name).await?;
            let r1 = client.rescan(Some(2)).await?;
            let r2 = client.get_sources().await?;
            let r3 = client.add_folder_source(r"D:\Work").await?;
            let r4 = client.remove_folder_source(r"D:\Work").await?;
            let r5 = client.rescan_source(SourceId(1_000)).await?;
            let r6 = client.get_property_index_status().await?;
            let r7 = client.set_property_index_enabled(true).await?;
            let r8 = client.get_index_journal(10, 50).await?;
            let r9 = client.set_index_journal_enabled(false).await?;
            Ok::<_, ClientError>((r1, r2, r3, r4, r5, r6, r7, r8, r9))
        });

        server.connect().await.expect("accept");
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let sample_source = SourceStatusSummary {
            source_id: SourceId(1_000),
            kind: SourceKind::Folder,
            root_path: r"D:\Work".to_string(),
            volume_guid: String::new(),
            status: VolumeState::Synced,
            indexed_count: 12,
            live_watch_enabled: true,
        };
        let sample_prop_status = PropertyIndexStatus {
            state: ContentIndexState::Ready,
            enabled: true,
            indexed_records: 8,
            side_table_bytes: 512,
            last_updated_ts: 1_700_000_000,
        };
        let sample_journal_status = IndexJournalStatus {
            enabled: true,
            entry_count: 1,
            resident_bytes: 128,
            max_entries: 200_000,
            max_bytes: 32 * 1024 * 1024,
            oldest_seq: 11,
            newest_seq: 11,
        };

        loop {
            let req = loop {
                if let Some((consumed, req)) = try_decode_frame::<ClientRequest>(&buf).unwrap() {
                    buf.drain(0..consumed);
                    break Some(req);
                }
                let n = server.read(&mut tmp).await.unwrap();
                if n == 0 {
                    break None;
                }
                buf.extend_from_slice(&tmp[..n]);
            };
            let Some(req) = req else {
                break;
            };
            let reply = match req {
                ClientRequest::Hello { .. } => ResponsePayload::HelloAck {
                    server_protocol_version: PROTOCOL_VERSION as u32,
                    caller_is_admin: true,
                },
                ClientRequest::Rescan { volume_id } => {
                    assert_eq!(volume_id, Some(2));
                    ResponsePayload::RescanAck {
                        volume_id,
                        success: true,
                    }
                }
                ClientRequest::GetSources => ResponsePayload::SourcesResult {
                    sources: vec![sample_source.clone()],
                },
                ClientRequest::AddFolderSource { path } => {
                    assert_eq!(path, r"D:\Work");
                    ResponsePayload::SourcesResult {
                        sources: vec![sample_source.clone()],
                    }
                }
                ClientRequest::RemoveFolderSource { path } => {
                    assert_eq!(path, r"D:\Work");
                    ResponsePayload::SourcesResult { sources: vec![] }
                }
                ClientRequest::RescanSource { source_id } => {
                    assert_eq!(source_id, SourceId(1_000));
                    ResponsePayload::RescanSourceAck {
                        source_id,
                        success: true,
                    }
                }
                ClientRequest::GetPropertyIndexStatus => ResponsePayload::PropertyIndexStatus {
                    status: PropertyIndexStatus::default(),
                },
                ClientRequest::SetPropertyIndexEnabled { enabled } => {
                    assert!(enabled);
                    ResponsePayload::PropertyIndexStatus {
                        status: sample_prop_status.clone(),
                    }
                }
                ClientRequest::GetIndexJournal { after_seq, limit } => {
                    assert_eq!((after_seq, limit), (10, 50));
                    ResponsePayload::IndexJournalResult {
                        status: sample_journal_status.clone(),
                        entries: vec![IndexJournalEntry {
                            seq: 11,
                            timestamp_ts: 1_700_000_005,
                            source_id: SourceId(1_000),
                            frn: 7,
                            kind: JournalChangeKind::Created,
                            path: r"D:\Work\a.txt".to_string(),
                            old_path: None,
                        }],
                    }
                }
                ClientRequest::SetIndexJournalEnabled { enabled } => {
                    assert!(!enabled);
                    ResponsePayload::IndexJournalStatus {
                        status: IndexJournalStatus {
                            enabled: false,
                            ..sample_journal_status.clone()
                        },
                    }
                }
                other => panic!("unexpected request: {other:?}"),
            };
            let frame = encode_frame(&Envelope {
                volumes: Vec::new(),
                payload: reply,
            })
            .unwrap();
            server.write_all(&frame).await.unwrap();
            server.flush().await.unwrap();
        }

        let (r1, r2, r3, r4, r5, r6, r7, r8, r9) =
            client_fut.await.unwrap().expect("platform calls succeed");
        assert!(matches!(
            r1.payload,
            ResponsePayload::RescanAck {
                volume_id: Some(2),
                success: true
            }
        ));
        assert!(matches!(
            r2.payload,
            ResponsePayload::SourcesResult { ref sources } if sources.len() == 1
        ));
        assert!(matches!(
            r3.payload,
            ResponsePayload::SourcesResult { ref sources } if sources.len() == 1
        ));
        assert!(matches!(
            r4.payload,
            ResponsePayload::SourcesResult { ref sources } if sources.is_empty()
        ));
        assert!(matches!(
            r5.payload,
            ResponsePayload::RescanSourceAck {
                source_id: SourceId(1_000),
                success: true
            }
        ));
        assert!(matches!(
            r6.payload,
            ResponsePayload::PropertyIndexStatus { ref status } if !status.enabled
        ));
        assert!(matches!(
            r7.payload,
            ResponsePayload::PropertyIndexStatus { ref status } if status.enabled
        ));
        assert!(matches!(
            r8.payload,
            ResponsePayload::IndexJournalResult { ref entries, .. } if entries.len() == 1
        ));
        assert!(matches!(
            r9.payload,
            ResponsePayload::IndexJournalStatus { ref status } if !status.enabled
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn wait_for_index_change_extends_io_deadline_past_base_timeout() {
        let pipe = format!(
            r"\\.\pipe\cairn-client-test-wait-index-change-{}",
            std::process::id()
        );
        let server_pipe = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&pipe)
            .unwrap();

        let pipe_name = pipe.clone();
        let client_fut = tokio::spawn(async move {
            let session = crate::ServiceSession::for_pipe(pipe_name)
                .with_io_timeout(Duration::from_millis(120));
            let mut client = session.connect_dedicated().await?;
            client
                .wait_for_index_change(
                    IndexCursor {
                        epoch: 3,
                        revision: 7,
                    },
                    500,
                )
                .await
        });

        server_pipe.connect().await.unwrap();
        let mut server = server_pipe;
        let mut read_buf = Vec::new();
        let mut chunk = [0u8; 4096];

        for expected in 0..2 {
            let req: ClientRequest = loop {
                if let Some((consumed, req)) = try_decode_frame(&read_buf).unwrap() {
                    read_buf.drain(0..consumed);
                    break req;
                }
                let n = server.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                read_buf.extend_from_slice(&chunk[..n]);
            };
            let reply = match (expected, req) {
                (0, ClientRequest::Hello { .. }) => ResponsePayload::HelloAck {
                    server_protocol_version: PROTOCOL_VERSION as u32,
                    caller_is_admin: false,
                },
                (1, ClientRequest::WaitForIndexChange { since, timeout_ms }) => {
                    assert_eq!(
                        since,
                        IndexCursor {
                            epoch: 3,
                            revision: 7,
                        }
                    );
                    assert_eq!(timeout_ms, 500);
                    tokio::time::sleep(Duration::from_millis(220)).await;
                    ResponsePayload::IndexRevision {
                        cursor: IndexCursor {
                            epoch: 3,
                            revision: 8,
                        },
                    }
                }
                other => panic!("unexpected request: {other:?}"),
            };
            let frame = encode_frame(&Envelope {
                volumes: Vec::new(),
                payload: reply,
            })
            .unwrap();
            server.write_all(&frame).await.unwrap();
            server.flush().await.unwrap();
        }

        let envelope = client_fut
            .await
            .unwrap()
            .expect("long-poll reply after base io_timeout must succeed");
        assert!(matches!(
            envelope.payload,
            ResponsePayload::IndexRevision {
                cursor: IndexCursor {
                    epoch: 3,
                    revision: 8,
                }
            }
        ));
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Named Pipe IPC protocol messages and row formats.

use crate::status::{
    ContentIndexStatus, IndexJournalEntry, IndexJournalStatus, PropertyIndexStatus,
    SourceStatusSummary, VolumeStatusSummary,
};
pub use cairn_core::property_store::{PropertyKind, RecordPropertyData, SourceId};
pub use cairn_core::query::QueryDegradedReason;
pub use cairn_core::sort::{SortColumn, SortDirection, SortKey, SortSpec};
pub use cairn_core::syntax::QueryDefaults;
use serde::{Deserialize, Serialize};

/// Wire-compatible protocol version carried in every frame header and the `Hello` handshake.
///
/// Increment only when the frame payload layout or message semantics change. It is deliberately
/// independent of the product version so a product release that does not touch the wire protocol
/// keeps the same compatibility boundary.
pub const PROTOCOL_VERSION: u16 = 3;

/// Maximum server-side wait duration honored by [`ClientRequest::WaitForIndexChange`].
/// Requests asking for a longer timeout are clamped to this bound.
pub const MAX_WAIT_FOR_INDEX_CHANGE_MS: u32 = 25_000;

/// Engine-instance scoped cursor returned by query and change-watch replies.
///
/// Each service engine instance generates a random nonzero `epoch` from OS entropy and advances a
/// nonzero `revision` on every committed index mutation (wrapping `u64::MAX -> 1`, never `0`).
/// Clients must compare cursors for full equality rather than ordering across epochs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IndexCursor {
    pub epoch: u64,
    pub revision: u64,
}

impl IndexCursor {
    pub const ZERO: Self = Self {
        epoch: 0,
        revision: 0,
    };
}

pub const PIPE_NAME: &str = r"\\.\pipe\Cairn.Service";

/// Machine-readable `ResponsePayload::Error` codes. Text stays in English and technical:
/// localizing it is the presentation layer's responsibility.
pub const ERROR_CODE_PROTOCOL_VERSION_MISMATCH: u32 = 409;
/// The caller identity could not be derived from the OS access token, or the request is refused by
/// policy (an unauthenticated caller, or a non-administrator changing `admin_only_query`).
pub const ERROR_CODE_UNAUTHORIZED: u32 = 403;
/// `admin_only_query` is enabled and the caller is not an administrator.
pub const ERROR_CODE_ADMIN_ONLY_QUERY: u32 = 401;
/// A request arrived before the `Hello` negotiation, so no version has been agreed on yet.
pub const ERROR_CODE_HANDSHAKE_REQUIRED: u32 = 400;
/// The requested query session does not exist or has expired (e.g. invalidation, reload, or compaction).
pub const ERROR_CODE_SESSION_EXPIRED: u32 = 410;
/// The query carries more content terms than one evaluation may resolve
/// (`cairn_core::syntax::MAX_CONTENT_TERMS`); the request is refused before evaluation.
pub const ERROR_CODE_QUERY_TOO_COMPLEX: u32 = 416;
/// The request parameters are invalid or refer to an unknown source.
pub const ERROR_CODE_INVALID_REQUEST: u32 = 417;
/// A `SetConfig` arrived with an `expected_revision` that is no longer the service's current
/// configuration revision: another writer changed the configuration after the caller read it, so
/// applying the submission would silently overwrite that change. The caller must re-read the
/// configuration and resubmit against the fresh revision. `409` already means protocol version
/// mismatch, so the stale-revision precondition carries its own code.
pub const ERROR_CODE_CONFIG_REVISION_CONFLICT: u32 = 412;
/// All concurrent `WaitForIndexChange` slots are occupied; the caller should close the watch
/// connection and retry after backoff so short-request client capacity stays reserved.
pub const ERROR_CODE_TOO_MANY_WATCHERS: u32 = 429;
pub const ERROR_CODE_INTERNAL_ERROR: u32 = 500;

/// Formats the `SetConfig` revision-conflict error message returned with
/// [`ERROR_CODE_CONFIG_REVISION_CONFLICT`].
pub fn config_revision_conflict_message(expected_revision: u64, current_revision: u64) -> String {
    format!(
        "service configuration changed since it was read (expected revision {expected_revision}, current revision {current_revision}); re-read the configuration and resubmit"
    )
}

/// Formats the error message returned when `RemoveFolderSource` names an unconfigured folder.
pub fn folder_source_not_configured_message(path: &str) -> String {
    format!("folder source is not configured: {path}")
}

/// Upper bound on multi-key sort clauses accepted from a client.
pub const MAX_SORT_KEYS: usize = 8;

/// Requests accepted from a pipe client.
///
/// `client_protocol_version` is a self-reported compatibility value used only for negotiation;
/// `pid` is diagnostic. The service derives the real caller identity from the pipe client token
/// and enforces authorization server-side.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientRequest {
    Hello {
        client_protocol_version: u32,
        pid: u32,
    },
    /// The query text plus the UI match toggles as structured defaults. The toggles are not
    /// spliced into `raw_query`: they are query-wide, so `parse_query_with` applies them to
    /// every search item and an item that writes its own modifier still wins. `source_scope`
    /// restricts the evaluation to one indexed source; `None` searches every indexed source.
    Query {
        query_id: u64,
        raw_query: String,
        defaults: QueryDefaults,
        sort_spec: SortSpec,
        first_page_limit: usize,
        source_scope: Option<SourceId>,
    },
    Cancel {
        query_id: u64,
    },
    GetRows {
        session_id: u64,
        offset: usize,
        limit: usize,
    },
    /// Reads the current state of every volume the service indexes. The reply carries the state
    /// in the envelope's volume list; the payload only acknowledges that the read happened.
    GetStatus,
    Rescan {
        volume_id: Option<u16>,
    },
    GetConfig,
    SetConfig {
        config_toml: String,
        /// The configuration revision the caller based `config_toml` on, as returned by
        /// `ConfigResult`. The service applies the document only while it is still current.
        expected_revision: u64,
    },
    ReloadConfig,
    GetContentIndexStatus,
    CancelContentIndex,
    ClearContentIndex,
    /// Returns every indexed source (NTFS volumes and folder sources).
    GetSources,
    AddFolderSource {
        path: String,
    },
    RemoveFolderSource {
        path: String,
    },
    RescanSource {
        source_id: SourceId,
    },
    GetPropertyIndexStatus,
    /// Enables or disables optional extended-property indexing and persists the setting.
    SetPropertyIndexEnabled {
        enabled: bool,
    },
    /// Queries bounded read-only index journal entries after `after_seq`.
    GetIndexJournal {
        after_seq: u64,
        limit: usize,
    },
    SetIndexJournalEnabled {
        enabled: bool,
    },
    /// Waits until the service's [`IndexCursor`] differs from `since`, or until `timeout_ms`
    /// (clamped to [`MAX_WAIT_FOR_INDEX_CHANGE_MS`]) elapses, then returns the current cursor and
    /// volume status summaries. Passing [`IndexCursor::ZERO`] returns immediately with the live
    /// cursor.
    WaitForIndexChange {
        since: IndexCursor,
        timeout_ms: u32,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Envelope<T> {
    pub volumes: Vec<VolumeStatusSummary>,
    pub payload: T,
}

/// Responses accepted from the pipe.
///
/// postcard writes a variant as its position in the enum, so those positions are the published
/// wire contract rather than an implementation detail. The service answers a peer that speaks
/// another protocol version with the rejection, using its own payload layout; that peer has to be
/// able to read it, or a service that needs updating is indistinguishable from a broken one
/// A new payload is therefore appended at the end and never inserted in the middle.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ResponsePayload {
    HelloAck {
        server_protocol_version: u32,
        /// Whether the *caller* is an administrator or SYSTEM, as derived by the service from the
        /// pipe client's access token. It is not a claim the client can make.
        caller_is_admin: bool,
    },
    QueryResult {
        query_id: u64,
        session_id: u64,
        total_matches: usize,
        /// Space the matched set describes, counted once at its highest hit point: a matched
        /// directory contributes its recursive size, and matches under a matched ancestor add
        /// nothing.
        total_bytes: u64,
        first_page: Vec<FileRowData>,
        applied_sort: SortSpec,
        degraded: Option<QueryDegradedReason>,
        /// Lower-bound index cursor captured before evaluating this query.
        index_cursor: IndexCursor,
    },
    RowsResult {
        session_id: u64,
        offset: usize,
        rows: Vec<FileRowData>,
    },
    /// The acknowledgement of a status read. The state itself rides in the envelope's volume
    /// list, so the payload carries nothing else.
    StatusAck,
    RescanAck {
        volume_id: Option<u16>,
        success: bool,
    },
    ConfigResult {
        config_toml: String,
        /// The service's current configuration revision. It advances on every applied
        /// configuration change and is the value a `SetConfig` must echo back as
        /// `expected_revision`.
        revision: u64,
    },
    SetConfigAck {
        success: bool,
        message: String,
    },
    ReloadConfigAck {
        success: bool,
        message: String,
    },
    ContentIndexStatus {
        status: ContentIndexStatus,
    },
    CancelContentIndexAck {
        success: bool,
    },
    ClearContentIndexAck {
        success: bool,
    },
    /// A retired directory-tree response. The empty payload keeps `Error` at its published
    /// slot so a peer of another protocol version can still read the rejection.
    RetiredTree,
    Error {
        code: u32,
        message: String,
    },
    CancelAck,
    SourcesResult {
        sources: Vec<SourceStatusSummary>,
    },
    RescanSourceAck {
        source_id: SourceId,
        success: bool,
    },
    PropertyIndexStatus {
        status: PropertyIndexStatus,
    },
    IndexJournalResult {
        status: IndexJournalStatus,
        entries: Vec<IndexJournalEntry>,
    },
    IndexJournalStatus {
        status: IndexJournalStatus,
    },
    /// Current epoch-qualified index cursor returned by `WaitForIndexChange`.
    IndexRevision {
        cursor: IndexCursor,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct FileRowData {
    pub frn: u64,
    pub name: String,
    pub path: String,
    pub size: u64,
    pub modified_ts: i64,
    pub created_ts: i64,
    pub is_dir: bool,
    pub flags: u16,
    pub name_highlights: Vec<(usize, usize)>,
    pub path_highlights: Vec<(usize, usize)>,
    pub snippets: Vec<String>,
    pub properties: Option<RecordPropertyData>,
    #[serde(default)]
    pub source_id: SourceId,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{HEADER_SIZE, encode_frame};

    const PUBLISHED_RESPONSE_SLOTS: [(&str, u8); 20] = [
        ("hello_ack", 0),
        ("query_result", 1),
        ("rows_result", 2),
        ("status_ack", 3),
        ("rescan_ack", 4),
        ("config_result", 5),
        ("set_config_ack", 6),
        ("reload_config_ack", 7),
        ("content_index_status", 8),
        ("cancel_content_index_ack", 9),
        ("clear_content_index_ack", 10),
        ("retired_tree", 11),
        ("error", 12),
        ("cancel_ack", 13),
        ("sources_result", 14),
        ("rescan_source_ack", 15),
        ("property_index_status", 16),
        ("index_journal_result", 17),
        ("index_journal_status", 18),
        ("index_revision", 19),
    ];

    const PUBLISHED_REQUEST_SLOTS: [(&str, u8); 21] = [
        ("hello", 0),
        ("query", 1),
        ("cancel", 2),
        ("get_rows", 3),
        ("get_status", 4),
        ("rescan", 5),
        ("get_config", 6),
        ("set_config", 7),
        ("reload_config", 8),
        ("get_content_index_status", 9),
        ("cancel_content_index", 10),
        ("clear_content_index", 11),
        ("get_sources", 12),
        ("add_folder_source", 13),
        ("remove_folder_source", 14),
        ("rescan_source", 15),
        ("get_property_index_status", 16),
        ("set_property_index_enabled", 17),
        ("get_index_journal", 18),
        ("set_index_journal_enabled", 19),
        ("wait_for_index_change", 20),
    ];

    fn published_responses() -> Vec<(&'static str, ResponsePayload)> {
        vec![
            (
                "hello_ack",
                ResponsePayload::HelloAck {
                    server_protocol_version: PROTOCOL_VERSION as u32,
                    caller_is_admin: false,
                },
            ),
            (
                "query_result",
                ResponsePayload::QueryResult {
                    query_id: 1,
                    session_id: 2,
                    total_matches: 0,
                    total_bytes: 0,
                    first_page: Vec::new(),
                    applied_sort: SortSpec::default(),
                    degraded: None,
                    index_cursor: IndexCursor::ZERO,
                },
            ),
            (
                "rows_result",
                ResponsePayload::RowsResult {
                    session_id: 1,
                    offset: 0,
                    rows: Vec::new(),
                },
            ),
            ("status_ack", ResponsePayload::StatusAck),
            (
                "rescan_ack",
                ResponsePayload::RescanAck {
                    volume_id: None,
                    success: true,
                },
            ),
            (
                "config_result",
                ResponsePayload::ConfigResult {
                    config_toml: String::new(),
                    revision: 0,
                },
            ),
            (
                "set_config_ack",
                ResponsePayload::SetConfigAck {
                    success: true,
                    message: String::new(),
                },
            ),
            (
                "reload_config_ack",
                ResponsePayload::ReloadConfigAck {
                    success: true,
                    message: String::new(),
                },
            ),
            (
                "content_index_status",
                ResponsePayload::ContentIndexStatus {
                    status: ContentIndexStatus::default(),
                },
            ),
            (
                "cancel_content_index_ack",
                ResponsePayload::CancelContentIndexAck { success: true },
            ),
            (
                "clear_content_index_ack",
                ResponsePayload::ClearContentIndexAck { success: true },
            ),
            ("retired_tree", ResponsePayload::RetiredTree),
            (
                "error",
                ResponsePayload::Error {
                    code: ERROR_CODE_PROTOCOL_VERSION_MISMATCH,
                    message: String::new(),
                },
            ),
            ("cancel_ack", ResponsePayload::CancelAck),
            (
                "sources_result",
                ResponsePayload::SourcesResult {
                    sources: Vec::new(),
                },
            ),
            (
                "rescan_source_ack",
                ResponsePayload::RescanSourceAck {
                    source_id: SourceId(0),
                    success: true,
                },
            ),
            (
                "property_index_status",
                ResponsePayload::PropertyIndexStatus {
                    status: PropertyIndexStatus::default(),
                },
            ),
            (
                "index_journal_result",
                ResponsePayload::IndexJournalResult {
                    status: IndexJournalStatus::default(),
                    entries: Vec::new(),
                },
            ),
            (
                "index_journal_status",
                ResponsePayload::IndexJournalStatus {
                    status: IndexJournalStatus::default(),
                },
            ),
            (
                "index_revision",
                ResponsePayload::IndexRevision {
                    cursor: IndexCursor {
                        epoch: 1,
                        revision: 1,
                    },
                },
            ),
        ]
    }

    fn published_requests() -> Vec<(&'static str, ClientRequest)> {
        vec![
            (
                "hello",
                ClientRequest::Hello {
                    client_protocol_version: PROTOCOL_VERSION as u32,
                    pid: 1,
                },
            ),
            (
                "query",
                ClientRequest::Query {
                    query_id: 1,
                    raw_query: String::new(),
                    defaults: QueryDefaults::default(),
                    sort_spec: SortSpec::single(SortColumn::Name, SortDirection::Ascending),
                    first_page_limit: 0,
                    source_scope: None,
                },
            ),
            ("cancel", ClientRequest::Cancel { query_id: 1 }),
            (
                "get_rows",
                ClientRequest::GetRows {
                    session_id: 1,
                    offset: 0,
                    limit: 0,
                },
            ),
            ("get_status", ClientRequest::GetStatus),
            ("rescan", ClientRequest::Rescan { volume_id: None }),
            ("get_config", ClientRequest::GetConfig),
            (
                "set_config",
                ClientRequest::SetConfig {
                    config_toml: String::new(),
                    expected_revision: 0,
                },
            ),
            ("reload_config", ClientRequest::ReloadConfig),
            (
                "get_content_index_status",
                ClientRequest::GetContentIndexStatus,
            ),
            ("cancel_content_index", ClientRequest::CancelContentIndex),
            ("clear_content_index", ClientRequest::ClearContentIndex),
            ("get_sources", ClientRequest::GetSources),
            (
                "add_folder_source",
                ClientRequest::AddFolderSource {
                    path: String::new(),
                },
            ),
            (
                "remove_folder_source",
                ClientRequest::RemoveFolderSource {
                    path: String::new(),
                },
            ),
            (
                "rescan_source",
                ClientRequest::RescanSource {
                    source_id: SourceId(0),
                },
            ),
            (
                "get_property_index_status",
                ClientRequest::GetPropertyIndexStatus,
            ),
            (
                "set_property_index_enabled",
                ClientRequest::SetPropertyIndexEnabled { enabled: false },
            ),
            (
                "get_index_journal",
                ClientRequest::GetIndexJournal {
                    after_seq: 0,
                    limit: 0,
                },
            ),
            (
                "set_index_journal_enabled",
                ClientRequest::SetIndexJournalEnabled { enabled: false },
            ),
            (
                "wait_for_index_change",
                ClientRequest::WaitForIndexChange {
                    since: IndexCursor::ZERO,
                    timeout_ms: 0,
                },
            ),
        ]
    }

    fn wire_slot<T: Serialize>(payload: &T) -> u8 {
        let frame = encode_frame(payload).expect("encode");
        frame[HEADER_SIZE]
    }

    #[test]
    fn every_published_response_keeps_the_wire_slot_it_was_published_with() {
        let responses = published_responses();
        assert_eq!(
            responses.len(),
            PUBLISHED_RESPONSE_SLOTS.len(),
            "every published slot needs a payload that occupies it"
        );
        for ((name, payload), (slot_name, slot)) in
            responses.iter().zip(PUBLISHED_RESPONSE_SLOTS.iter())
        {
            assert_eq!(
                name, slot_name,
                "the published order must not be reshuffled"
            );
            assert_eq!(
                wire_slot(payload),
                *slot,
                "{name} moved off its published wire slot"
            );
        }
    }

    #[test]
    fn every_published_request_keeps_the_wire_slot_it_was_published_with() {
        let requests = published_requests();
        assert_eq!(
            requests.len(),
            PUBLISHED_REQUEST_SLOTS.len(),
            "every published slot needs a request that occupies it"
        );
        for ((name, request), (slot_name, slot)) in
            requests.iter().zip(PUBLISHED_REQUEST_SLOTS.iter())
        {
            assert_eq!(
                name, slot_name,
                "the published order must not be reshuffled"
            );
            assert_eq!(
                wire_slot(request),
                *slot,
                "{name} moved off its published wire slot"
            );
        }
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

//! `cairn-protocol`: IPC protocol definitions, length-prefixed framing codec,
//! and volume status models for Cairn Named Pipe communication.

pub mod codec;
#[cfg(feature = "framed")]
pub mod framed;
pub mod message;
pub mod product;
pub mod status;
pub mod worker_cli;
pub mod worker_exit;

pub mod identity {
    include!("../../cairn-shared/identity.rs");
}

pub use identity::{SERVICE_NAME, encode_lower_hex};

pub use codec::{
    CodecError, encode_frame, encode_frame_into, encode_frame_with_version, peek_frame_header,
    try_decode_frame,
};
#[cfg(feature = "framed")]
pub use framed::{BASE_IO_TIMEOUT, FramedPipeStream};
pub use message::{
    ClientRequest, ERROR_CODE_ADMIN_ONLY_QUERY, ERROR_CODE_CONFIG_REVISION_CONFLICT,
    ERROR_CODE_HANDSHAKE_REQUIRED, ERROR_CODE_INTERNAL_ERROR, ERROR_CODE_INVALID_REQUEST,
    ERROR_CODE_PROTOCOL_VERSION_MISMATCH, ERROR_CODE_QUERY_TOO_COMPLEX, ERROR_CODE_SESSION_EXPIRED,
    ERROR_CODE_UNAUTHORIZED, Envelope, FileRowData, MAX_SORT_KEYS, PIPE_NAME, PROTOCOL_VERSION,
    PropertyKind, QueryDefaults, QueryDegradedReason, RecordPropertyData, ResponsePayload,
    SortColumn, SortDirection, SortKey, SortSpec, SourceId,
};
pub use status::{
    ContentIndexState, ContentIndexStatus, ContentIndexTask, IndexJournalEntry, IndexJournalStatus,
    JournalChangeKind, PropertyExtractFailure, PropertyExtractFailureKind, PropertyExtractResult,
    PropertyExtractTask, PropertyExtraction, PropertyIndexStatus, SourceKind, SourceStatusSummary,
    VolumeState, VolumeStatusSummary, WorkerBatchSummary,
};

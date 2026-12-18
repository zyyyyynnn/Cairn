// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Volume state and worker status definitions.
//!
//! These are transport-neutral, machine-readable state models only. Rendering a state into
//! user-facing text (and choosing its language) is the presentation layer's job,
//! never the protocol's.

use cairn_core::property_store::{RecordPropertyData, SourceId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct VolumeStatusSummary {
    pub drive_letter: char,
    pub volume_guid: String,
    pub status: VolumeState,
    pub indexed_count: u64,
    pub usn_enabled: bool,
}

/// Per-volume state machine.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum VolumeState {
    /// Index is consistent with the change journal.
    Synced,
    /// Cached index loaded, change journal backlog still being applied.
    /// Carries a best-effort completion percentage (0..=100).
    CatchingUp(u8),
    /// Index is being rebuilt from the master file table.
    Rebuilding,
    /// Volume is not available for reading; the retained data is of unknown freshness.
    Offline,
    /// Change journal unavailable; index served from periodic snapshots.
    SnapshotMode,
}

impl VolumeState {
    /// Stable machine-readable key, safe to use as a localization lookup suffix and on the wire.
    pub fn state_key(&self) -> &'static str {
        match self {
            VolumeState::Synced => "synced",
            VolumeState::CatchingUp(_) => "catching_up",
            VolumeState::Rebuilding => "rebuilding",
            VolumeState::Offline => "offline",
            VolumeState::SnapshotMode => "snapshot_mode",
        }
    }

    pub fn is_synced(&self) -> bool {
        matches!(self, VolumeState::Synced)
    }

    /// `true` when results from this volume must be annotated as possibly out of date.
    /// Only `Synced` is exempt.
    pub fn is_stale(&self) -> bool {
        !self.is_synced()
    }

    /// Completion percentage while catching up; `None` for every other state.
    pub fn progress_percent(&self) -> Option<u8> {
        match self {
            VolumeState::CatchingUp(percent) => Some(*percent),
            _ => None,
        }
    }
}

/// Lifecycle of the optional full-text content index. The phase is authoritative for whether a
/// `content:` query may run; a disabled, backfilling or failed index must never look like a query
/// that simply found nothing.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ContentIndexState {
    Disabled,
    Backfilling { processed: u64, total: u64 },
    Ready,
    Error(String),
}

impl ContentIndexState {
    pub fn state_key(&self) -> &'static str {
        match self {
            ContentIndexState::Disabled => "disabled",
            ContentIndexState::Backfilling { .. } => "backfilling",
            ContentIndexState::Ready => "ready",
            ContentIndexState::Error(_) => "error",
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(self, ContentIndexState::Ready)
    }
}

/// What the index page and the query path read. `indexed_documents` and `index_bytes` describe the
/// last committed index, not the in-flight batch.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContentIndexStatus {
    pub state: ContentIndexState,
    pub indexed_documents: u64,
    pub index_bytes: u64,
    /// Unix seconds of the last successful commit; zero before the first one.
    pub last_updated_ts: i64,
}

impl Default for ContentIndexStatus {
    fn default() -> Self {
        Self {
            state: ContentIndexState::Disabled,
            indexed_documents: 0,
            index_bytes: 0,
            last_updated_ts: 0,
        }
    }
}

/// One file handed to `CairnWorker.exe`. The service owns discovery and MFT metadata; the worker
/// owns extraction and Tantivy writes, so a malformed document cannot take down the `LocalSystem`
/// process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentIndexTask {
    pub volume_id: u64,
    pub frn: u64,
    pub size: u64,
    pub modified_ts: i64,
    pub path: String,
}

/// The JSON object `CairnWorker.exe` writes to stdout after applying a content batch: files it
/// extracted and indexed, and files it skipped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerBatchSummary {
    pub processed: u64,
    pub failed: u64,
}

impl WorkerBatchSummary {
    /// `true` when the worker skipped at least one task; the batch as a whole still succeeded.
    pub fn is_partial(&self) -> bool {
        self.failed > 0
    }
}

/// One file handed to `CairnWorker.exe` for extended property extraction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropertyExtractTask {
    pub source_id: SourceId,
    pub record_key: u64,
    pub modified_ts: i64,
    pub path: String,
}

/// Outcome of reading one file for extended properties.
///
/// The internal `outcome` tag and the snake-case variant names belong to the JSON stdio channel
/// between the service and `CairnWorker.exe`. Postcard frames carry no field or variant names, so
/// this type must stay out of them; its wire shape is pinned by the stdio assertions below.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PropertyExtraction {
    /// The in-repo parsers produced properties.
    Found { properties: RecordPropertyData },
    /// The file was readable and produced no properties, or its container failed structural checks.
    NoProperties,
    /// The file could not be opened or read, so previously indexed properties remain unknown.
    Failed { error: PropertyExtractFailure },
}

/// Extracted extended properties returned by `CairnWorker.exe` for one task.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropertyExtractResult {
    pub source_id: SourceId,
    pub record_key: u64,
    pub modified_ts: i64,
    pub extraction: PropertyExtraction,
}

/// Why `CairnWorker.exe` could not read a file for extended-property extraction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropertyExtractFailure {
    pub kind: PropertyExtractFailureKind,
    pub message: String,
}

impl PropertyExtractFailure {
    pub fn new(kind: PropertyExtractFailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropertyExtractFailureKind {
    /// Opening the file was refused by its permissions.
    AccessDenied,
    /// The path resolved to a reparse point or to a file other than the indexed one.
    UnsafePath,
    /// Any other read failure: sharing violation, truncated read, device error.
    Io,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceKind {
    NtfsVolume,
    Folder,
}

impl SourceKind {
    pub const fn key(&self) -> &'static str {
        match self {
            SourceKind::NtfsVolume => "ntfs_volume",
            SourceKind::Folder => "folder",
        }
    }
}

/// Transport-neutral status summary for any indexed source (`NtfsVolume` or `Folder`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceStatusSummary {
    pub source_id: SourceId,
    pub kind: SourceKind,
    pub root_path: String,
    pub volume_guid: String,
    pub status: VolumeState,
    pub indexed_count: u64,
    pub live_watch_enabled: bool,
}

/// Status of the optional extended-property side-table index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropertyIndexStatus {
    pub state: ContentIndexState,
    pub enabled: bool,
    pub indexed_records: u64,
    pub side_table_bytes: usize,
    pub last_updated_ts: i64,
}

impl Default for PropertyIndexStatus {
    fn default() -> Self {
        Self {
            state: ContentIndexState::Disabled,
            enabled: false,
            indexed_records: 0,
            side_table_bytes: 0,
            last_updated_ts: 0,
        }
    }
}

/// Event kinds recorded by the bounded read-only index journal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum JournalChangeKind {
    Created,
    Deleted,
    Renamed,
    Modified,
    AttributeChanged,
    OverflowRescan,
}

impl JournalChangeKind {
    pub const fn key(&self) -> &'static str {
        match self {
            JournalChangeKind::Created => "created",
            JournalChangeKind::Deleted => "deleted",
            JournalChangeKind::Renamed => "renamed",
            JournalChangeKind::Modified => "modified",
            JournalChangeKind::AttributeChanged => "attribute_changed",
            JournalChangeKind::OverflowRescan => "overflow_rescan",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexJournalEntry {
    pub seq: u64,
    pub timestamp_ts: i64,
    pub source_id: SourceId,
    pub frn: u64,
    pub kind: JournalChangeKind,
    pub path: String,
    pub old_path: Option<String>,
}

pub const INDEX_JOURNAL_MAX_ENTRIES: usize = 200_000;
pub const INDEX_JOURNAL_MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexJournalStatus {
    pub enabled: bool,
    pub entry_count: usize,
    pub resident_bytes: usize,
    pub max_entries: usize,
    pub max_bytes: usize,
    pub oldest_seq: u64,
    pub newest_seq: u64,
}

#[cfg(test)]
mod tests {
    use super::{
        PropertyExtractFailure, PropertyExtractFailureKind, PropertyExtractResult,
        PropertyExtractTask, PropertyExtraction, SourceId, VolumeState, WorkerBatchSummary,
    };
    use cairn_core::property_store::RecordPropertyData;

    #[test]
    fn worker_batch_summary_keeps_the_worker_stdout_wire_shape() {
        let summary = WorkerBatchSummary {
            processed: 3,
            failed: 1,
        };
        let json = serde_json::to_string(&summary).expect("serialize");
        assert_eq!(json, r#"{"processed":3,"failed":1}"#);
        assert!(summary.is_partial());
        assert!(!WorkerBatchSummary::default().is_partial());
    }

    #[test]
    fn property_extract_result_serializes_its_explicit_outcome() {
        let result = PropertyExtractResult {
            source_id: SourceId(1),
            record_key: 2,
            modified_ts: 3,
            extraction: PropertyExtraction::NoProperties,
        };
        let json = serde_json::to_string(&result).expect("serialize");
        assert_eq!(
            json,
            r#"{"source_id":1,"record_key":2,"modified_ts":3,"extraction":{"outcome":"no_properties"}}"#
        );
        let decoded: PropertyExtractResult = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, result);

        let found = PropertyExtraction::Found {
            properties: RecordPropertyData {
                length_ms: Some(5),
                author: Some("Cairn".to_string()),
                tags: None,
                dimensions: Some((320, 240)),
                framerate_mfps: None,
            },
        };
        assert_eq!(
            serde_json::to_string(&found).expect("serialize"),
            r#"{"outcome":"found","properties":{"length_ms":5,"author":"Cairn","tags":null,"dimensions":[320,240],"framerate_mfps":null}}"#
        );

        let failed = PropertyExtraction::Failed {
            error: PropertyExtractFailure::new(
                PropertyExtractFailureKind::AccessDenied,
                "access is denied",
            ),
        };
        assert_eq!(
            serde_json::to_string(&failed).expect("serialize"),
            r#"{"outcome":"failed","error":{"kind":"access_denied","message":"access is denied"}}"#
        );
        assert_eq!(
            serde_json::from_str::<PropertyExtraction>(
                &serde_json::to_string(&failed).expect("serialize")
            )
            .expect("deserialize"),
            failed
        );

        let task = PropertyExtractTask {
            source_id: SourceId(1),
            record_key: 2,
            modified_ts: 3,
            path: r"C:\clip.mp4".to_string(),
        };
        let decoded: PropertyExtractTask =
            serde_json::from_str(&serde_json::to_string(&task).expect("serialize"))
                .expect("deserialize");
        assert_eq!(decoded, task);
    }

    #[test]
    fn volume_state_keys_are_unique_and_stable() {
        let states = [
            (VolumeState::Synced, "synced"),
            (VolumeState::CatchingUp(42), "catching_up"),
            (VolumeState::Rebuilding, "rebuilding"),
            (VolumeState::Offline, "offline"),
            (VolumeState::SnapshotMode, "snapshot_mode"),
        ];

        let mut keys: Vec<&str> = Vec::new();
        for (state, expected) in states {
            assert_eq!(state.state_key(), expected);
            assert_eq!(
                state.progress_percent(),
                (expected == "catching_up").then_some(42)
            );
            keys.push(state.state_key());
        }
        keys.sort();
        let before = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), before, "each state must map to a distinct key");
    }

    #[test]
    fn only_synced_state_carries_no_staleness_annotation() {
        assert!(!VolumeState::Synced.is_stale());
        assert!(VolumeState::is_synced(&VolumeState::Synced));
        for state in [
            VolumeState::CatchingUp(0),
            VolumeState::Rebuilding,
            VolumeState::Offline,
            VolumeState::SnapshotMode,
        ] {
            assert!(
                state.is_stale(),
                "{state:?} must be annotated as possibly stale"
            );
        }
    }
}

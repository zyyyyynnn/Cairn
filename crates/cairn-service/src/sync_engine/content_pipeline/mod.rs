// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Full-text content index pipeline (CNT-01, CNT-04, CNT-05, CNT-06, CNT-07).
//!
//! The service owns MFT discovery and decides which files are eligible. Extraction and Tantivy
//! writes happen in `CairnWorker.exe`; this module builds batches, drives the worker and
//! publishes a state machine the GUI can show. The one in-process write is the explicit clear
//! (`clear_index_inline`), used when no content thread exists. The worker is never handed the
//! `LocalSystem` service's address space, so a malformed document cannot take the service down.

use cairn_content::ContentSearcher;
use cairn_core::property_store::{FOLDER_SOURCE_ID_BASE, SourceId};
use cairn_protocol::status::{
    ContentIndexState, ContentIndexStatus, ContentIndexTask, WorkerBatchSummary,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::Condvar;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

mod backfill;
mod status;
mod worker_process;

use self::worker_process::worker_exit_is_transient;

pub(in crate::sync_engine) struct ContentPipeline {
    dir: PathBuf,
    folder_documents: Mutex<FolderDocumentState>,
    seed_write_lock: Mutex<()>,
    searcher: RwLock<Option<Arc<ContentSearcher>>>,
    status: RwLock<ContentIndexStatus>,
    #[cfg(test)]
    status_wait: Mutex<()>,
    #[cfg(test)]
    status_changed: Condvar,
    cancel: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    cancel_lock: Mutex<()>,
    inline_clear_lock: Mutex<()>,
    commands: Mutex<Option<std::sync::mpsc::Sender<ContentCommand>>>,
}

#[derive(Default)]
struct FolderDocumentState {
    registry: HashMap<SourceId, HashSet<u64>>,
    sync: SeedSync,
}

enum SeedSync {
    Clean {
        written_at: Instant,
    },
    Dirty {
        changes: u64,
        last_attempt: Option<Instant>,
        last_written: Option<Instant>,
    },
}

impl Default for SeedSync {
    fn default() -> Self {
        SeedSync::Dirty {
            changes: 0,
            last_attempt: None,
            last_written: None,
        }
    }
}

impl ContentPipeline {
    pub(in crate::sync_engine) fn new(dir: &Path, enabled: bool) -> Self {
        let status = if enabled {
            ContentIndexStatus {
                state: ContentIndexState::Backfilling {
                    processed: 0,
                    total: 0,
                },
                ..Default::default()
            }
        } else {
            ContentIndexStatus {
                state: ContentIndexState::Disabled,
                index_bytes: cairn_content::directory_size_bytes(dir),
                ..Default::default()
            }
        };
        Self {
            dir: dir.to_path_buf(),
            folder_documents: Mutex::new(FolderDocumentState::default()),
            seed_write_lock: Mutex::new(()),
            searcher: RwLock::new(None),
            status: RwLock::new(status),
            #[cfg(test)]
            status_wait: Mutex::new(()),
            #[cfg(test)]
            status_changed: Condvar::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            shutdown: Arc::new(AtomicBool::new(false)),
            cancel_lock: Mutex::new(()),
            inline_clear_lock: Mutex::new(()),
            commands: Mutex::new(None),
        }
    }

    pub(in crate::sync_engine) fn dir(&self) -> &Path {
        &self.dir
    }

    fn cancel_flag(&self) -> &Arc<AtomicBool> {
        &self.cancel
    }

    fn shutdown_flag(&self) -> &Arc<AtomicBool> {
        &self.shutdown
    }

    fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::SeqCst)
    }

    fn folder_source_of(volume_id: u64) -> Option<SourceId> {
        let sid = SourceId(u32::try_from(volume_id).ok()?);
        (sid.0 >= FOLDER_SOURCE_ID_BASE).then_some(sid)
    }

    pub(super) fn note_folder_documents(
        &self,
        tasks: &[ContentIndexTask],
        deletions: &[(u64, u64)],
    ) {
        let mut state = self.folder_documents.lock().unwrap();
        let mut folder_changes = 0u64;
        for task in tasks {
            if let Some(sid) = Self::folder_source_of(task.volume_id)
                && state.registry.entry(sid).or_default().insert(task.frn)
            {
                folder_changes += 1;
            }
        }
        let mut emptied: Vec<SourceId> = Vec::new();
        for &(volume_id, frn) in deletions {
            if let Some(sid) = Self::folder_source_of(volume_id)
                && let Some(frns) = state.registry.get_mut(&sid)
                && frns.remove(&frn)
            {
                folder_changes += 1;
                if frns.is_empty() {
                    emptied.push(sid);
                }
            }
        }
        for sid in emptied {
            state.registry.remove(&sid);
        }
        if folder_changes > 0 {
            state.sync = match state.sync {
                SeedSync::Clean { written_at } => SeedSync::Dirty {
                    changes: folder_changes,
                    last_attempt: None,
                    last_written: Some(written_at),
                },
                SeedSync::Dirty {
                    changes,
                    last_attempt,
                    last_written,
                } => SeedSync::Dirty {
                    changes: changes.saturating_add(folder_changes),
                    last_attempt,
                    last_written,
                },
            };
        }
    }

    pub(super) fn folder_document_snapshot_and_pending(
        &self,
        sids: &[u32],
    ) -> (Vec<(u32, Vec<u64>)>, Option<u64>) {
        let state = self.folder_documents.lock().unwrap();
        let covered = state.registry.keys().all(|sid| sids.contains(&sid.0));
        let captured = covered.then_some(match &state.sync {
            SeedSync::Clean { .. } => 0,
            SeedSync::Dirty { changes, .. } => *changes,
        });
        if !covered {
            return (Vec::new(), None);
        }
        (Self::snapshot_for_state(&state, sids), captured)
    }

    fn snapshot_for_state(state: &FolderDocumentState, sids: &[u32]) -> Vec<(u32, Vec<u64>)> {
        let mut wanted: Vec<u32> = sids.to_vec();
        wanted.sort_unstable();
        wanted.dedup();
        wanted
            .iter()
            .map(|sid| {
                let frns = state
                    .registry
                    .get(&SourceId(*sid))
                    .map(|frns| {
                        let mut sorted: Vec<u64> = frns.iter().copied().collect();
                        sorted.sort_unstable();
                        sorted
                    })
                    .unwrap_or_default();
                (*sid, frns)
            })
            .collect()
    }

    pub(super) fn lock_seed_write(&self) -> std::sync::MutexGuard<'_, ()> {
        self.seed_write_lock.lock().unwrap()
    }

    pub(super) fn note_folder_document_seed_attempt(&self) {
        let mut state = self.folder_documents.lock().unwrap();
        if let SeedSync::Dirty { last_attempt, .. } = &mut state.sync {
            *last_attempt = Some(Instant::now());
        }
    }

    pub(super) fn seed_folder_documents(&self, groups: Vec<(u32, Vec<u64>)>) {
        let mut state = self.folder_documents.lock().unwrap();
        state.registry.clear();
        for (sid_raw, frns) in groups {
            let sid = SourceId(sid_raw);
            if sid.0 >= FOLDER_SOURCE_ID_BASE && !frns.is_empty() {
                state.registry.insert(sid, frns.into_iter().collect());
            }
        }
        state.sync = SeedSync::Clean {
            written_at: Instant::now(),
        };
    }

    pub(super) fn unlive_folder_document_deletions(
        &self,
        present: &HashSet<SourceId>,
        live_by_source: &HashMap<SourceId, HashSet<u64>>,
    ) -> Vec<(u64, u64)> {
        let state = self.folder_documents.lock().unwrap();
        let mut pairs: Vec<(u64, u64)> = Vec::new();
        for (sid, frns) in state.registry.iter() {
            match live_by_source.get(sid) {
                Some(live) => {
                    for frn in frns.difference(live) {
                        pairs.push((u64::from(sid.0), *frn));
                    }
                }
                None => {
                    if present.contains(sid) {
                        continue;
                    }
                    for frn in frns {
                        pairs.push((u64::from(sid.0), *frn));
                    }
                }
            }
        }
        pairs.sort_unstable();
        pairs
    }

    pub(super) fn clear_folder_documents(&self) {
        let mut state = self.folder_documents.lock().unwrap();
        state.registry.clear();
        state.sync = SeedSync::Clean {
            written_at: Instant::now(),
        };
    }

    pub(super) fn folder_document_seed_due(&self, force: bool) -> bool {
        let state = self.folder_documents.lock().unwrap();
        match &state.sync {
            SeedSync::Clean { .. } => false,
            SeedSync::Dirty {
                changes,
                last_attempt,
                last_written,
            } => {
                if *changes == 0 {
                    return false;
                }
                if force {
                    return true;
                }
                if last_attempt
                    .is_some_and(|attempt| attempt.elapsed() < FOLDER_DOCUMENT_SEED_MIN_INTERVAL)
                {
                    return false;
                }
                match last_written {
                    None => true,
                    Some(written) => {
                        written.elapsed() >= FOLDER_DOCUMENT_SEED_MIN_INTERVAL
                            || *changes >= FOLDER_DOCUMENT_SEED_CHANGE_THRESHOLD
                    }
                }
            }
        }
    }

    pub(super) fn note_folder_document_seed_written(&self, written_changes: u64) {
        let mut state = self.folder_documents.lock().unwrap();
        let now = Instant::now();
        state.sync = match std::mem::replace(&mut state.sync, SeedSync::Clean { written_at: now }) {
            SeedSync::Clean { .. } => SeedSync::Clean { written_at: now },
            SeedSync::Dirty { changes, .. } => {
                let remaining = changes.saturating_sub(written_changes);
                if remaining == 0 {
                    SeedSync::Clean { written_at: now }
                } else {
                    SeedSync::Dirty {
                        changes: remaining,
                        last_attempt: None,
                        last_written: Some(now),
                    }
                }
            }
        };
    }

    pub(super) fn removed_folder_document_deletions(
        &self,
        present: &HashSet<SourceId>,
    ) -> Vec<(u64, u64)> {
        let state = self.folder_documents.lock().unwrap();
        let mut pairs: Vec<(u64, u64)> = state
            .registry
            .iter()
            .filter(|(sid, _)| !present.contains(sid))
            .flat_map(|(sid, frns)| frns.iter().map(move |frn| (u64::from(sid.0), *frn)))
            .collect();
        pairs.sort_unstable();
        pairs
    }

    pub(in crate::sync_engine) fn status(&self) -> ContentIndexStatus {
        self.status.read().unwrap().clone()
    }

    #[cfg(test)]
    fn notify_status_changed(&self) {
        let _changed = self.status_wait.lock().unwrap();
        self.status_changed.notify_all();
    }
}

const CONTENT_BACKFILL_SCHEMA: u32 = 3;
const CONTENT_BACKFILL_MARKER: &str = "backfill.complete.json";
const CONTENT_BACKFILL_MARKER_TMP: &str = "backfill.complete.json.tmp";
const FOLDER_DOCUMENT_SEED: &str = "folder-documents.bin";
const FOLDER_DOCUMENT_SEED_SCHEMA: u32 = 1;
const FOLDER_DOCUMENT_SEED_MAGIC: &[u8; 8] = b"CFDOC001";
const FOLDER_DOCUMENT_SEED_MIN_INTERVAL: Duration = Duration::from_secs(60);
const FOLDER_DOCUMENT_SEED_CHANGE_THRESHOLD: u64 = 1024;

/// Commands handled by the single content thread. The thread owns the full-backfill state machine
/// so the pipe server never blocks on a disk-sized job.
pub enum ContentCommand {
    EnsureStarted,
    Start,
    IndexChanges {
        tasks: Vec<ContentIndexTask>,
        deletions: Vec<(u64, u64)>,
    },
    Cancel,
    Clear,
}

impl crate::sync_engine::MultiVolumeEngine {
    pub(super) fn send_content_command(&self, command: ContentCommand) -> bool {
        let failure_is_visible = !matches!(command, ContentCommand::Cancel);
        match self.content_pipeline.try_send_command(command) {
            Some(true) => true,
            Some(false) => {
                tracing::error!(
                    "content command could not be delivered: the content thread has stopped"
                );
                if failure_is_visible {
                    self.set_content_error("content indexing stopped unexpectedly".to_string());
                }
                false
            }
            None => false,
        }
    }
}

#[derive(Debug)]
enum BatchOutcome {
    Completed(WorkerBatchSummary),
    Cancelled,
    Failed(WorkerFailure),
}

#[derive(Debug)]
struct WorkerFailure {
    message: String,
    transient: bool,
}

impl BatchOutcome {
    fn failed(message: impl Into<String>) -> Self {
        Self::Failed(WorkerFailure {
            message: message.into(),
            transient: false,
        })
    }

    fn worker_failed(message: impl Into<String>, exit_code: Option<i32>) -> Self {
        Self::Failed(WorkerFailure {
            message: message.into(),
            transient: worker_exit_is_transient(exit_code),
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct BackfillMarker {
    schema: u32,
    extensions: Vec<String>,
    max_bytes: u64,
    excluded_paths: Vec<String>,
    content_excluded_paths: Vec<String>,
    #[serde(default)]
    folder_sources: Vec<(String, u32)>,
    documents: u64,
    completed_ts: i64,
}

#[cfg(test)]
mod tests;

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::{
    BackfillMarker, BatchOutcome, CONTENT_BACKFILL_MARKER, CONTENT_BACKFILL_MARKER_TMP,
    CONTENT_BACKFILL_SCHEMA, ContentCommand, ContentPipeline, FOLDER_DOCUMENT_SEED,
    FOLDER_DOCUMENT_SEED_MAGIC, FOLDER_DOCUMENT_SEED_SCHEMA,
};
use cairn_content::{ContentIndexError, ContentSearcher, ContentWriter};
use cairn_protocol::status::{ContentIndexState, ContentIndexStatus};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::config::ServiceConfig;
use crate::sync_engine::MultiVolumeEngine;

fn seed_sources_match(groups: &[(u32, Vec<u64>)], expected: &[(String, u32)]) -> bool {
    let mut seeded: Vec<u32> = groups.iter().map(|(sid, _)| *sid).collect();
    let mut wanted: Vec<u32> = expected.iter().map(|(_, sid)| *sid).collect();
    seeded.sort_unstable();
    wanted.sort_unstable();
    wanted.dedup();
    seeded == wanted
}

impl ContentPipeline {
    pub(super) fn send_command(&self, command: ContentCommand) -> bool {
        let sender = self.commands.lock().unwrap();
        let Some(tx) = sender.as_ref() else {
            return false;
        };
        let failure_is_visible = !matches!(command, ContentCommand::Cancel);
        let delivered = tx.send(command).is_ok();
        drop(sender);
        if !delivered {
            tracing::error!(
                "content command could not be delivered: the content thread has stopped"
            );
            if failure_is_visible {
                self.set_error("content indexing stopped unexpectedly".to_string());
            }
        }
        delivered
    }

    pub(in crate::sync_engine) fn apply_switch(&self, previous_enabled: bool, next_enabled: bool) {
        if self.is_shutdown() {
            return;
        }
        if previous_enabled != next_enabled {
            if next_enabled {
                if !self.reset_cancel() {
                    return;
                }
                self.set_progress(0, 0);
                self.send_command(ContentCommand::Start);
            } else {
                self.mark_cancelled();
                self.set_disabled();
                self.send_command(ContentCommand::Cancel);
            }
        } else if next_enabled && matches!(self.status().state, ContentIndexState::Error(_)) {
            if !self.reset_cancel() {
                return;
            }
            self.set_progress(0, 0);
            self.send_command(ContentCommand::Start);
        }
    }

    pub(super) fn reset_cancel(&self) -> bool {
        let _guard = self.cancel_lock.lock().unwrap();
        if self.is_shutdown() {
            self.cancel.store(true, Ordering::SeqCst);
            return false;
        }
        self.cancel.store(false, Ordering::SeqCst);
        true
    }

    pub(super) fn mark_cancelled(&self) {
        let _guard = self.cancel_lock.lock().unwrap();
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst) || self.is_shutdown()
    }

    fn set_searcher(&self, searcher: Arc<ContentSearcher>) {
        *self.searcher.write().unwrap() = Some(searcher);
    }

    pub(super) fn searcher(&self) -> Option<Arc<ContentSearcher>> {
        self.searcher.read().unwrap().clone()
    }

    pub(super) fn drop_searcher(&self) {
        let _ = self.searcher.write().unwrap().take();
    }

    pub(super) fn get_or_create_searcher(&self) -> Option<Arc<ContentSearcher>> {
        if let Some(searcher) = self.searcher() {
            return Some(searcher);
        }

        match ContentSearcher::open(&self.dir) {
            Ok(searcher) => {
                let arc = Arc::new(searcher);
                *self.searcher.write().unwrap() = Some(arc.clone());
                Some(arc)
            }
            Err(e) => {
                tracing::warn!("Failed to open ContentSearcher at {:?}: {}", self.dir, e);
                None
            }
        }
    }

    pub(super) fn clear_index_inline(&self) -> Result<(), ContentIndexError> {
        self.drop_searcher();
        self.remove_backfill_marker();
        let index = ContentWriter::open_or_create(&self.dir)?;
        let cleared = index.clear();
        let finished = index.wait_for_merges();
        cleared?;
        finished
    }

    pub(super) fn set_state(&self, state: ContentIndexState) {
        self.status.write().unwrap().state = state;
        #[cfg(test)]
        self.notify_status_changed();
    }

    pub(super) fn set_disabled(&self) {
        let bytes = cairn_content::directory_size_bytes(&self.dir);
        {
            let mut status = self.status.write().unwrap();
            status.state = ContentIndexState::Disabled;
            status.indexed_documents = 0;
            status.index_bytes = bytes;
            status.last_updated_ts = 0;
        }
        #[cfg(test)]
        self.notify_status_changed();
    }

    pub(super) fn clear_disabled(&self) {
        {
            let mut status = self.status.write().unwrap();
            status.state = ContentIndexState::Disabled;
            status.indexed_documents = 0;
            status.index_bytes = 0;
            status.last_updated_ts = 0;
        }
        #[cfg(test)]
        self.notify_status_changed();
    }

    pub(super) fn set_progress(&self, processed: u64, total: u64) {
        self.status.write().unwrap().state = ContentIndexState::Backfilling { processed, total };
        #[cfg(test)]
        self.notify_status_changed();
    }

    pub(super) fn set_ready(&self, documents: u64, bytes: u64) {
        {
            let mut status = self.status.write().unwrap();
            status.state = ContentIndexState::Ready;
            status.indexed_documents = documents;
            status.index_bytes = bytes;
            status.last_updated_ts = unix_now();
        }
        #[cfg(test)]
        self.notify_status_changed();
    }

    pub(super) fn set_error(&self, message: String) {
        self.remove_backfill_marker();
        self.status.write().unwrap().state = ContentIndexState::Error(message);
        #[cfg(test)]
        self.notify_status_changed();
    }

    pub(super) fn backfill_marker_path(&self) -> PathBuf {
        self.dir.join(CONTENT_BACKFILL_MARKER)
    }

    fn folder_document_seed_path(&self) -> PathBuf {
        self.dir.join(FOLDER_DOCUMENT_SEED)
    }

    fn write_folder_document_seed_locked(
        &self,
        identities: &[(String, u32)],
    ) -> std::io::Result<()> {
        let sids: Vec<u32> = identities.iter().map(|(_, sid)| *sid).collect();
        let (groups, captured) = self.folder_document_snapshot_and_pending(&sids);
        let Some(captured) = captured else {
            return Err(std::io::Error::other(
                "folder document registry is not covered by the captured identities",
            ));
        };
        let bytes = encode_folder_document_seed(&groups);
        let path = self.folder_document_seed_path();
        match crate::persistence::atomic_write_bytes(&path, &bytes) {
            Ok(()) => {
                self.note_folder_document_seed_written(captured);
                Ok(())
            }
            Err(error) => {
                self.note_folder_document_seed_attempt();
                Err(error)
            }
        }
    }

    pub(super) fn flush_folder_document_seed(
        &self,
        force: bool,
        identities: impl FnOnce() -> Vec<(String, u32)>,
    ) -> bool {
        let _write_guard = self.lock_seed_write();
        if !self.backfill_marker_path().exists() {
            return false;
        }
        if !self.folder_document_seed_due(force) {
            return false;
        }
        let identities = identities();
        match self.write_folder_document_seed_locked(&identities) {
            Ok(()) => true,
            Err(err) => {
                tracing::warn!(
                    "Could not persist the folder document seed at {}: {}",
                    self.folder_document_seed_path().display(),
                    err
                );
                false
            }
        }
    }

    fn load_folder_document_seed(&self, expected: &[(String, u32)]) -> bool {
        let _write_guard = self.lock_seed_write();
        let expected_sids: Vec<u32> = expected.iter().map(|(_, sid)| *sid).collect();
        let path = self.folder_document_seed_path();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if expected_sids.is_empty() {
                    self.seed_folder_documents(Vec::new());
                    return true;
                }
                tracing::warn!(
                    "Folder document seed is missing but folder sources are indexed; rebuilding"
                );
                return false;
            }
            Err(err) => {
                tracing::warn!(
                    "Could not read the folder document seed at {}: {}; rebuilding",
                    path.display(),
                    err
                );
                return false;
            }
        };
        let Some(groups) = decode_folder_document_seed(&bytes) else {
            tracing::warn!(
                "Folder document seed at {} is corrupt; rebuilding",
                path.display()
            );
            return false;
        };
        if !seed_sources_match(&groups, expected) {
            tracing::warn!(
                "Folder document seed sources do not match the backfill marker; rebuilding"
            );
            return false;
        }
        self.seed_folder_documents(groups);
        true
    }

    pub(super) fn remove_backfill_marker(&self) {
        let _write_guard = self.lock_seed_write();
        self.remove_backfill_marker_locked();
    }

    fn remove_backfill_marker_locked(&self) {
        for name in [
            CONTENT_BACKFILL_MARKER,
            CONTENT_BACKFILL_MARKER_TMP,
            FOLDER_DOCUMENT_SEED,
        ] {
            let path = self.dir.join(name);
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => tracing::warn!("Could not remove {}: {}", path.display(), err),
            }
        }
    }

    pub(super) fn write_backfill_marker(
        &self,
        cfg: &ServiceConfig,
        folder_sources: Vec<(String, u32)>,
    ) {
        let _write_guard = self.lock_seed_write();
        let status = self.status();
        if !status.state.is_ready() {
            return;
        }
        if let Err(err) = self.write_folder_document_seed_locked(&folder_sources) {
            tracing::warn!(
                "Could not persist the folder document seed at {}; the backfill marker was not written: {}",
                self.folder_document_seed_path().display(),
                err
            );
            self.remove_backfill_marker_locked();
            return;
        }
        let marker = BackfillMarker {
            schema: CONTENT_BACKFILL_SCHEMA,
            extensions: cfg.content_index_extensions.clone(),
            max_bytes: cfg.content_index_max_bytes,
            excluded_paths: cfg.excluded_paths.clone(),
            content_excluded_paths: cfg.content_excluded_paths.clone(),
            folder_sources,
            documents: status.indexed_documents,
            completed_ts: unix_now(),
        };
        let payload = match serde_json::to_vec_pretty(&marker) {
            Ok(payload) => payload,
            Err(err) => {
                tracing::warn!("Could not encode the content backfill marker: {err}");
                return;
            }
        };
        let path = self.backfill_marker_path();
        if let Err(err) = crate::persistence::atomic_write_bytes(&path, &payload) {
            tracing::warn!(
                "Could not persist the content backfill marker at {}: {}",
                path.display(),
                err
            );
        }
    }

    pub(super) fn try_resume_index(
        &self,
        cfg: &ServiceConfig,
        folder_sources: &[(String, u32)],
    ) -> bool {
        let _ = std::fs::remove_file(self.dir.join(CONTENT_BACKFILL_MARKER_TMP));

        let path = self.backfill_marker_path();
        let Ok(bytes) = std::fs::read(&path) else {
            return false;
        };
        let marker = match serde_json::from_slice::<BackfillMarker>(&bytes) {
            Ok(marker) => marker,
            Err(err) => {
                tracing::warn!(
                    "Ignoring unreadable content backfill marker {}: {}",
                    path.display(),
                    err
                );
                self.remove_backfill_marker();
                return false;
            }
        };
        if marker.schema != CONTENT_BACKFILL_SCHEMA {
            tracing::info!(
                "Content backfill marker schema {} does not match {}; rebuilding",
                marker.schema,
                CONTENT_BACKFILL_SCHEMA
            );
            self.remove_backfill_marker();
            return false;
        }
        if marker.extensions != cfg.content_index_extensions
            || marker.max_bytes != cfg.content_index_max_bytes
            || marker.excluded_paths != cfg.excluded_paths
            || marker.content_excluded_paths != cfg.content_excluded_paths
        {
            tracing::info!(
                "Content index configuration changed since the last full backfill; rebuilding"
            );
            self.remove_backfill_marker();
            return false;
        }
        if marker.folder_sources != folder_sources {
            tracing::info!(
                "Folder source identities changed since the last full backfill; rebuilding"
            );
            self.remove_backfill_marker();
            return false;
        }

        match ContentSearcher::open(&self.dir) {
            Ok(searcher) => {
                let documents = match searcher.document_count() {
                    Ok(documents) => documents,
                    Err(err) => {
                        tracing::warn!(
                            "Could not read the content index at {}: {}; rebuilding",
                            self.dir.display(),
                            err
                        );
                        self.remove_backfill_marker();
                        return false;
                    }
                };
                if documents == 0 {
                    tracing::warn!(
                        "Content index at {} is empty despite a completed backfill; rebuilding",
                        self.dir.display()
                    );
                    self.remove_backfill_marker();
                    return false;
                }
                if !self.load_folder_document_seed(&marker.folder_sources) {
                    self.remove_backfill_marker();
                    return false;
                }
                let bytes = searcher.index_size_bytes();
                self.set_searcher(Arc::new(searcher));
                self.set_ready(documents, bytes);
                tracing::info!(
                    "Resumed the content index from the completed backfill ({documents} documents)"
                );
                true
            }
            Err(err) => {
                tracing::warn!(
                    "Could not resume the content index at {}: {}; rebuilding",
                    self.dir.display(),
                    err
                );
                self.remove_backfill_marker();
                false
            }
        }
    }

    pub(super) fn cleanup_stale_files(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        let now = SystemTime::now();
        let stale_after = Duration::from_secs(60 * 60);
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if name == CONTENT_BACKFILL_MARKER {
                continue;
            }
            let is_batch = (name.starts_with("batch-") || name.starts_with("deletes-"))
                && name.ends_with(".jsonl");
            let is_stale_tmp = (name.starts_with(".tmp")
                || name == CONTENT_BACKFILL_MARKER_TMP
                || (name.starts_with(CONTENT_BACKFILL_MARKER) && name.ends_with(".tmp")))
                && entry
                    .metadata()
                    .ok()
                    .and_then(|metadata| metadata.modified().ok())
                    .and_then(|modified| now.duration_since(modified).ok())
                    .is_some_and(|age| age >= stale_after);
            if !is_batch && !is_stale_tmp {
                continue;
            }
            if let Err(err) = std::fs::remove_file(&path) {
                tracing::warn!(
                    "Could not remove stale content file {}: {}",
                    path.display(),
                    err
                );
            }
        }
    }

    pub(super) fn keep_last_snapshot(&self, error: &str) {
        self.remove_backfill_marker();
        tracing::warn!(
            "content incremental batch failed; keeping the last committed snapshot: {error}"
        );
    }

    pub(super) fn reopen_ready(&self, enabled_in_config: impl Fn() -> bool) {
        if self.is_cancelled() || !enabled_in_config() {
            self.drop_searcher();
            self.set_disabled();
            return;
        }
        match ContentSearcher::open(&self.dir) {
            Ok(searcher) => {
                if self.is_cancelled() || !enabled_in_config() {
                    self.drop_searcher();
                    self.set_disabled();
                    return;
                }
                let documents = match searcher.document_count() {
                    Ok(documents) => documents,
                    Err(err) => {
                        self.set_error(format!(
                            "content index could not be read at {}: {err}",
                            self.dir.display()
                        ));
                        return;
                    }
                };
                let bytes = searcher.index_size_bytes();
                self.set_searcher(Arc::new(searcher));
                self.set_ready(documents, bytes);
            }
            Err(err) => self.set_error(format!(
                "content index could not be reopened at {}: {err}",
                self.dir.display()
            )),
        }
    }
}

impl MultiVolumeEngine {
    #[cfg(test)]
    pub(super) fn content_searcher(&self) -> Option<Arc<ContentSearcher>> {
        self.content_pipeline.searcher()
    }

    pub(crate) fn get_or_create_content_searcher(&self) -> Option<Arc<ContentSearcher>> {
        self.content_pipeline.get_or_create_searcher()
    }

    pub fn clear_content_index(&self) -> Result<(), ContentIndexError> {
        self.content_pipeline.clear_index_inline()
    }

    pub fn content_index_status(&self) -> ContentIndexStatus {
        self.content_pipeline.status()
    }

    fn set_content_state(&self, state: ContentIndexState) {
        self.content_pipeline.set_state(state);
    }

    pub(super) fn set_content_disabled(&self) {
        self.content_pipeline.set_disabled();
    }

    pub(super) fn set_content_progress(&self, processed: u64, total: u64) {
        self.content_pipeline.set_progress(processed, total);
    }

    pub(super) fn set_content_error(&self, message: String) {
        self.content_pipeline.set_error(message);
    }

    #[cfg(test)]
    pub(super) fn backfill_marker_path(&self) -> PathBuf {
        self.content_pipeline.backfill_marker_path()
    }

    pub(super) fn remove_backfill_marker(&self) {
        self.content_pipeline.remove_backfill_marker();
    }

    pub(super) fn folder_source_identities(&self) -> Vec<(String, u32)> {
        let folders = self.folder_sources.read().unwrap();
        let mut identities: Vec<(String, u32)> = folders
            .values()
            .map(|folder| {
                (
                    folder.display_root().to_ascii_lowercase(),
                    folder.source_id.0,
                )
            })
            .collect();
        identities.sort();
        identities
    }

    pub(super) fn write_backfill_marker(
        &self,
        cfg: &ServiceConfig,
        identities: Vec<(String, u32)>,
    ) {
        self.content_pipeline.write_backfill_marker(cfg, identities);
    }

    pub(super) fn flush_folder_document_seed(&self, force: bool) {
        self.content_pipeline
            .flush_folder_document_seed(force, || self.folder_source_identities());
    }

    pub(super) fn try_resume_content_index(&self) -> bool {
        let cfg = self.get_config();
        let identities = self.folder_source_identities();
        self.content_pipeline.try_resume_index(&cfg, &identities)
    }

    pub fn ensure_content_runtime(self: &Arc<Self>) {
        let mut guard = self.content_pipeline.commands.lock().unwrap();
        if guard.is_some() || self.content_pipeline.is_shutdown() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let engine = self.clone();
        let spawned = std::thread::Builder::new()
            .name("cairn-content".to_string())
            .spawn(move || {
                while let Ok(command) = rx.recv() {
                    engine.handle_content_command(command);
                }
            });
        match spawned {
            Ok(_) => {
                *guard = Some(tx.clone());
                let _ = tx.send(ContentCommand::EnsureStarted);
            }
            Err(err) => {
                drop(guard);
                self.set_content_error(format!("could not start content worker thread: {err}"));
            }
        }
    }

    pub(super) fn handle_content_command(&self, command: ContentCommand) {
        if self.content_pipeline.is_shutdown() {
            return;
        }
        match command {
            ContentCommand::EnsureStarted => {
                if !self.get_config().content_index_enabled {
                    return;
                }
                self.cleanup_stale_content_files();
                if self.content_pipeline.is_shutdown() || self.try_resume_content_index() {
                    return;
                }
                self.run_full_backfill();
            }
            ContentCommand::Start => self.run_full_backfill(),
            ContentCommand::IndexChanges { tasks, deletions } => {
                self.run_incremental(&tasks, &deletions);
            }
            ContentCommand::Cancel => {
                self.content_pipeline.mark_cancelled();
                self.remove_backfill_marker();
                self.drop_content_searcher();
                self.set_content_disabled();
                self.bump_index_revision();
            }
            ContentCommand::Clear => self.run_clear_content(),
        }
    }

    pub fn disable_content_index(&self) -> Result<(), String> {
        if !self.get_config().content_index_enabled {
            return Ok(());
        }
        self.apply_config_change(true, |current| {
            let mut next = current.clone();
            next.content_index_enabled = false;
            Ok(next)
        })
    }

    pub fn stop_content_worker(&self) {
        self.flush_folder_document_seed(true);
        let _clear_guard = self.content_pipeline.inline_clear_lock.lock().unwrap();
        {
            let _guard = self.content_pipeline.cancel_lock.lock().unwrap();
            self.content_pipeline.shutdown.store(true, Ordering::SeqCst);
            self.content_pipeline.cancel.store(true, Ordering::SeqCst);
        }
        let _ = self.content_pipeline.commands.lock().unwrap().take();
    }

    pub fn request_clear_content_index(&self) -> bool {
        let sender = self.content_pipeline.commands.lock().unwrap().clone();
        if self.content_pipeline.is_shutdown() {
            return false;
        }
        if let Some(tx) = sender {
            return tx.send(ContentCommand::Clear).is_ok();
        }
        let _clear_guard = self.content_pipeline.inline_clear_lock.lock().unwrap();
        if self.content_pipeline.is_shutdown() {
            return false;
        }
        if self.clear_content_index().is_ok() {
            self.content_pipeline.clear_folder_documents();
            self.content_pipeline.clear_disabled();
            self.bump_index_revision();
            return true;
        }
        false
    }

    pub(super) fn drop_content_searcher(&self) {
        self.content_pipeline.drop_searcher();
    }

    pub(super) fn cleanup_stale_content_files(&self) {
        self.content_pipeline.cleanup_stale_files();
    }

    pub(super) fn keep_last_content_snapshot(&self, error: &str) {
        self.content_pipeline.keep_last_snapshot(error);
    }

    pub(super) fn run_clear_content(&self) {
        self.run_clear_content_with(&super::worker_process::SubprocessWorkerPort::for_clear(
            self,
        ));
    }

    pub(super) fn run_clear_content_with(
        &self,
        port: &dyn super::worker_process::WorkerProcessPort,
    ) {
        self.drop_content_searcher();
        self.remove_backfill_marker();
        self.set_content_progress(0, 0);
        match self.run_worker_batch_with(port, &[], &[], true) {
            BatchOutcome::Completed(_) => {
                self.content_pipeline.clear_folder_documents();
                self.content_pipeline.clear_disabled();
                self.bump_index_revision();
            }
            BatchOutcome::Cancelled => {
                self.set_content_state(ContentIndexState::Disabled);
                self.bump_index_revision();
            }
            BatchOutcome::Failed(failure) => self.set_content_error(failure.message),
        }
    }

    pub(in crate::sync_engine) fn reopen_content_index_ready(&self) {
        self.content_pipeline
            .reopen_ready(|| self.config.read().unwrap().content_index_enabled);
        self.bump_index_revision();
    }
}

fn encode_folder_document_seed(groups: &[(u32, Vec<u64>)]) -> Vec<u8> {
    let mut bytes: Vec<u8> = Vec::new();
    bytes.extend_from_slice(FOLDER_DOCUMENT_SEED_MAGIC);
    bytes.extend_from_slice(&FOLDER_DOCUMENT_SEED_SCHEMA.to_le_bytes());
    bytes.extend_from_slice(&(groups.len() as u32).to_le_bytes());
    for (sid, frns) in groups {
        bytes.extend_from_slice(&sid.to_le_bytes());
        bytes.extend_from_slice(&(frns.len() as u32).to_le_bytes());
        for frn in frns {
            bytes.extend_from_slice(&frn.to_le_bytes());
        }
    }
    let checksum = seed_checksum(&bytes);
    bytes.extend_from_slice(&checksum.to_le_bytes());
    bytes
}

fn seed_checksum(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn decode_folder_document_seed(bytes: &[u8]) -> Option<Vec<(u32, Vec<u64>)>> {
    const HEADER_LEN: usize = 8 + 4 + 4;
    const CHECKSUM_LEN: usize = 8;
    if bytes.len() < HEADER_LEN + CHECKSUM_LEN {
        return None;
    }
    if &bytes[..8] != FOLDER_DOCUMENT_SEED_MAGIC {
        return None;
    }
    let (body, checksum_bytes) = bytes.split_at(bytes.len() - CHECKSUM_LEN);
    let stored = u64::from_le_bytes(checksum_bytes.try_into().ok()?);
    if stored != seed_checksum(body) {
        return None;
    }
    let schema = u32::from_le_bytes(body[8..12].try_into().ok()?);
    if schema != FOLDER_DOCUMENT_SEED_SCHEMA {
        return None;
    }
    let group_count = u32::from_le_bytes(body[12..16].try_into().ok()?) as usize;
    let mut cursor = HEADER_LEN;
    let mut groups: Vec<(u32, Vec<u64>)> = Vec::with_capacity(group_count.min(body.len() / 8 + 1));
    let mut previous_sid: Option<u32> = None;
    for _ in 0..group_count {
        if cursor + 8 > body.len() {
            return None;
        }
        let sid = u32::from_le_bytes(body[cursor..cursor + 4].try_into().ok()?);
        let count = u32::from_le_bytes(body[cursor + 4..cursor + 8].try_into().ok()?) as usize;
        cursor += 8;
        if sid < cairn_core::property_store::FOLDER_SOURCE_ID_BASE
            || previous_sid.is_some_and(|prev| sid <= prev)
        {
            return None;
        }
        previous_sid = Some(sid);
        let end = cursor.checked_add(count.checked_mul(8)?)?;
        if end > body.len() {
            return None;
        }
        let mut frns: Vec<u64> = Vec::with_capacity(count);
        for chunk in body[cursor..end].as_chunks::<8>().0 {
            let frn = u64::from_le_bytes(*chunk);
            if frns.last().is_some_and(|prev: &u64| frn <= *prev) {
                return None;
            }
            frns.push(frn);
        }
        cursor = end;
        groups.push((sid, frns));
    }
    (cursor == body.len()).then_some(groups)
}

pub(super) fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::{decode_folder_document_seed, encode_folder_document_seed, seed_sources_match};

    #[test]
    fn seed_matching_is_by_sid_set_not_listing_order() {
        let groups = vec![(1000, vec![7]), (1001, vec![9])];
        let path_ordered = vec![("a-media".to_string(), 1001), ("b-media".to_string(), 1000)];
        assert!(seed_sources_match(&groups, &path_ordered));
        let missing = vec![("a-media".to_string(), 1001)];
        assert!(!seed_sources_match(&groups, &missing));
        let unknown = vec![("a-media".to_string(), 1001), ("b-media".to_string(), 1002)];
        assert!(!seed_sources_match(&groups, &unknown));
    }

    #[test]
    fn seed_encoding_roundtrips_empty_source_groups() {
        let groups = vec![(1000, Vec::new()), (1001, vec![7, 19])];
        let bytes = encode_folder_document_seed(&groups);
        assert_eq!(decode_folder_document_seed(&bytes), Some(groups));
    }
}

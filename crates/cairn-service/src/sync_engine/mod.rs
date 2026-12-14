// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Multi-volume synchronization engine and index lifecycle manager.

use cairn_core::IndexMemoryFootprint;
use cairn_core::property_store::{FOLDER_SOURCE_ID_BASE, SourceId};
use cairn_ntfs::volume_identity::{VolumeIdentity, enumerate_volumes};
use cairn_protocol::message::IndexCursor;
use cairn_protocol::status::{
    IndexJournalEntry, IndexJournalStatus, SourceStatusSummary, VolumeState, VolumeStatusSummary,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

use crate::config::ServiceConfig;
use crate::persistence;

const MAX_FOLDER_SOURCES: usize = 64;

#[derive(Clone, Debug)]
pub struct FolderSourceSnapshot {
    pub sources: Vec<SourceStatusSummary>,
    pub property_refresh: HashMap<SourceId, FolderPropertyRefresh>,
}

#[derive(Clone, Debug, Default)]
pub struct FolderPropertyRefresh {
    pub epoch: u64,
}

fn invalidate_cached_volume(vol: &mut VolumeIndex, index_dir: &Path, drive: char) {
    vol.clear();
    vol.status.set(VolumeState::Rebuilding);
    persistence::remove_volume_index(index_dir, drive);
}

#[derive(Default)]
pub(super) struct FolderStatusState {
    pub generation: u64,
}

#[derive(Default)]
pub(super) struct FolderStatusSync {
    pub changed: Mutex<FolderStatusState>,
    pub ready: std::sync::Condvar,
}

impl FolderStatusSync {
    pub fn notify(&self) {
        let mut changed = self.changed.lock().unwrap();
        changed.generation = changed.generation.wrapping_add(1);
        drop(changed);
        self.ready.notify_all();
    }
}

mod config_apply;
pub mod content_pipeline;
mod folder_management;
pub mod folder_source;
pub mod index_journal;
pub(crate) mod index_source;
pub mod journal_reconciliation;
pub(crate) mod path_exclusions;
pub mod post_scan;
mod property_collector;
pub mod property_pipeline;
mod property_refresh;
mod search;
pub(crate) mod search_execute;
mod startup_scan;
mod volume_index;
mod volume_status;
mod worker_runner;

pub(crate) use config_apply::ConfigApplyError;
pub use journal_reconciliation::*;
pub use post_scan::*;
pub use search::{
    AllFilesOrigin, AllFilesView, MatchSet, MatchedRows, SearchOutcome, SearchResultItem,
};
pub(crate) use volume_index::build_file_row;
pub use volume_index::{CompactPolicy, CompactionReport, RefreshedRecordMetadata, VolumeIndex};

#[cfg(test)]
mod tests;

pub(super) fn fixed_drive_letters() -> Vec<char> {
    enumerate_volumes()
        .into_iter()
        .filter_map(|volume| volume.drive_letter)
        .collect()
}

pub(crate) fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn log_safe(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

pub trait WorkerProvider: Send + Sync {
    fn locate(&self) -> Result<PathBuf, String>;

    fn property_worker(&self) -> Option<Arc<dyn property_pipeline::PropertyWorkerPort>> {
        None
    }
}

pub struct AdjacentWorkerProvider;

impl WorkerProvider for AdjacentWorkerProvider {
    fn locate(&self) -> Result<PathBuf, String> {
        let exe = std::env::current_exe()
            .map_err(|err| format!("could not locate the service executable: {err}"))?;
        let dir = exe
            .parent()
            .ok_or_else(|| "service executable has no parent directory".to_string())?;
        for name in [cairn_protocol::worker_cli::WORKER_EXE_NAME, "CairnWorker"] {
            let candidate = dir.join(name);
            if candidate.exists() {
                return Ok(candidate);
            }
        }
        Err(format!(
            "{} executable not found beside {}",
            cairn_protocol::worker_cli::WORKER_EXE_NAME,
            exe.display()
        ))
    }
}

pub struct FixedWorkerProvider(pub PathBuf);

impl WorkerProvider for FixedWorkerProvider {
    fn locate(&self) -> Result<PathBuf, String> {
        Ok(self.0.clone())
    }
}

#[derive(Debug)]
pub(crate) struct IndexChangeSignal {
    epoch: u64,
    revision: AtomicU64,
    notify: Notify,
}

fn next_signal_epoch() -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);
    let seq = NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed);
    let os_random = RandomState::new().build_hasher().finish();
    let mixed = os_random ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    if mixed == 0 { 1 } else { mixed }
}

fn next_nonzero_revision(current: u64) -> u64 {
    match current.wrapping_add(1) {
        0 => 1,
        next => next,
    }
}

impl IndexChangeSignal {
    pub(crate) fn new() -> Self {
        Self::with_epoch_and_revision(next_signal_epoch(), 1)
    }

    fn with_epoch_and_revision(epoch: u64, revision: u64) -> Self {
        Self {
            epoch: if epoch == 0 { 1 } else { epoch },
            revision: AtomicU64::new(if revision == 0 { 1 } else { revision }),
            notify: Notify::new(),
        }
    }

    pub(crate) fn cursor(&self) -> IndexCursor {
        IndexCursor {
            epoch: self.epoch,
            revision: self.revision.load(Ordering::SeqCst),
        }
    }

    pub(crate) fn bump(&self) -> IndexCursor {
        let next_rev =
            match self
                .revision
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
                    Some(next_nonzero_revision(current))
                }) {
                Ok(previous) => next_nonzero_revision(previous),
                Err(current) => current,
            };
        self.notify.notify_waiters();
        IndexCursor {
            epoch: self.epoch,
            revision: next_rev,
        }
    }

    pub(crate) async fn wait_for_change(&self, since: IndexCursor) -> IndexCursor {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let current = self.cursor();
            if current != since {
                return current;
            }
            notified.await;
        }
    }
}

pub struct MultiVolumeEngine {
    // See docs/engineering/indexing.md#3-并发内存与流式查询.
    persist_lock: Mutex<()>,
    volumes: RwLock<HashMap<char, VolumeIndex>>,
    rescan_in_flight: Mutex<HashSet<char>>,
    folder_sources: Arc<RwLock<HashMap<SourceId, folder_source::FolderSource>>>,
    folder_watchers: Mutex<HashMap<SourceId, folder_source::FolderWatcherHandle>>,
    folder_scanning: Arc<Mutex<HashSet<SourceId>>>,
    folder_status_sync: Arc<FolderStatusSync>,
    index_change: Arc<IndexChangeSignal>,
    config_changed: Arc<Notify>,
    next_folder_source_id: AtomicU32,
    property_pipeline: property_pipeline::PropertyPipeline,
    index_journal: Arc<Mutex<index_journal::IndexJournal>>,
    index_dir: PathBuf,
    self_data_dirs: Vec<PathBuf>,
    config_path: PathBuf,
    config: RwLock<ServiceConfig>,
    config_apply_lock: Mutex<()>,
    content_pipeline: content_pipeline::ContentPipeline,
    summary_cache: Mutex<Vec<VolumeStatusSummary>>,
    usn_read_buf: Mutex<Vec<u8>>,
    worker_provider: Arc<dyn WorkerProvider>,
    config_trusted: AtomicBool,
}

impl Default for MultiVolumeEngine {
    fn default() -> Self {
        Self::with_config(ServiceConfig::default())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SummaryFreshness {
    Cached,
    Blocking,
}

impl MultiVolumeEngine {
    pub fn new() -> Self {
        Self::with_config(ServiceConfig::default())
    }

    pub fn with_worker_provider(mut self, provider: Arc<dyn WorkerProvider>) -> Self {
        self.worker_provider = provider;
        self
    }

    pub(crate) fn start(self: &Arc<Self>) {
        self.ensure_folder_sources_loaded();
        self.ensure_content_runtime();
        self.ensure_property_runtime();
    }

    pub(crate) fn config_change_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.config_changed)
    }

    pub fn index_cursor(&self) -> IndexCursor {
        self.index_change.cursor()
    }

    pub fn index_revision(&self) -> u64 {
        self.index_change.cursor().revision
    }

    pub(crate) fn index_change_signal(&self) -> Arc<IndexChangeSignal> {
        Arc::clone(&self.index_change)
    }

    pub(crate) fn bump_index_revision(&self) -> IndexCursor {
        self.index_change.bump()
    }

    /// Releases query-only caches when the last client connection leaves. The index and journal
    /// remain authoritative; the next query rebuilds the presorted column and path cache.
    pub fn trim_idle_caches_if(&self, should_continue: impl Fn() -> bool) {
        let mut volumes = self.volumes.write().unwrap();
        if !should_continue() {
            return;
        }
        for volume in volumes.values_mut() {
            volume.trim_idle_caches();
        }
        drop(volumes);
        let mut folders = self.folder_sources.write().unwrap();
        if !should_continue() {
            return;
        }
        for folder in folders.values_mut() {
            folder.trim_idle_caches();
        }
    }

    pub fn with_config(config: ServiceConfig) -> Self {
        let root = crate::security::default_service_data_root();
        Self::with_paths(
            &root.join("index"),
            &root.join("content"),
            &crate::config::service_config_path(),
            fixed_drive_letters(),
            config,
        )
        .with_service_data_root(&root)
    }

    /// Builds the engine around the data layout, whose access control has already been
    /// enforced by [`crate::security::prepare_data_layout`].
    pub fn for_data_layout(
        layout: &crate::security::ServiceDataLayout,
        config: ServiceConfig,
    ) -> Self {
        let engine = Self::with_paths(
            &layout.index_dir,
            &layout.content_dir,
            &layout.config_path,
            fixed_drive_letters(),
            config,
        )
        .with_service_data_root(&layout.root);
        engine
            .config_trusted
            .store(!layout.config_untrusted, Ordering::SeqCst);
        engine
    }

    pub fn with_index_dir_and_drives(index_dir: &Path, drives: Vec<char>) -> Self {
        Self::with_index_dir_drives_and_config(index_dir, drives, ServiceConfig::default())
    }

    /// Test and development layout: the content index lives below `index_dir`, while the service
    /// configuration keeps its real location.
    pub fn with_index_dir_drives_and_config(
        index_dir: &Path,
        drives: Vec<char>,
        config: ServiceConfig,
    ) -> Self {
        Self::with_paths(
            index_dir,
            &index_dir.join("content"),
            &crate::config::service_config_path(),
            drives,
            config,
        )
    }

    pub fn with_paths(
        index_dir: &Path,
        content_dir: &Path,
        config_path: &Path,
        drives: Vec<char>,
        config: ServiceConfig,
    ) -> Self {
        worker_runner::cleanup_stale_property_work_files(&index_dir.join("property-work"));
        let mut self_data_dirs = Vec::new();
        Self::push_self_data_dir(&mut self_data_dirs, content_dir);
        Self::push_self_data_dir(&mut self_data_dirs, index_dir);
        if let Some(parent) = content_dir.parent() {
            Self::push_self_data_dir(&mut self_data_dirs, parent);
        }
        let excluded_roots = Self::excluded_roots_by_drive(&self_data_dirs);
        let mut map = HashMap::new();

        let active_drives: Vec<char> = drives
            .into_iter()
            .filter(|&d| !config.is_drive_excluded(d))
            .collect();
        let identities_by_drive: HashMap<char, VolumeIdentity> = if active_drives.is_empty() {
            HashMap::new()
        } else {
            enumerate_volumes()
                .into_iter()
                .filter_map(|id| id.drive_letter.map(|ch| (ch.to_ascii_uppercase(), id)))
                .collect()
        };

        let full_path_exclusions =
            crate::exclusion::ExclusionRules::uses_full_path(&config.excluded_paths);
        for d in active_drives {
            let mut vol = VolumeIndex::new(d);
            vol.set_full_path_exclusion_rules(full_path_exclusions);
            let live_identity = identities_by_drive.get(&d.to_ascii_uppercase());
            if let Some(roots) = excluded_roots.get(&d) {
                vol.set_excluded_roots(roots.iter().copied());
            }
            let cache_file = index_dir.join(format!("vol_{d}.idx"));
            let mut loaded_ok = false;
            if cache_file.exists() {
                match persistence::load_volume_index(&cache_file) {
                    Ok(loaded) => {
                        vol.restore_from_loaded(loaded);
                        let saved_guid = persistence::load_volume_guid_sidecar(index_dir, d);
                        if let Some(guid) = &saved_guid {
                            vol.volume_guid = guid.clone();
                        }

                        let identity_mismatch = if let Some(identity) = live_identity {
                            if saved_guid.is_some() {
                                !vol.matches_volume_identity(identity)
                            } else if vol.volume_serial != 0 && identity.volume_serial != 0 {
                                vol.volume_serial != identity.volume_serial
                            } else {
                                false
                            }
                        } else {
                            false
                        };

                        if identity_mismatch {
                            tracing::warn!(
                                "Volume {} identity changed since cached index was written: rebuilding",
                                d
                            );
                            invalidate_cached_volume(&mut vol, index_dir, d);
                            loaded_ok = false;
                        } else {
                            if let Some(identity) = live_identity {
                                vol.set_identity(identity.clone());
                                if saved_guid.is_none()
                                    && let Err(err) = persistence::save_volume_guid_sidecar(
                                        index_dir,
                                        d,
                                        &vol.volume_guid,
                                    )
                                {
                                    tracing::warn!(
                                        "Failed to persist GUID sidecar for volume {}: {}",
                                        d,
                                        err
                                    );
                                }
                            }

                            let needs_size_migration = !vol.directory_sizes_valid();
                            if needs_size_migration {
                                vol.recompute_directory_sizes();
                            }

                            #[cfg(windows)]
                            if fixed_drive_letters().contains(&d) {
                                match cairn_ntfs::RawVolumeHandle::open(d) {
                                    Ok(handle) => match handle.query_usn_journal() {
                                        Ok(usn_data) => {
                                            if !Self::cached_position_is_usable(
                                                vol.journal_id,
                                                vol.last_usn,
                                                &usn_data,
                                            ) {
                                                tracing::warn!(
                                                    "USN journal mismatch or out of range for {} (cached journal {}, last_usn {}; current journal {}, first {}, next {}): will rebuild",
                                                    d,
                                                    vol.journal_id,
                                                    vol.last_usn,
                                                    usn_data.UsnJournalID,
                                                    usn_data.FirstUsn,
                                                    usn_data.NextUsn
                                                );
                                                invalidate_cached_volume(&mut vol, index_dir, d);
                                                loaded_ok = false;
                                            } else if Self::backlog_is_too_large(
                                                vol.last_usn,
                                                usn_data.NextUsn,
                                            ) {
                                                tracing::warn!(
                                                    "USN backlog for {} is {} bytes; rebuilding instead of replaying",
                                                    d,
                                                    usn_data.NextUsn.saturating_sub(vol.last_usn)
                                                );
                                                invalidate_cached_volume(&mut vol, index_dir, d);
                                                loaded_ok = false;
                                            } else {
                                                let mut buf = vec![0u8; 512 * 1024];
                                                match replay_usn_backlog(
                                                    &handle,
                                                    &mut vol,
                                                    &mut buf,
                                                    usn_data.UsnJournalID,
                                                    usn_data.NextUsn,
                                                ) {
                                                    Ok(()) => {
                                                        loaded_ok = true;
                                                        tracing::info!(
                                                            "Loaded cached index for {}: {} records, state {:?}",
                                                            d,
                                                            vol.records().len(),
                                                            vol.status
                                                        );
                                                    }
                                                    Err(e) => {
                                                        tracing::warn!(
                                                            "USN catchup read for {}: failed ({:?}), will rebuild",
                                                            d,
                                                            e
                                                        );
                                                        invalidate_cached_volume(
                                                            &mut vol, index_dir, d,
                                                        );
                                                        loaded_ok = false;
                                                    }
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            tracing::warn!(
                                                "USN query failed for {}: ({:?}), falling back to SnapshotMode",
                                                d,
                                                e
                                            );
                                            vol.status.set(VolumeState::SnapshotMode);
                                            vol.usn_enabled = false;
                                            loaded_ok = true;
                                        }
                                    },
                                    Err(e) => {
                                        tracing::warn!(
                                            "Cannot open live handle for {} ({:?}), retaining cached index as Offline",
                                            d,
                                            e
                                        );
                                        vol.status.set(VolumeState::Offline);
                                        loaded_ok = true;
                                    }
                                }
                            } else {
                                tracing::info!(
                                    "Volume {} is no longer enumerated: marked Offline",
                                    d
                                );
                                vol.status.set(VolumeState::Offline);
                                loaded_ok = true;
                            }
                            #[cfg(not(windows))]
                            {
                                vol.status.set(VolumeState::SnapshotMode);
                                vol.usn_enabled = false;
                                loaded_ok = true;
                            }

                            if loaded_ok && needs_size_migration {
                                match vol.save_to_dir(index_dir) {
                                    Ok(_) => tracing::info!(
                                        "Migrated cached index for {}: computed directory sizes",
                                        d
                                    ),
                                    Err(error) => tracing::warn!(
                                        "Cached index for {} has computed directory sizes that could not be persisted: {}",
                                        d,
                                        error
                                    ),
                                }
                            }
                        }
                    }
                    Err(e) => {
                        tracing::warn!(
                            "Failed to load cached index for {}: {}, will rebuild",
                            d,
                            e
                        );
                        invalidate_cached_volume(&mut vol, index_dir, d);
                        loaded_ok = false;
                    }
                }
            }

            if !loaded_ok && vol.status.state() != VolumeState::Offline {
                if let Some(identity) = live_identity {
                    vol.set_identity(identity.clone());
                }
                let mut scan_succeeded = false;
                #[cfg(windows)]
                {
                    tracing::info!(
                        "No cache or invalid cache for {}: attempting live MFT scan...",
                        d
                    );
                    let scan_start = open_journal_at_scan_start(d);
                    match cairn_ntfs::scan_live_volume_mft(d, 4096) {
                        Ok(scan) if journal_reconciliation::live_scan_is_usable(&scan) => {
                            if scan.stats.corrupt_records > 0 {
                                tracing::warn!(
                                    drive = %d,
                                    corrupt_records = scan.stats.corrupt_records,
                                    items = scan.items.len(),
                                    "Live MFT scan tolerated bounded transient corrupt records"
                                );
                            }
                            tracing::info!(
                                "Scanned {} items from live MFT for {}:",
                                scan.items.len(),
                                d
                            );
                            vol.ingest_items(scan.items);
                            scan_succeeded =
                                finalize_scanned_volume(&mut vol, index_dir, scan_start).is_ok();
                        }
                        Ok(scan) => {
                            if !scan.stats.is_complete() {
                                tracing::warn!(
                                    drive = %d,
                                    corrupt_records = scan.stats.corrupt_records,
                                    truncated_records = scan.stats.truncated_records,
                                    items = scan.items.len(),
                                    "Live MFT scan is incomplete; the partial index was not persisted"
                                );
                            } else {
                                tracing::debug!("Live MFT scan for {}: returned 0 items", d);
                            }
                        }
                        Err(err) => {
                            tracing::warn!("Live MFT scan for {} failed: {}", d, err);
                        }
                    }
                }

                if !scan_succeeded {
                    invalidate_cached_volume(&mut vol, index_dir, d);
                }
            }

            let before_compact = vol.records().len();
            if vol.compact_if_needed() {
                tracing::info!(
                    "Volume {}: compacted index from {} to {} records ({} dropped)",
                    d,
                    before_compact,
                    vol.records().len(),
                    before_compact.saturating_sub(vol.records().len())
                );
            }

            map.insert(d, vol);
        }

        let content_enabled = config.content_index_enabled;
        let property_enabled = config.property_index_enabled;
        let journal_enabled = config.index_journal_enabled;
        Self {
            volumes: RwLock::new(map),
            rescan_in_flight: Mutex::new(HashSet::new()),
            folder_sources: Arc::new(RwLock::new(HashMap::new())),
            folder_watchers: Mutex::new(HashMap::new()),
            folder_scanning: Arc::new(Mutex::new(HashSet::new())),
            folder_status_sync: Arc::new(FolderStatusSync::default()),
            index_change: Arc::new(IndexChangeSignal::new()),
            config_changed: Arc::new(Notify::new()),
            next_folder_source_id: AtomicU32::new(FOLDER_SOURCE_ID_BASE),
            property_pipeline: property_pipeline::PropertyPipeline::new(property_enabled),
            index_journal: Arc::new(Mutex::new(index_journal::IndexJournal::new(
                journal_enabled,
            ))),
            index_dir: index_dir.to_path_buf(),
            self_data_dirs,
            config_path: config_path.to_path_buf(),
            config: RwLock::new(config),
            persist_lock: Mutex::new(()),
            config_apply_lock: Mutex::new(()),
            content_pipeline: content_pipeline::ContentPipeline::new(content_dir, content_enabled),
            summary_cache: Mutex::new(Vec::new()),
            usn_read_buf: Mutex::new(Vec::new()),
            worker_provider: Arc::new(AdjacentWorkerProvider),
            config_trusted: AtomicBool::new(true),
        }
    }

    #[cfg(test)]
    pub(crate) fn content_dir(&self) -> &Path {
        self.content_pipeline.dir()
    }

    pub(crate) fn with_service_data_root(mut self, root: &Path) -> Self {
        if Self::push_self_data_dir(&mut self.self_data_dirs, root) {
            self.add_self_data_exclusion(root);
        }
        self
    }

    fn push_self_data_dir(dirs: &mut Vec<PathBuf>, dir: &Path) -> bool {
        let normalized = dir.to_string_lossy().replace('/', "\\");
        let trimmed = normalized.trim_end_matches('\\');
        if trimmed.is_empty() || (trimmed.len() == 2 && trimmed.ends_with(':')) {
            return false;
        }
        if dirs.iter().any(|existing| existing == dir) {
            return false;
        }
        dirs.push(dir.to_path_buf());
        true
    }

    fn excluded_roots_by_drive(dirs: &[PathBuf]) -> HashMap<char, HashSet<u64>> {
        let mut roots: HashMap<char, HashSet<u64>> = HashMap::new();
        for dir in dirs {
            let Some(drive) = Self::drive_letter_of_path(dir) else {
                continue;
            };
            match cairn_ntfs::directory_file_id(dir) {
                Some(frn) => {
                    roots.entry(drive).or_default().insert(frn);
                }
                None => tracing::debug!(
                    "Cannot resolve the file id of service data directory {}; it stays indexed",
                    dir.display()
                ),
            }
        }
        roots
    }

    fn add_self_data_exclusion(&self, dir: &Path) {
        let Some(drive) = Self::drive_letter_of_path(dir) else {
            return;
        };
        let Some(frn) = cairn_ntfs::directory_file_id(dir) else {
            tracing::debug!(
                "Cannot resolve the file id of service data directory {}; it stays indexed",
                dir.display()
            );
            return;
        };
        let mut volumes = self.volumes.write().unwrap();
        if let Some(volume) = volumes.get_mut(&drive) {
            volume.set_excluded_roots(std::iter::once(frn));
        }
    }

    fn drive_letter_of_path(path: &Path) -> Option<char> {
        #[cfg(windows)]
        {
            use std::path::{Component, Prefix};
            match path.components().next()? {
                Component::Prefix(prefix) => match prefix.kind() {
                    Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                        Some((letter as char).to_ascii_uppercase())
                    }
                    _ => None,
                },
                _ => None,
            }
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            None
        }
    }
}

impl MultiVolumeEngine {
    fn collect_volume_summaries(volumes: &HashMap<char, VolumeIndex>) -> Vec<VolumeStatusSummary> {
        let mut summaries: Vec<_> = volumes.values().map(VolumeIndex::to_summary).collect();
        summaries.sort_by_key(|s| s.drive_letter);
        summaries
    }

    fn filter_excluded_drives(
        &self,
        summaries: Vec<VolumeStatusSummary>,
    ) -> Vec<VolumeStatusSummary> {
        let cfg = self.config.read().unwrap();
        summaries
            .into_iter()
            .filter(|s| !cfg.is_drive_excluded(s.drive_letter))
            .collect()
    }

    /// Cached summaries for ordinary envelopes. A query holds the volume read lock for seconds;
    /// a handshake must still complete, so a summary one query old is served instead of waiting.
    pub fn get_volume_summaries(&self) -> Vec<VolumeStatusSummary> {
        self.volume_summaries(SummaryFreshness::Cached)
    }

    /// Fresh summaries for the answer to a query: its final volume state decides whether the
    /// client shows an animating scan or a settled result. The query has already released the
    /// index, so this read only waits for an unrelated short writer critical section.
    pub fn get_volume_summaries_fresh(&self) -> Vec<VolumeStatusSummary> {
        self.volume_summaries(SummaryFreshness::Blocking)
    }

    fn volume_summaries(&self, freshness: SummaryFreshness) -> Vec<VolumeStatusSummary> {
        let summaries = match freshness {
            SummaryFreshness::Blocking => {
                let volumes = self.volumes.read().unwrap();
                let summaries = Self::collect_volume_summaries(&volumes);
                *self.summary_cache.lock().unwrap() = summaries.clone();
                summaries
            }
            SummaryFreshness::Cached => match self.volumes.try_read() {
                Ok(volumes) => {
                    let summaries = Self::collect_volume_summaries(&volumes);
                    *self.summary_cache.lock().unwrap() = summaries.clone();
                    summaries
                }
                Err(_) => {
                    let cached = self.summary_cache.lock().unwrap().clone();
                    if cached.is_empty() {
                        let volumes = self.volumes.read().unwrap();
                        let summaries = Self::collect_volume_summaries(&volumes);
                        *self.summary_cache.lock().unwrap() = summaries.clone();
                        summaries
                    } else {
                        cached
                    }
                }
            },
        };
        self.filter_excluded_drives(summaries)
    }

    pub fn with_volumes<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&HashMap<char, VolumeIndex>) -> R,
    {
        let lock = self.volumes.read().unwrap();
        f(&lock)
    }

    pub(crate) fn with_sources_for_rows<F, R>(&self, f: F) -> R
    where
        F: FnOnce(crate::session::SourceTables<'_>) -> R,
    {
        let volumes = self.volumes.read().unwrap();
        let folders = self.folder_sources.read().unwrap();
        let properties = self.property_pipeline.read_tables();
        f(crate::session::SourceTables {
            volumes: &volumes,
            folders: &folders,
            properties: &properties,
        })
    }

    pub fn get_index_journal(&self, after_seq: u64, limit: usize) -> Vec<IndexJournalEntry> {
        self.index_journal.lock().unwrap().query(after_seq, limit)
    }

    pub fn index_journal_status(&self) -> IndexJournalStatus {
        self.index_journal.lock().unwrap().status()
    }

    pub fn set_index_journal_enabled_persisted(
        &self,
        enabled: bool,
        persist: bool,
    ) -> Result<IndexJournalStatus, String> {
        self.apply_config_change(persist, |current| {
            let mut next = current.clone();
            next.index_journal_enabled = enabled;
            Ok(next)
        })?;
        Ok(self.index_journal_status())
    }

    /// Aggregates resident heap allocations across all indexed sources and side tables.
    pub fn memory_footprint(&self) -> IndexMemoryFootprint {
        let mut total = IndexMemoryFootprint::default();
        {
            let lock = self.volumes.read().unwrap();
            for vol in lock.values() {
                total.accumulate(&vol.memory_footprint());
            }
        }
        {
            let folders = self.folder_sources.read().unwrap();
            for folder in folders.values() {
                total.accumulate(&folder.memory_footprint());
            }
        }
        total.property_store_bytes += self.property_pipeline.allocated_bytes();
        total.scratch_bytes += self.usn_read_buf.lock().unwrap().capacity();
        total.scratch_bytes += self.index_journal.lock().unwrap().status().resident_bytes;
        total
    }
}

#[cfg(test)]
mod signal_tests {
    use super::*;

    #[tokio::test]
    async fn signal_wakes_multiple_waiters_and_skips_zero_on_wrap() {
        let signal = Arc::new(IndexChangeSignal::with_epoch_and_revision(77, u64::MAX));
        let initial = signal.cursor();
        assert_eq!(
            initial,
            IndexCursor {
                epoch: 77,
                revision: u64::MAX,
            }
        );

        let w1 = {
            let signal = Arc::clone(&signal);
            tokio::spawn(async move { signal.wait_for_change(initial).await })
        };
        let w2 = {
            let signal = Arc::clone(&signal);
            tokio::spawn(async move { signal.wait_for_change(initial).await })
        };
        tokio::task::yield_now().await;

        let bumped = signal.bump();
        assert_eq!(
            bumped,
            IndexCursor {
                epoch: 77,
                revision: 1,
            },
            "wrapping u64::MAX must skip 0 so live revisions stay nonzero"
        );
        let (r1, r2) = tokio::time::timeout(Duration::from_secs(2), async {
            (w1.await.unwrap(), w2.await.unwrap())
        })
        .await
        .expect("both concurrent waiters must wake on a single bump");
        assert_eq!(r1, bumped);
        assert_eq!(r2, bumped);

        let restarted_cursor = IndexCursor {
            epoch: 76,
            revision: bumped.revision,
        };
        let immediate = tokio::time::timeout(
            Duration::from_millis(200),
            signal.wait_for_change(restarted_cursor),
        )
        .await
        .expect("different epoch with identical revision must wake immediately");
        assert_eq!(immediate, bumped);
    }
}

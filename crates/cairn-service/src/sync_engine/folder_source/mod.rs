// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Directory-backed index source (`IDX-11`) for non-NTFS paths and arbitrary watched folders.
//!
//! Uses an iterative directory tree scan with symlink/junction loop protection and a bounded
//! Win32 `ReadDirectoryChangesW` watcher that falls back cleanly to a full rescan on overflow.

use super::index_journal::{IndexJournal, IndexJournalChange};
use super::index_source::SourceStamp;
use super::property_refresh::PropertyRefreshHandles;
use super::volume_index::presort::{PresortedCache, PresortedChange, apply_presorted_change};
use super::volume_status::VolumeStatus;
use crate::exclusion::{ExclusionPath, ExclusionRules};
use cairn_core::DirectorySizeIndex;
use cairn_core::arena::NamePool;
use cairn_core::frn_index::{FrnLookup, IndexMemoryFootprint, hashmap_table_bytes};
use cairn_core::model::FileRecord;
use cairn_core::path_cache::{DirectoryPathCache, lexical_normalize_path, normalize_root};
#[cfg(test)]
use cairn_core::property_store::PropertySideTables;
use cairn_core::property_store::SourceId;
use cairn_core::query::SourceView;
use cairn_core::sort::SortColumn;
use cairn_protocol::status::{JournalChangeKind, SourceKind, SourceStatusSummary, VolumeState};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

mod content;
mod events;
mod scan;
mod watcher;

pub(crate) use scan::metadata_win32_attributes;
pub use scan::normalize_folder_root;
pub(super) use scan::normalize_folder_root_syntax;
use scan::{metadata_record_fields, next_unique_key};
#[cfg(test)]
use watcher::parse_notify_buffer;
pub(crate) use watcher::{FolderWatcherHandle, spawn_folder_watcher};

/// Maximum change events absorbed incrementally before falling back to a full folder rescan.
pub const FOLDER_CHANGE_BUFFER_CAP: usize = 4_096;

/// Change events produced by a filesystem directory watcher or supplied directly in tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderWatchEvent {
    Added(PathBuf),
    Modified(PathBuf),
    Removed(PathBuf),
    Renamed {
        old_path: PathBuf,
        new_path: PathBuf,
    },
    Overflow,
    /// The OS watcher could not continue. The source falls back to snapshot semantics.
    WatchFailed,
}

/// Result of applying one watcher batch: whether any indexed record mutated, whether the source
/// needs a full rescan, and which record keys changed so the property pipeline can refresh them.
pub struct FolderApplyOutcome {
    pub mutated: bool,
    pub needs_rescan: bool,
    pub changed_records: Vec<u64>,
}

/// Directory-backed file index source matching NTFS `VolumeIndex` query/sort/row interfaces.
pub struct FolderSource {
    pub source_id: SourceId,
    pub root_path: PathBuf,
    pub root_prefix: Arc<str>,
    pub(super) status: VolumeStatus,
    records: Vec<FileRecord>,
    arena: NamePool,
    path_cache: DirectoryPathCache,
    frn_to_idx: FrnLookup,
    path_to_idx: HashMap<String, u32>,
    excluded_paths: Vec<String>,
    exclusion_rules: ExclusionRules,
    presorted: PresortedCache,
    live_watch_enabled: bool,
    scan_pending: bool,
    pending_events: Vec<FolderWatchEvent>,
    pending_overflow: bool,
    overflow_retry_used: bool,
    last_skipped: u64,
    stamp: SourceStamp,
    pub(super) property_refresh: super::FolderPropertyRefresh,
    pending_content_changes: HashSet<u64>,
    pending_content_deletions: HashSet<u64>,
    live_count: u64,
    volume_id_tag: u16,
}

impl FolderSource {
    pub fn new(source_id: SourceId, root: &Path) -> Result<Self, String> {
        let (normalized_path, display) = normalize_folder_root(root)?;
        let root_prefix = normalize_root(&display);
        let volume_id_tag = cairn_core::path_cache::drive_letter_prefix(&display)
            .and_then(FileRecord::volume_id_from_drive)
            .unwrap_or(0);
        Ok(Self {
            source_id,
            root_path: normalized_path,
            root_prefix,
            status: VolumeStatus::rebuilding(),
            records: Vec::new(),
            arena: NamePool::default(),
            path_cache: DirectoryPathCache::new(),
            frn_to_idx: FrnLookup::new(),
            path_to_idx: HashMap::new(),
            excluded_paths: Vec::new(),
            exclusion_rules: ExclusionRules::default(),
            presorted: PresortedCache::default(),
            live_watch_enabled: false,
            scan_pending: false,
            pending_events: Vec::new(),
            pending_overflow: false,
            overflow_retry_used: false,
            last_skipped: 0,
            stamp: SourceStamp {
                generation: 1,
                exclusion_epoch: 0,
            },
            property_refresh: super::FolderPropertyRefresh::default(),
            pending_content_changes: HashSet::new(),
            pending_content_deletions: HashSet::new(),
            live_count: 0,
            volume_id_tag,
        })
    }

    pub fn display_root(&self) -> &str {
        let s = self.root_prefix.as_ref();
        if s.len() > 3 {
            s.trim_end_matches('\\')
        } else {
            s
        }
    }

    pub fn records(&self) -> &[FileRecord] {
        &self.records
    }

    pub fn arena(&self) -> &NamePool {
        &self.arena
    }

    pub fn path_cache(&self) -> &DirectoryPathCache {
        &self.path_cache
    }

    pub fn live_count(&self) -> u64 {
        self.live_count
    }

    pub(crate) fn live_watch_enabled(&self) -> bool {
        self.live_watch_enabled
    }

    pub fn is_active(&self) -> bool {
        self.status.state().is_synced() || !self.records.is_empty()
    }

    #[inline]
    pub fn record_indices_for_frn(&self, frn: u64) -> Option<&[u32]> {
        self.frn_to_idx.get(frn)
    }

    pub(crate) fn frn_lookup(&self) -> &FrnLookup {
        &self.frn_to_idx
    }

    pub fn needs_presorted_column(&self, col: SortColumn) -> bool {
        self.presorted.needs_column(self.records.len(), col)
    }

    pub fn ensure_presorted_column(&mut self, col: SortColumn) {
        self.presorted.ensure_column(
            col,
            &self.records,
            &self.arena,
            &self.path_cache,
            &self.root_prefix,
        );
    }

    pub fn presorted_order(&self, col: SortColumn) -> Option<&[u32]> {
        self.presorted.order(col)
    }
    pub(crate) fn note_presorted_changed(
        &mut self,
        indices: impl IntoIterator<Item = u32>,
        change: PresortedChange,
    ) {
        apply_presorted_change(&mut self.presorted, self.records.len(), indices, change);
    }

    pub fn presorted_order_snapshot(&self, col: SortColumn) -> Option<&[u32]> {
        self.presorted.order_snapshot(col)
    }

    pub fn presorted_version(&self) -> u64 {
        self.presorted.version()
    }

    pub fn trim_idle_caches(&mut self) {
        self.presorted.reset(true);
        self.path_cache.clear();
    }

    pub(in crate::sync_engine) fn exclusion_rules(&self) -> &ExclusionRules {
        &self.exclusion_rules
    }

    pub fn has_tombstones(&self) -> bool {
        self.live_count < self.records.len() as u64
    }

    pub(crate) fn view(&self) -> SourceView<'_> {
        SourceView {
            source_id: self.source_id,
            root_prefix: &self.root_prefix,
            records: &self.records,
            arena: &self.arena,
            path_cache: &self.path_cache,
            generation: self.stamp.generation,
        }
    }

    pub fn to_summary(&self) -> SourceStatusSummary {
        SourceStatusSummary {
            source_id: self.source_id,
            kind: SourceKind::Folder,
            root_path: self.display_root().to_string(),
            volume_guid: String::new(),
            status: self.status.state(),
            indexed_count: self.live_count,
            live_watch_enabled: self.live_watch_enabled,
        }
    }

    pub(crate) fn set_live_watch_enabled(&mut self, enabled: bool) {
        self.live_watch_enabled = enabled;
        if enabled {
            if self.status.state() == VolumeState::SnapshotMode {
                self.status.mark_folder_live();
            }
        } else if self.status.state() == VolumeState::Synced {
            self.status.set(VolumeState::SnapshotMode);
        }
    }

    pub(super) fn begin_scan(&mut self) {
        self.scan_pending = true;
        self.pending_events.clear();
        self.pending_overflow = false;
        self.status.set(VolumeState::Rebuilding);
    }

    pub(super) fn take_pending_events(&mut self) -> (Vec<FolderWatchEvent>, bool) {
        self.scan_pending = false;
        (
            std::mem::take(&mut self.pending_events),
            std::mem::replace(&mut self.pending_overflow, false),
        )
    }

    pub(super) fn last_skipped(&self) -> u64 {
        self.last_skipped
    }

    pub fn set_excluded_paths(&mut self, excluded_paths: &[String]) {
        let same_rules = {
            let mut current = self.excluded_paths.clone();
            current.sort();
            current.dedup();
            let mut next = excluded_paths.to_vec();
            next.sort();
            next.dedup();
            current == next
        };
        if same_rules {
            return;
        }
        self.excluded_paths = excluded_paths.to_vec();
        self.exclusion_rules = ExclusionRules::parse(excluded_paths);
        self.stamp.exclusion_epoch = self.stamp.exclusion_epoch.wrapping_add(1);
    }

    pub fn excluded_paths(&self) -> &[String] {
        &self.excluded_paths
    }

    pub fn memory_footprint(&self) -> IndexMemoryFootprint {
        let (arena_bytes, folded_arena_bytes) = self.arena.allocated_bytes();
        let path_map_bytes = hashmap_table_bytes::<String, u32>(self.path_to_idx.capacity())
            + self.path_to_idx.keys().map(String::capacity).sum::<usize>();
        IndexMemoryFootprint {
            record_count: self.records.len(),
            live_count: self.live_count as usize,
            records_bytes: self.records.capacity() * size_of::<FileRecord>(),
            arena_bytes,
            folded_arena_bytes,
            frn_lookup_bytes: self.frn_to_idx.allocated_bytes(),
            presorted_bytes: self.presorted.allocated_bytes(),
            property_store_bytes: 0,
            path_cache_bytes: self.path_cache.allocated_bytes() + path_map_bytes,
            scratch_bytes: 0,
        }
    }

    /// Rebuilds the folder tree index using an iterative filesystem walk, skipping junctions/symlinks
    /// to avoid cycles and marking the source `Offline` when the root is unreachable.
    pub fn rescan(&mut self, excluded_paths: &[String]) -> Result<usize, String> {
        self.set_excluded_paths(excluded_paths);
        let root_meta = match fs::symlink_metadata(&self.root_path) {
            Ok(meta) => meta,
            Err(err) => {
                self.status.set(VolumeState::Offline);
                return Err(format!(
                    "folder source {} is unreachable: {err}",
                    self.root_path.display()
                ));
            }
        };
        if !root_meta.is_dir() {
            self.status.set(VolumeState::Offline);
            return Err(format!(
                "folder source {} is not a directory",
                self.root_path.display()
            ));
        }
        #[cfg(windows)]
        if metadata_win32_attributes(&root_meta) & cairn_core::WIN32_ATTR_REPARSE_POINT != 0 {
            self.status.set(VolumeState::Offline);
            return Err(format!(
                "folder source {} is a reparse point",
                self.root_path.display()
            ));
        }

        let previous_live = self.live_content_keys();
        self.status.set(VolumeState::Rebuilding);
        let mut records = Vec::new();
        let mut arena = NamePool::default();
        let mut frn_to_idx = FrnLookup::new();
        let mut path_to_idx = HashMap::new();
        let mut live_count = 0u64;
        let mut skipped = 0u64;

        let mut stack: Vec<(PathBuf, u32, String)> = vec![(
            self.root_path.clone(),
            FileRecord::ROOT_PARENT,
            String::new(),
        )];
        let mut visited_dirs: HashSet<PathBuf> = HashSet::new();

        while let Some((dir_path, parent_idx, rel_dir)) = stack.pop() {
            if !visited_dirs.insert(dir_path.clone()) {
                continue;
            }
            let Ok(read_dir) = fs::read_dir(&dir_path) else {
                skipped = skipped.saturating_add(1);
                continue;
            };
            for entry in read_dir {
                let Ok(entry) = entry else {
                    skipped = skipped.saturating_add(1);
                    continue;
                };
                let entry_path = entry.path();
                if self
                    .exclusion_rules
                    .excludes(&ExclusionPath::new(&entry_path.to_string_lossy()))
                {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                let Ok(meta) = fs::symlink_metadata(&entry_path) else {
                    skipped = skipped.saturating_add(1);
                    continue;
                };
                let (flags, is_dir, is_reparse, size, created_ts, modified_ts) =
                    metadata_record_fields(&meta);
                let rel_key = if rel_dir.is_empty() {
                    name.to_ascii_lowercase()
                } else {
                    format!("{rel_dir}\\{}", name.to_ascii_lowercase())
                };

                let idx = records.len() as u32;
                let key = next_unique_key(&rel_key, &frn_to_idx);
                let (name_offset, name_len, ext_offset) = arena.insert(&name);
                records.push(FileRecord {
                    frn: key,
                    parent_idx,
                    name_offset,
                    name_len,
                    ext_offset,
                    volume_id: self.volume_id_tag,
                    flags,
                    size,
                    modified_ts,
                    created_ts,
                });
                frn_to_idx.push(key, idx);
                path_to_idx.insert(rel_key.clone(), idx);
                live_count = live_count.saturating_add(1);
                if is_dir && !is_reparse {
                    stack.push((entry_path, idx, rel_key));
                }
            }
        }

        for idx in (0..records.len()).rev() {
            let parent_idx = records[idx].parent_idx;
            if parent_idx != FileRecord::ROOT_PARENT && (parent_idx as usize) < idx {
                records[parent_idx as usize].size = records[parent_idx as usize]
                    .size
                    .saturating_add(records[idx].size);
            }
        }

        DirectorySizeIndex::apply_directory_sizes(&mut records, &arena);

        self.records = records;
        self.arena = arena;
        self.frn_to_idx = frn_to_idx;
        self.path_to_idx = path_to_idx;
        self.presorted.reset(false);
        self.path_cache.clear();
        self.live_count = live_count;
        self.stamp.generation = self.stamp.generation.wrapping_add(1);
        self.last_skipped = skipped;
        self.reconcile_content_pending(&previous_live);
        self.status.mark_folder_scanned(self.live_watch_enabled);
        if skipped > 0 {
            self.status.set(VolumeState::SnapshotMode);
        }
        Ok(self.records.len())
    }

    fn relative_key(&self, path: &Path) -> Option<(String, String)> {
        let rel = path.strip_prefix(&self.root_path).ok()?;
        let rel_str = rel.to_string_lossy().replace('/', "\\");
        let trimmed = rel_str.trim_matches('\\');
        if trimmed.is_empty() {
            return None;
        }
        let name = rel
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())?;
        Some((trimmed.to_ascii_lowercase(), name))
    }

    fn removal_key(&self, canonical: &Path, raw: &Path) -> Option<(String, String, bool)> {
        match self.relative_key(canonical) {
            Some((key, name)) => Some((key, name, false)),
            None => self
                .relative_key(&lexical_normalize_path(raw))
                .map(|(key, name)| (key, name, true)),
        }
    }

    fn parent_idx_for_path(&self, path: &Path) -> Option<u32> {
        let parent = path.parent()?;
        if parent == self.root_path {
            return Some(FileRecord::ROOT_PARENT);
        }
        let (rel_parent, _) = self.relative_key(parent)?;
        self.path_to_idx.get(&rel_parent).copied()
    }

    fn adjust_ancestors(&mut self, mut parent_idx: u32, delta: i128) {
        if delta == 0 {
            return;
        }
        let mut resized = Vec::new();
        let mut steps = 0usize;
        while parent_idx != FileRecord::ROOT_PARENT && (parent_idx as usize) < self.records.len() {
            steps += 1;
            if steps > self.records.len() {
                break;
            }
            let rec = &mut self.records[parent_idx as usize];
            if rec.is_tombstone() {
                break;
            }
            rec.size = if delta >= 0 {
                rec.size.saturating_add(delta as u64)
            } else {
                rec.size.saturating_sub((-delta) as u64)
            };
            resized.push(parent_idx);
            parent_idx = rec.parent_idx;
        }
        if !resized.is_empty() {
            self.presorted
                .mark_repositioned(self.records.len(), resized, false, true, false);
        }
    }

    fn tombstone_subtree(&mut self, rel_key: &str, removed: &mut Vec<u64>) -> Option<u64> {
        let prefix = format!("{rel_key}\\");
        let mut targets: Vec<(String, u32)> = self
            .path_to_idx
            .iter()
            .filter(|(key, _)| key.as_str() == rel_key || key.starts_with(&prefix))
            .map(|(k, &idx)| (k.clone(), idx))
            .collect();
        targets.sort_by_key(|entry| std::cmp::Reverse(entry.1));

        let mut primary_frn = None;
        for (key, idx) in targets {
            self.path_to_idx.remove(&key);
            let Some(rec) = self.records.get(idx as usize).copied() else {
                continue;
            };
            if rec.is_tombstone() {
                continue;
            }
            if primary_frn.is_none() || key == rel_key {
                primary_frn = Some(rec.frn);
            }
            removed.push(rec.frn);
            if !rec.is_dir() {
                self.adjust_ancestors(rec.parent_idx, -(rec.size as i128));
            }
            self.records[idx as usize].mark_tombstone();
            self.live_count = self.live_count.saturating_sub(1);
            self.presorted.bump_version();
        }
        primary_frn
    }

    fn upsert_live_path(
        &mut self,
        path: &Path,
        removed: &mut Vec<u64>,
    ) -> Option<LiveUpsertOutcome> {
        let (rel_key, name) = self.relative_key(path)?;
        if self
            .exclusion_rules
            .excludes(&ExclusionPath::new(&path.to_string_lossy()))
        {
            return None;
        }
        let meta = fs::symlink_metadata(path).ok()?;
        let (flags, is_dir, _is_reparse, size, created_ts, modified_ts) =
            metadata_record_fields(&meta);

        if let Some(&idx) = self.path_to_idx.get(&rel_key) {
            let rec = &self.records[idx as usize];
            if !rec.is_tombstone() {
                let was_dir = rec.is_dir();
                let old_size = rec.size;
                let parent_idx = rec.parent_idx;
                let frn = rec.frn;
                if was_dir != is_dir {
                    self.tombstone_subtree(&rel_key, removed);
                } else {
                    let old_name = self.arena.get_name(rec.name_offset, rec.name_len);
                    let name_changed = old_name != name;
                    let size_changed = !was_dir && old_size != size;
                    let dates_changed =
                        rec.created_ts != created_ts || rec.modified_ts != modified_ts;
                    let flags_changed = rec.flags != flags;
                    if !name_changed && !size_changed && !dates_changed && !flags_changed {
                        return Some(LiveUpsertOutcome::Unchanged { frn });
                    }
                    let new_name = if name_changed {
                        Some(self.arena.insert(&name))
                    } else {
                        None
                    };
                    let rec = &mut self.records[idx as usize];
                    if let Some((name_offset, name_len, ext_offset)) = new_name {
                        rec.name_offset = name_offset;
                        rec.name_len = name_len;
                        rec.ext_offset = ext_offset;
                    }
                    rec.flags = flags;
                    rec.created_ts = created_ts;
                    rec.modified_ts = modified_ts;
                    if !was_dir {
                        rec.size = size;
                        let delta = size as i128 - old_size as i128;
                        self.adjust_ancestors(parent_idx, delta);
                    }
                    self.note_presorted_changed(
                        [idx],
                        PresortedChange {
                            appended: false,
                            names: name_changed,
                            sizes: size_changed,
                            dates: dates_changed,
                            path: false,
                        },
                    );
                    return Some(LiveUpsertOutcome::Changed {
                        frn,
                        kind: JournalChangeKind::Modified,
                    });
                }
            }
        }

        let parent_idx = self.parent_idx_for_path(path)?;
        let (name_offset, name_len, ext_offset) = self.arena.insert(&name);
        let idx = self.records.len() as u32;
        let key = next_unique_key(&rel_key, &self.frn_to_idx);
        self.records.push(FileRecord {
            frn: key,
            parent_idx,
            name_offset,
            name_len,
            ext_offset,
            volume_id: self.volume_id_tag,
            flags,
            size,
            modified_ts,
            created_ts,
        });
        self.frn_to_idx.push(key, idx);
        self.path_to_idx.insert(rel_key, idx);
        self.live_count = self.live_count.saturating_add(1);
        if !is_dir {
            self.adjust_ancestors(parent_idx, size as i128);
        }
        self.note_presorted_changed([idx], PresortedChange::APPENDED);
        Some(LiveUpsertOutcome::Changed {
            frn: key,
            kind: JournalChangeKind::Created,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LiveUpsertOutcome {
    Unchanged { frn: u64 },
    Changed { frn: u64, kind: JournalChangeKind },
}

impl super::index_source::IndexSource for FolderSource {
    fn view(&self) -> SourceView<'_> {
        FolderSource::view(self)
    }

    fn stamp(&self) -> SourceStamp {
        self.stamp
    }

    fn presorted_order(&self, col: SortColumn) -> Option<&[u32]> {
        FolderSource::presorted_order(self, col)
    }

    fn frn_lookup(&self) -> &FrnLookup {
        FolderSource::frn_lookup(self)
    }

    fn source_id(&self) -> Option<SourceId> {
        Some(self.source_id)
    }
}

struct ScanGuard {
    scanning: Arc<Mutex<HashSet<SourceId>>>,
    source_id: SourceId,
}

impl Drop for ScanGuard {
    fn drop(&mut self) {
        self.scanning.lock().unwrap().remove(&self.source_id);
    }
}

pub(super) fn reserve_scan(scanning: &Arc<Mutex<HashSet<SourceId>>>, source_id: SourceId) -> bool {
    scanning.lock().unwrap().insert(source_id)
}

pub(super) fn release_scan(scanning: &Arc<Mutex<HashSet<SourceId>>>, source_id: SourceId) {
    scanning.lock().unwrap().remove(&source_id);
}

#[derive(Clone)]
pub(super) struct FolderScanContext {
    pub sources: Arc<RwLock<HashMap<SourceId, FolderSource>>>,
    pub property_handles: PropertyRefreshHandles,
    pub scanning: Arc<Mutex<HashSet<SourceId>>>,
    pub journal: Arc<Mutex<IndexJournal>>,
    pub on_index_changed: Arc<dyn Fn() + Send + Sync>,
    pub status_sync: Arc<super::FolderStatusSync>,
}

impl FolderScanContext {
    pub(super) fn notify_status_changed(&self) {
        self.status_sync.notify();
    }

    pub(super) fn bump_index_revision(&self) {
        (self.on_index_changed)();
    }

    pub(super) fn mark_property_refreshed(&self, source_id: SourceId) {
        let mut sources = self.sources.write().unwrap();
        let Some(source) = sources.get_mut(&source_id) else {
            return;
        };
        source.property_refresh.epoch = source.property_refresh.epoch.wrapping_add(1);
    }

    pub(super) fn reserve_and_spawn_scan(&self, source_id: SourceId, now_unix: i64) -> bool {
        if !reserve_scan(&self.scanning, source_id) {
            return false;
        }
        {
            let mut folders = self.sources.write().unwrap();
            if let Some(source) = folders.get_mut(&source_id) {
                source.begin_scan();
            }
        }
        self.spawn_reserved_scan(source_id, now_unix)
    }

    pub(super) fn spawn_reserved_scan(&self, source_id: SourceId, now_unix: i64) -> bool {
        let prepared = {
            let folders = self.sources.read().unwrap();
            let Some(source) = folders.get(&source_id) else {
                release_scan(&self.scanning, source_id);
                return false;
            };
            (source.root_path.clone(), source.excluded_paths().to_vec())
        };
        let (root_path, excluded) = prepared;
        let thread_ctx = self.clone();
        let spawned = std::thread::Builder::new()
            .name("cairn-folder-scan".to_string())
            .spawn(move || {
                let scan_guard = ScanGuard {
                    scanning: Arc::clone(&thread_ctx.scanning),
                    source_id,
                };
                let scanned = FolderSource::new(source_id, &root_path).and_then(|mut source| {
                    source.rescan(&excluded)?;
                    Ok(source)
                });
                let needs_rescan = match scanned {
                    Ok(scanned) => {
                        let needs_rescan = install_scanned_source(
                            &thread_ctx.sources,
                            &thread_ctx.property_handles,
                            &thread_ctx.journal,
                            source_id,
                            scanned,
                            now_unix,
                        );
                        thread_ctx.mark_property_refreshed(source_id);
                        needs_rescan
                    }
                    Err(err) => {
                        tracing::warn!(
                            source = source_id.0,
                            error = %super::log_safe(&err),
                            "folder scan failed"
                        );
                        let mut folders = thread_ctx.sources.write().unwrap();
                        if let Some(source) = folders.get_mut(&source_id) {
                            source.scan_pending = false;
                            source.set_live_watch_enabled(false);
                            source.status.set(VolumeState::Offline);
                        }
                        false
                    }
                };
                drop(scan_guard);
                thread_ctx.bump_index_revision();
                if needs_rescan {
                    thread_ctx.reserve_and_spawn_scan(source_id, now_unix);
                }
                thread_ctx.notify_status_changed();
            });
        if spawned.is_err() {
            release_scan(&self.scanning, source_id);
            let mut folders = self.sources.write().unwrap();
            if let Some(source) = folders.get_mut(&source_id) {
                source.scan_pending = false;
                source.status.set(VolumeState::SnapshotMode);
            }
            drop(folders);
            self.bump_index_revision();
            self.notify_status_changed();
            return false;
        }
        true
    }
}

fn install_scanned_source(
    sources: &Arc<RwLock<HashMap<SourceId, FolderSource>>>,
    property_handles: &PropertyRefreshHandles,
    journal: &Arc<Mutex<IndexJournal>>,
    source_id: SourceId,
    mut scanned: FolderSource,
    now_unix: i64,
) -> bool {
    let (present_keys, needs_follow_up): (HashSet<u64>, bool) = {
        let mut folders = sources.write().unwrap();
        let Some(old) = folders.get_mut(&source_id) else {
            return false;
        };
        let previous_live = old.live_content_keys();
        let carried_changes = std::mem::take(&mut old.pending_content_changes);
        let carried_deletions = std::mem::take(&mut old.pending_content_deletions);
        scanned.pending_content_changes = carried_changes;
        scanned.pending_content_deletions = carried_deletions;
        let (pending, overflow) = old.take_pending_events();
        let live_excluded = old.excluded_paths.clone();
        let exclusions_changed = scanned.excluded_paths != live_excluded;
        if exclusions_changed {
            scanned.set_excluded_paths(&live_excluded);
        }
        scanned.stamp.generation = old.stamp.generation.wrapping_add(1);
        scanned.property_refresh = old.property_refresh.clone();
        scanned.live_watch_enabled = old.live_watch_enabled;
        scanned.overflow_retry_used = old.overflow_retry_used;
        scanned.scan_pending = false;
        let skipped = scanned.last_skipped();
        scanned
            .status
            .mark_folder_scanned(scanned.live_watch_enabled);
        if skipped > 0 {
            scanned.status.set(VolumeState::SnapshotMode);
        }
        folders.insert(source_id, scanned);
        let Some(source) = folders.get_mut(&source_id) else {
            return false;
        };
        let mut needs_rescan = exclusions_changed;
        if !pending.is_empty() {
            let mut journal_lock = journal.lock().unwrap();
            needs_rescan |= source
                .apply_folder_events(&pending, Some(&mut journal_lock), now_unix)
                .needs_rescan;
        }
        let mut retry_overflow = false;
        if overflow {
            if source.overflow_retry_used {
                source.overflow_retry_used = false;
                tracing::warn!(
                    source = source_id.0,
                    "folder scan overflowed again; waiting for the next scheduled rescan"
                );
            } else {
                source.overflow_retry_used = true;
                retry_overflow = true;
                let mut journal_lock = journal.lock().unwrap();
                journal_lock.push(IndexJournalChange {
                    source_id,
                    frn: 0,
                    kind: JournalChangeKind::OverflowRescan,
                    path: source.display_root().to_string(),
                    old_path: None,
                    timestamp_ts: now_unix,
                });
            }
        } else {
            source.overflow_retry_used = false;
        }
        if overflow || needs_rescan || skipped > 0 {
            source.status.set(VolumeState::SnapshotMode);
        }
        if skipped > 0 {
            tracing::warn!(
                source = source_id.0,
                skipped,
                "folder scan skipped unreadable entries; source is snapshot-only"
            );
        }
        source.reconcile_content_pending(&previous_live);
        let present_keys = source
            .records()
            .iter()
            .filter(|record| !record.is_tombstone())
            .map(|record| record.frn)
            .collect();
        (present_keys, needs_rescan || retry_overflow)
    };
    property_handles.retain_and_enqueue_source(source_id, present_keys);
    needs_follow_up
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use windows_sys::Win32::Storage::FileSystem::FILE_ACTION_ADDED;

    #[test]
    fn snapshot_until_live_watcher_is_enabled() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("file.txt"), b"x").unwrap();
        let mut source = FolderSource::new(SourceId(2000), dir.path()).unwrap();
        source.rescan(&[]).unwrap();
        assert_eq!(source.to_summary().status, VolumeState::SnapshotMode);
        source.set_live_watch_enabled(true);
        assert_eq!(source.to_summary().status, VolumeState::Synced);
        source.set_live_watch_enabled(false);
        assert_eq!(source.to_summary().status, VolumeState::SnapshotMode);
    }

    #[test]
    fn syntax_normalization_folds_dot_segments_and_requires_absolute_drive_paths() {
        assert_eq!(
            normalize_folder_root_syntax(Path::new(r"c:\Data\..\Data\.")).unwrap(),
            r"C:\Data"
        );
        assert_eq!(
            normalize_folder_root_syntax(Path::new(r"C:\\a//b/")).unwrap(),
            r"C:\a\b"
        );
        assert_eq!(
            normalize_folder_root_syntax(Path::new(r"\\?\C:\Data")).unwrap(),
            r"C:\Data"
        );
        assert_eq!(
            normalize_folder_root_syntax(Path::new(r"C:\")).unwrap(),
            r"C:\"
        );
        assert_eq!(
            normalize_folder_root_syntax(Path::new(r"C:foo")).unwrap_err(),
            "folder source must be an absolute drive path"
        );
        assert_eq!(
            normalize_folder_root_syntax(Path::new(r"\\server\share")).unwrap_err(),
            "folder source must be a local drive path"
        );
    }

    fn test_property_handles() -> PropertyRefreshHandles {
        PropertyRefreshHandles {
            tables: Arc::new(RwLock::new(PropertySideTables::new(true))),
            refresh: Arc::new(Mutex::new(
                super::super::property_refresh::PropertyRefresh::default(),
            )),
            spawner: Arc::new(Mutex::new(None)),
        }
    }

    #[test]
    fn scan_overflow_retries_once_across_reinstalls() {
        let dir = tempdir().unwrap();
        let id = SourceId(2001);
        let mut old = FolderSource::new(id, dir.path()).unwrap();
        old.begin_scan();
        old.apply_folder_events(&[FolderWatchEvent::Overflow], None, 0);
        let sources = Arc::new(RwLock::new(HashMap::from([(id, old)])));
        let property_handles = test_property_handles();
        let journal = Arc::new(Mutex::new(IndexJournal::new(true)));
        let overflow_entries = |journal: &IndexJournal| {
            journal
                .query(0, 100)
                .iter()
                .filter(|entry| entry.kind == JournalChangeKind::OverflowRescan)
                .count()
        };

        let scanned = FolderSource::new(id, dir.path()).unwrap();
        assert!(install_scanned_source(
            &sources,
            &property_handles,
            &journal,
            id,
            scanned,
            1
        ));
        assert_eq!(overflow_entries(&journal.lock().unwrap()), 1);

        {
            let mut folders = sources.write().unwrap();
            let source = folders.get_mut(&id).unwrap();
            source.begin_scan();
            source.apply_folder_events(&[FolderWatchEvent::Overflow], None, 0);
        }
        let scanned = FolderSource::new(id, dir.path()).unwrap();
        assert!(!install_scanned_source(
            &sources,
            &property_handles,
            &journal,
            id,
            scanned,
            2
        ));
        assert_eq!(overflow_entries(&journal.lock().unwrap()), 1);
    }

    #[test]
    fn installing_a_scan_adopts_exclusions_changed_while_it_ran() {
        let dir = tempdir().unwrap();
        let skipped = dir.path().join("skip.txt");
        fs::write(&skipped, b"x").unwrap();
        let id = SourceId(2100);
        let mut old = FolderSource::new(id, dir.path()).unwrap();
        old.set_excluded_paths(&[skipped.to_string_lossy().into_owned()]);
        let scanned = FolderSource::new(id, dir.path()).unwrap();
        let sources = Arc::new(RwLock::new(HashMap::from([(id, old)])));
        let property_handles = test_property_handles();
        let journal = Arc::new(Mutex::new(IndexJournal::new(true)));

        assert!(install_scanned_source(
            &sources,
            &property_handles,
            &journal,
            id,
            scanned,
            1
        ));
        let installed = sources.read().unwrap();
        let source = installed.get(&id).unwrap();
        assert!(
            source
                .exclusion_rules
                .excludes(&ExclusionPath::new(&skipped.to_string_lossy()))
        );
    }

    #[test]
    fn parse_notify_buffer_accepts_single_character_14_byte_record() {
        let mut buf = Vec::with_capacity(14);
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&FILE_ACTION_ADDED.to_le_bytes());
        buf.extend_from_slice(&2u32.to_le_bytes());
        buf.extend_from_slice(&u16::from(b'a').to_le_bytes());

        let events = parse_notify_buffer(Path::new(r"C:\Watched"), &buf);
        assert_eq!(
            events,
            vec![FolderWatchEvent::Added(PathBuf::from(r"C:\Watched\a"))]
        );
    }

    #[test]
    fn directory_rename_into_scope_and_type_replacement_report_property_work() {
        let dir = tempdir().unwrap();
        let mut source = FolderSource::new(SourceId(2200), dir.path()).unwrap();
        let canonical_dir = PathBuf::from(source.display_root());
        let sub = canonical_dir.join("bundle");
        let child = sub.join("track.png");
        fs::create_dir_all(&sub).unwrap();
        fs::write(&child, b"png").unwrap();

        source.rescan(&[]).unwrap();
        let child_frn = source
            .records()
            .iter()
            .find(|r| source.arena().get_name(r.name_offset, r.name_len) == "track.png")
            .unwrap()
            .frn;

        fs::remove_dir_all(&sub).unwrap();
        fs::write(&sub, b"now a file").unwrap();
        let replaced = source.apply_folder_events(&[FolderWatchEvent::Added(sub.clone())], None, 1);
        assert!(
            replaced.changed_records.contains(&child_frn),
            "descendant FRN must be emitted for property slot cleanup: {:?}",
            replaced.changed_records
        );

        let hidden = canonical_dir.join("ignored_dir");
        let shown = canonical_dir.join("shown_dir");
        fs::create_dir_all(&shown).unwrap();
        fs::write(shown.join("cover.png"), b"png").unwrap();
        source.set_excluded_paths(&["ignored_dir".to_string()]);
        let renamed = source.apply_folder_events(
            &[FolderWatchEvent::Renamed {
                old_path: hidden,
                new_path: shown,
            }],
            None,
            2,
        );
        assert!(renamed.needs_rescan);
    }

    fn live_names(source: &FolderSource, order: &[u32]) -> Vec<String> {
        order
            .iter()
            .filter_map(|&idx| {
                let record = &source.records()[idx as usize];
                (!record.is_tombstone()).then(|| {
                    source
                        .arena()
                        .get_name(record.name_offset, record.name_len)
                        .to_string()
                })
            })
            .collect()
    }

    #[test]
    fn presorted_columns_follow_incremental_events_without_drift() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("delta.txt"), "12345").unwrap();
        fs::write(root.join("beta.log"), "12345678").unwrap();
        fs::write(root.join("alpha.txt"), "123").unwrap();
        let mut source = FolderSource::new(SourceId(2400), root).unwrap();
        source.rescan(&[]).unwrap();

        source.ensure_presorted_column(SortColumn::Name);
        let names = live_names(&source, source.presorted_order(SortColumn::Name).unwrap());
        assert_eq!(names, ["alpha.txt", "beta.log", "delta.txt", "sub"]);

        fs::write(source.root_path.join("aaa.txt"), "x").unwrap();
        fs::remove_file(source.root_path.join("delta.txt")).unwrap();
        let outcome = source.apply_folder_events(
            &[
                FolderWatchEvent::Added(source.root_path.join("aaa.txt")),
                FolderWatchEvent::Removed(source.root_path.join("delta.txt")),
            ],
            None,
            0,
        );
        assert!(
            !outcome.changed_records.is_empty(),
            "events addressed under the canonical root must apply in place"
        );
        assert!(!outcome.needs_rescan);
        source.ensure_presorted_column(SortColumn::Name);
        let names = live_names(&source, source.presorted_order(SortColumn::Name).unwrap());
        assert_eq!(names, ["aaa.txt", "alpha.txt", "beta.log", "sub"]);

        source.ensure_presorted_column(SortColumn::Size);
        fs::write(source.root_path.join("sub").join("inner.txt"), "abcdefgh").unwrap();
        let outcome = source.apply_folder_events(
            &[FolderWatchEvent::Added(
                source.root_path.join("sub").join("inner.txt"),
            )],
            None,
            1,
        );
        assert!(!outcome.changed_records.is_empty());
        assert!(!outcome.needs_rescan);
        source.ensure_presorted_column(SortColumn::Size);
        let by_size: Vec<(u64, String)> = source
            .presorted_order(SortColumn::Size)
            .unwrap()
            .iter()
            .filter_map(|&idx| {
                let record = &source.records()[idx as usize];
                (!record.is_tombstone()).then(|| {
                    (
                        record.size,
                        source
                            .arena()
                            .get_name(record.name_offset, record.name_len)
                            .to_string(),
                    )
                })
            })
            .collect();
        assert_eq!(
            by_size,
            [
                (1, "aaa.txt".to_string()),
                (3, "alpha.txt".to_string()),
                (8, "beta.log".to_string()),
                (8, "inner.txt".to_string()),
                (8, "sub".to_string()),
            ],
            "the size column merges the appended file and its resized ancestor"
        );
    }

    #[test]
    fn presorted_date_created_and_extension_follow_folder_events() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("beta.log"), "12345678").unwrap();
        fs::write(root.join("alpha.txt"), "123").unwrap();
        fs::write(root.join("gamma.TXT"), "12345").unwrap();
        let mut source = FolderSource::new(SourceId(2401), root).unwrap();
        source.rescan(&[]).unwrap();

        let live_names = |source: &FolderSource, order: &[u32]| {
            order
                .iter()
                .filter_map(|&idx| {
                    let record = &source.records()[idx as usize];
                    (!record.is_tombstone()).then(|| {
                        source
                            .arena()
                            .get_name(record.name_offset, record.name_len)
                            .to_string()
                    })
                })
                .collect::<Vec<_>>()
        };

        source.ensure_presorted_column(SortColumn::Extension);
        assert_eq!(
            live_names(
                &source,
                source.presorted_order(SortColumn::Extension).unwrap()
            ),
            ["beta.log", "alpha.txt", "gamma.TXT"]
        );

        source.ensure_presorted_column(SortColumn::DateCreated);
        let created_order = source
            .presorted_order(SortColumn::DateCreated)
            .unwrap()
            .to_vec();
        let reference = {
            let view = source.view();
            let disabled = cairn_core::property_store::PropertySideTables::disabled();
            let ctx = view.sort_context(Some(&disabled));
            let mut indices: Vec<u32> = (0..view.records.len() as u32).collect();
            cairn_core::sort::sort_indices_with_spec(
                &mut indices,
                &ctx,
                &cairn_core::sort::SortSpec::single(
                    SortColumn::DateCreated,
                    cairn_core::SortDirection::Ascending,
                ),
                &cairn_core::engine::CancellationToken::new(),
            );
            indices
        };
        assert_eq!(created_order, reference);

        fs::write(root.join("aaa.md"), "x").unwrap();
        let outcome =
            source.apply_folder_events(&[FolderWatchEvent::Added(root.join("aaa.md"))], None, 1);
        assert!(!outcome.changed_records.is_empty());
        assert!(!outcome.needs_rescan);
        source.ensure_presorted_column(SortColumn::Extension);
        assert_eq!(
            live_names(
                &source,
                source.presorted_order(SortColumn::Extension).unwrap()
            ),
            ["beta.log", "aaa.md", "alpha.txt", "gamma.TXT"]
        );
    }
    #[test]
    fn rescan_aggregates_directory_sizes_like_the_volume_index() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub").join("inner.txt"), "abcdefgh").unwrap();
        fs::write(root.join("top.txt"), "123").unwrap();
        let mut source = FolderSource::new(SourceId(2500), root).unwrap();
        source.rescan(&[]).unwrap();

        let sub = source
            .records()
            .iter()
            .find(|record| source.arena().get_name(record.name_offset, record.name_len) == "sub")
            .unwrap();
        assert_eq!(sub.size, 8, "the directory aggregates its descendants");
    }

    #[test]
    fn folder_events_with_dot_segments_match_the_canonical_root() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("a.txt"), "x").unwrap();
        let mut source = FolderSource::new(SourceId(1000), root).unwrap();
        source.rescan(&[]).unwrap();
        std::fs::write(root.join("b.txt"), "y").unwrap();
        let outcome = source.apply_folder_events(
            &[FolderWatchEvent::Added(root.join("sub/../b.txt"))],
            None,
            1,
        );
        assert!(!outcome.changed_records.is_empty());
        assert!(!outcome.needs_rescan);
        let outcome = source.apply_folder_events(
            &[FolderWatchEvent::Removed(root.join("sub/../b.txt"))],
            None,
            1,
        );
        assert!(!outcome.changed_records.is_empty());
        assert!(!outcome.needs_rescan);
        assert!(
            !source
                .records()
                .iter()
                .filter(|record| !record.is_tombstone())
                .any(
                    |record| source.arena().get_name(record.name_offset, record.name_len)
                        == "b.txt"
                )
        );
    }

    #[test]
    fn folder_renamed_events_with_dot_segments_retire_the_old_name() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("b.txt"), "y").unwrap();
        let mut source = FolderSource::new(SourceId(1000), root).unwrap();
        source.rescan(&[]).unwrap();
        std::fs::rename(root.join("b.txt"), root.join("c.txt")).unwrap();
        let outcome = source.apply_folder_events(
            &[FolderWatchEvent::Renamed {
                old_path: root.join("sub/../b.txt"),
                new_path: root.join("sub/../c.txt"),
            }],
            None,
            1,
        );
        assert!(!outcome.changed_records.is_empty());
        assert!(!outcome.needs_rescan);
        let live_names: Vec<&str> = source
            .records()
            .iter()
            .filter(|record| !record.is_tombstone())
            .map(|record| source.arena().get_name(record.name_offset, record.name_len))
            .collect();
        assert!(live_names.contains(&"c.txt"));
        assert!(!live_names.contains(&"b.txt"));
    }
    #[cfg(windows)]
    #[test]
    fn folder_events_keep_leaf_symlinks_under_the_root() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let outside = dir.path().join("outside.txt");
        std::fs::write(&outside, "outside").unwrap();
        std::fs::write(root.join("a.txt"), "x").unwrap();
        let mut source = FolderSource::new(SourceId(1000), &root).unwrap();
        source.rescan(&[]).unwrap();
        let link = root.join("linked.txt");
        if let Err(error) = std::os::windows::fs::symlink_file(&outside, &link) {
            let ci = std::env::var("CI")
                .map(|value| {
                    let trimmed = value.trim();
                    !trimmed.is_empty() && trimmed != "false" && trimmed != "0"
                })
                .unwrap_or(false);
            if ci {
                panic!("symlink creation failed in CI: {error}");
            }
            eprintln!("skipping leaf symlink test: {error}");
            return;
        }
        let outcome = source.apply_folder_events(&[FolderWatchEvent::Added(link)], None, 1);
        assert!(!outcome.changed_records.is_empty());
        let names: Vec<&str> = source
            .records()
            .iter()
            .filter(|record| !record.is_tombstone())
            .map(|record| source.arena().get_name(record.name_offset, record.name_len))
            .collect();
        assert!(
            names.contains(&"linked.txt"),
            "the leaf symlink must be recorded under its own name: {names:?}"
        );
        assert!(
            !names.contains(&"outside.txt"),
            "the leaf symlink target must not be resolved into the root: {names:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn folder_events_retire_records_when_a_parent_becomes_an_outside_junction() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("root");
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("file.txt"), "x").unwrap();
        let mut source = FolderSource::new(SourceId(1000), &root).unwrap();
        source.rescan(&[]).unwrap();
        let outside_dir = dir.path().join("outside");
        std::fs::create_dir_all(&outside_dir).unwrap();
        std::fs::write(outside_dir.join("other.txt"), "outside").unwrap();
        std::fs::remove_dir_all(&sub).unwrap();
        if let Err(error) = std::os::windows::fs::symlink_dir(&outside_dir, &sub) {
            let ci = std::env::var("CI")
                .map(|value| {
                    let trimmed = value.trim();
                    !trimmed.is_empty() && trimmed != "false" && trimmed != "0"
                })
                .unwrap_or(false);
            if ci {
                panic!("symlink creation failed in CI: {error}");
            }
            eprintln!("skipping junction escape test: {error}");
            return;
        }
        let event_sub = source.root_path.join("sub");
        let outcome = source.apply_folder_events(
            &[
                FolderWatchEvent::Removed(event_sub.join("file.txt")),
                FolderWatchEvent::Added(event_sub.join("other.txt")),
            ],
            None,
            1,
        );
        assert!(
            outcome.needs_rescan,
            "an escaping parent must converge through a rescan"
        );
        assert!(
            !outcome.changed_records.is_empty(),
            "the stale record under the replaced parent must be retired"
        );
        let live_names: Vec<&str> = source
            .records()
            .iter()
            .filter(|record| !record.is_tombstone())
            .map(|record| source.arena().get_name(record.name_offset, record.name_len))
            .collect();
        assert!(
            !live_names.contains(&"file.txt"),
            "the stale record must not stay live: {live_names:?}"
        );
        assert!(
            !live_names.contains(&"other.txt"),
            "the outside target must not be recorded: {live_names:?}"
        );
    }

    #[test]
    fn unchanged_or_untracked_folder_events_report_no_mutation() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("stable.txt");
        std::fs::write(&file, "same").unwrap();
        let mut source = FolderSource::new(SourceId(1000), dir.path()).unwrap();
        source.rescan(&[]).unwrap();

        let noop_modify =
            source.apply_folder_events(&[FolderWatchEvent::Modified(file.clone())], None, 2);
        assert!(
            !noop_modify.mutated,
            "re-delivering Modified with identical metadata must not trigger a live table refresh"
        );
        assert_eq!(
            noop_modify.changed_records.len(),
            1,
            "identical-metadata Modified still queues content/property re-check for same-size rewrites"
        );

        let untracked_remove = source.apply_folder_events(
            &[FolderWatchEvent::Removed(dir.path().join("ghost.txt"))],
            None,
            3,
        );
        assert!(
            !untracked_remove.mutated,
            "removing an untracked path must not report mutation"
        );

        let untracked_rename = source.apply_folder_events(
            &[FolderWatchEvent::Renamed {
                old_path: dir.path().join("ghost_a.txt"),
                new_path: dir.path().join("ghost_b.txt"),
            }],
            None,
            4,
        );
        assert!(
            !untracked_rename.mutated,
            "renaming between untracked paths must not report mutation"
        );
    }
}

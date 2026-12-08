// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::{BatchOutcome, ContentCommand};
use cairn_protocol::status::{ContentIndexState, ContentIndexTask};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::config::ServiceConfig;
use crate::exclusion::{ExcludedRoots, ExclusionPath, ExclusionRules};
use crate::sync_engine::folder_source::FolderSource;
use crate::sync_engine::volume_index::RefreshedRecordMetadata;
use crate::sync_engine::{MultiVolumeEngine, VolumeIndex};
use cairn_core::arena::NamePool;
use cairn_core::model::FileRecord;
use cairn_core::property_store::{FOLDER_SOURCE_ID_BASE, SourceId};

const CONTENT_BATCH_SIZE: usize = 500;
const CONTENT_SCAN_CHUNK: usize = 2_000;

pub(super) struct ContentRules<'a> {
    cfg: &'a ServiceConfig,
    excluded: ExclusionRules,
    content_excluded: ExclusionRules,
    self_roots: ExcludedRoots,
}

impl<'a> ContentRules<'a> {
    pub(super) fn new(cfg: &'a ServiceConfig, self_data_dirs: &[PathBuf]) -> Self {
        Self {
            cfg,
            excluded: ExclusionRules::parse(&cfg.excluded_paths),
            content_excluded: ExclusionRules::parse(&cfg.content_excluded_paths),
            self_roots: ExcludedRoots::new(self_data_dirs),
        }
    }

    fn excludes(&self, path: &str) -> bool {
        if self.self_roots.excludes(path) {
            return true;
        }
        if self.excluded.is_empty() && self.content_excluded.is_empty() {
            return false;
        }
        let path = ExclusionPath::new(path);
        self.excluded.excludes(&path) || self.content_excluded.excludes(&path)
    }
}

impl MultiVolumeEngine {
    fn count_eligible(&self, rules: &ContentRules<'_>) -> u64 {
        let from_volumes = {
            let volumes = self.volumes.read().unwrap();
            volumes
                .values()
                .map(|volume| {
                    (0..volume.records().len())
                        .filter(|&index| self.content_task(volume, index, rules).is_some())
                        .count() as u64
                })
                .sum::<u64>()
        };
        let folders = self.folder_sources.read().unwrap();
        from_volumes
            + folders
                .values()
                .map(|folder| {
                    (0..folder.records().len())
                        .filter(|&index| self.folder_content_task(folder, index, rules).is_some())
                        .count() as u64
                })
                .sum::<u64>()
    }

    fn content_eligible_record(record: &FileRecord, arena: &NamePool, cfg: &ServiceConfig) -> bool {
        if record.is_tombstone()
            || record.is_dir()
            || record.is_reparse_point()
            || record.size > cfg.content_index_max_bytes
        {
            return false;
        }
        let ext = arena.get_ext(record.name_offset, record.name_len, record.ext_offset);
        let ext = ext.trim_start_matches('.').to_ascii_lowercase();
        cfg.content_index_extensions
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&ext))
    }

    fn content_eligible(volume: &VolumeIndex, index: usize, cfg: &ServiceConfig) -> bool {
        volume
            .records()
            .get(index)
            .is_some_and(|record| Self::content_eligible_record(record, volume.arena(), cfg))
    }

    fn record_path(volume: &VolumeIndex, index: usize) -> String {
        volume.path_cache().get_full_path(
            volume.records(),
            volume.arena(),
            volume.drive_letter,
            index as u32,
        )
    }

    pub(super) fn content_task(
        &self,
        volume: &VolumeIndex,
        index: usize,
        rules: &ContentRules<'_>,
    ) -> Option<ContentIndexTask> {
        if !Self::content_eligible(volume, index, rules.cfg) {
            return None;
        }
        let rec = &volume.records()[index];
        let path = Self::record_path(volume, index);
        if rules.excludes(&path) {
            return None;
        }
        Some(ContentIndexTask {
            volume_id: rec.volume_id as u64,
            frn: rec.frn,
            size: rec.size,
            modified_ts: rec.modified_ts,
            path,
        })
    }

    fn folder_record_path(folder: &FolderSource, index: usize) -> String {
        folder.path_cache().get_full_path_with_root(
            folder.records(),
            folder.arena(),
            &folder.root_prefix,
            index as u32,
        )
    }

    pub(super) fn folder_content_task(
        &self,
        folder: &FolderSource,
        index: usize,
        rules: &ContentRules<'_>,
    ) -> Option<ContentIndexTask> {
        let rec = folder.records().get(index)?;
        if !Self::content_eligible_record(rec, folder.arena(), rules.cfg) {
            return None;
        }
        let path = Self::folder_record_path(folder, index);
        if rules.excludes(&path) {
            return None;
        }
        Some(ContentIndexTask {
            volume_id: folder.content_volume_id(),
            frn: rec.frn,
            size: rec.size,
            modified_ts: rec.modified_ts,
            path,
        })
    }

    fn next_content_batch(
        &self,
        drive: char,
        start: usize,
        rules: &ContentRules<'_>,
    ) -> (Vec<ContentIndexTask>, usize) {
        let volumes = self.volumes.read().unwrap();
        let Some(volume) = volumes.get(&drive) else {
            return (Vec::new(), start);
        };
        let end = (start + CONTENT_SCAN_CHUNK).min(volume.records().len());
        let mut tasks = Vec::new();
        let mut cursor = start;
        while cursor < end && tasks.len() < CONTENT_BATCH_SIZE {
            if let Some(task) = self.content_task(volume, cursor, rules) {
                tasks.push(task);
            }
            cursor += 1;
        }
        (tasks, cursor)
    }

    fn next_folder_content_batch(
        &self,
        source_id: SourceId,
        start: usize,
        rules: &ContentRules<'_>,
    ) -> (Vec<ContentIndexTask>, usize) {
        let mut folders = self.folder_sources.write().unwrap();
        let Some(folder) = folders.get_mut(&source_id) else {
            return (Vec::new(), start);
        };
        let end = (start + CONTENT_SCAN_CHUNK).min(folder.records().len());
        let mut tasks = Vec::new();
        let mut cursor = start;
        while cursor < end && tasks.len() < CONTENT_BATCH_SIZE {
            if let Some(task) = self.folder_content_task(folder, cursor, rules) {
                tasks.push(task);
            }
            cursor += 1;
        }
        let batched_frns: Vec<u64> = tasks.iter().map(|task| task.frn).collect();
        folder.clear_pending_content_changes_for(&batched_frns);
        (tasks, cursor)
    }

    pub(super) fn changed_content_tasks(
        &self,
        changes: &HashMap<char, HashSet<u64>>,
        rules: &ContentRules<'_>,
    ) -> (Vec<ContentIndexTask>, Vec<(u64, u64)>) {
        let volumes = self.volumes.read().unwrap();
        let mut tasks = Vec::new();
        let mut deletions = HashSet::new();
        for (drive, frns) in changes {
            let Some(volume) = volumes.get(drive) else {
                continue;
            };
            for frn in frns {
                let Some(indices) = volume.record_indices_for_frn(*frn) else {
                    continue;
                };
                for &index in indices {
                    let index = index as usize;
                    if rules.self_roots.excludes(&Self::record_path(volume, index)) {
                        continue;
                    }
                    match self.content_task(volume, index, rules) {
                        Some(task) => tasks.push(task),
                        None => {
                            deletions.insert((volume.content_volume_id(), *frn));
                        }
                    }
                }
            }
        }
        (tasks, deletions.into_iter().collect())
    }

    pub(super) fn drain_pending_folder_content_changes(
        &self,
    ) -> (
        HashMap<SourceId, HashSet<u64>>,
        HashMap<SourceId, HashSet<u64>>,
    ) {
        let mut changes: HashMap<SourceId, HashSet<u64>> = HashMap::new();
        let mut deletions: HashMap<SourceId, HashSet<u64>> = HashMap::new();
        let mut folders = self.folder_sources.write().unwrap();
        for (&sid, folder) in folders.iter_mut() {
            let changed = folder.flush_pending_content_changes();
            if !changed.is_empty() {
                changes.insert(sid, changed);
            }
            let deleted = folder.flush_pending_content_deletions();
            if !deleted.is_empty() {
                deletions.insert(sid, deleted);
            }
        }
        (changes, deletions)
    }

    fn refresh_folder_pending_metadata(&self, changes: &HashMap<SourceId, HashSet<u64>>) -> bool {
        let mut pending: Vec<(SourceId, u32, u64, String)> = Vec::new();
        {
            let folders = self.folder_sources.read().unwrap();
            for (sid, frns) in changes {
                let Some(folder) = folders.get(sid) else {
                    continue;
                };
                for frn in frns {
                    let Some(indices) = folder.record_indices_for_frn(*frn) else {
                        continue;
                    };
                    for &index in indices {
                        if folder.records()[index as usize].is_tombstone() {
                            continue;
                        }
                        let path = Self::folder_record_path(folder, index as usize);
                        pending.push((*sid, index, *frn, path));
                    }
                }
            }
        }
        if pending.is_empty() {
            return false;
        }
        let updates: Vec<(SourceId, RefreshedRecordMetadata, String)> = pending
            .into_iter()
            .filter_map(|(sid, index, frn, path)| {
                let metadata = std::fs::symlink_metadata(&path).ok()?;
                let (is_dir, _) = directory_and_reparse(&metadata);
                Some((
                    sid,
                    RefreshedRecordMetadata {
                        index,
                        frn,
                        size: if is_dir { 0 } else { metadata.len() },
                        created_ts: crate::filetime::system_time_to_filetime(metadata.created()),
                        modified_ts: crate::filetime::system_time_to_filetime(metadata.modified()),
                        win32_attributes:
                            crate::sync_engine::folder_source::metadata_win32_attributes(&metadata),
                    },
                    path,
                ))
            })
            .collect();
        let mut folders = self.folder_sources.write().unwrap();
        let mut any_changed = false;
        for (sid, update, path) in updates {
            if let Some(folder) = folders.get_mut(&sid) {
                any_changed |= folder
                    .apply_refreshed_record_metadata_checked(update, &path)
                    .changed();
            }
        }
        any_changed
    }

    pub(super) fn changed_folder_content_tasks(
        &self,
        changes: &HashMap<SourceId, HashSet<u64>>,
        rules: &ContentRules<'_>,
    ) -> (Vec<ContentIndexTask>, Vec<(u64, u64)>) {
        let folders = self.folder_sources.read().unwrap();
        let mut tasks = Vec::new();
        let mut deletions = HashSet::new();
        for (sid, frns) in changes {
            let Some(folder) = folders.get(sid) else {
                for frn in frns {
                    deletions.insert((u64::from(sid.0), *frn));
                }
                continue;
            };
            for frn in frns {
                let Some(indices) = folder.record_indices_for_frn(*frn) else {
                    deletions.insert((folder.content_volume_id(), *frn));
                    continue;
                };
                for &index in indices {
                    let index = index as usize;
                    if rules
                        .self_roots
                        .excludes(&Self::folder_record_path(folder, index))
                    {
                        continue;
                    }
                    match self.folder_content_task(folder, index, rules) {
                        Some(task) => tasks.push(task),
                        None => {
                            deletions.insert((folder.content_volume_id(), *frn));
                        }
                    }
                }
            }
        }
        (tasks, deletions.into_iter().collect())
    }

    pub(super) fn collect_folder_content_delta(
        &self,
        rules: &ContentRules<'_>,
    ) -> (Vec<ContentIndexTask>, Vec<(u64, u64)>, bool) {
        let (changes, deletions_by_source) = self.drain_pending_folder_content_changes();
        let metadata_changed = self.refresh_folder_pending_metadata(&changes);
        let (present, live_by_source): (HashSet<SourceId>, HashMap<SourceId, HashSet<u64>>) = {
            let folders = self.folder_sources.read().unwrap();
            (
                folders.keys().copied().collect(),
                folders
                    .iter()
                    .map(|(sid, folder)| (*sid, folder.live_frns()))
                    .collect(),
            )
        };
        let removed = self
            .content_pipeline
            .unlive_folder_document_deletions(&present, &live_by_source);
        let (tasks, ineligible) = self.changed_folder_content_tasks(&changes, rules);
        let mut pending: HashSet<(u64, u64)> = ineligible.into_iter().collect();
        pending.extend(removed);
        for (sid, frns) in deletions_by_source {
            for frn in frns {
                pending.insert((u64::from(sid.0), frn));
            }
        }
        let deletions = self.resolve_content_deletions(pending, rules);
        (tasks, deletions, metadata_changed)
    }

    pub(super) fn drain_pending_content_deletions(&self) -> HashSet<(u64, u64)> {
        let mut lock = self.volumes.write().unwrap();
        lock.values_mut()
            .flat_map(VolumeIndex::flush_pending_content_deletions)
            .collect()
    }

    pub(super) fn resolve_content_deletions(
        &self,
        pending: HashSet<(u64, u64)>,
        rules: &ContentRules<'_>,
    ) -> Vec<(u64, u64)> {
        let volumes = self.volumes.read().unwrap();
        let folders = self.folder_sources.read().unwrap();
        let mut out: Vec<(u64, u64)> = pending
            .into_iter()
            .filter(|(volume_id, frn)| {
                if *volume_id >= u64::from(FOLDER_SOURCE_ID_BASE) {
                    let Ok(sid_raw) = u32::try_from(*volume_id) else {
                        return true;
                    };
                    let Some(folder) = folders.get(&SourceId(sid_raw)) else {
                        return true;
                    };
                    if folder.record_indices_for_frn(*frn).is_some_and(|indices| {
                        indices.iter().all(|&index| {
                            rules
                                .self_roots
                                .excludes(&Self::folder_record_path(folder, index as usize))
                        })
                    }) {
                        return false;
                    }
                    return !folder.record_indices_for_frn(*frn).is_some_and(|indices| {
                        indices.iter().any(|&index| {
                            self.folder_content_task(folder, index as usize, rules)
                                .is_some()
                        })
                    });
                }
                let Some(volume) = volumes
                    .values()
                    .find(|volume| volume.content_volume_id() == *volume_id)
                else {
                    return true;
                };
                if volume.record_indices_for_frn(*frn).is_some_and(|indices| {
                    indices.iter().all(|&index| {
                        rules
                            .self_roots
                            .excludes(&Self::record_path(volume, index as usize))
                    })
                }) {
                    return false;
                }
                !volume.record_indices_for_frn(*frn).is_some_and(|indices| {
                    indices
                        .iter()
                        .any(|&index| self.content_task(volume, index as usize, rules).is_some())
                })
            })
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    pub fn drain_pending_data_changes(&self) -> HashMap<char, HashSet<u64>> {
        let mut result = HashMap::new();
        let mut lock = self.volumes.write().unwrap();
        for (&drive, vol) in lock.iter_mut() {
            let changes = vol.flush_pending_data_changes();
            if !changes.is_empty() {
                result.insert(drive, changes);
            }
        }
        result
    }

    fn refresh_pending_metadata(&self, changes: &HashMap<char, HashSet<u64>>) -> bool {
        let mut pending: Vec<(char, u32, u64, String)> = Vec::new();
        {
            let lock = self.volumes.read().unwrap();
            for (drive, frns) in changes {
                let Some(volume) = lock.get(drive) else {
                    continue;
                };
                for frn in frns {
                    let Some(indices) = volume.record_indices_for_frn(*frn) else {
                        continue;
                    };
                    for &index in indices {
                        let record = &volume.records()[index as usize];
                        if record.is_tombstone() {
                            continue;
                        }
                        let path = volume.path_cache().get_full_path(
                            volume.records(),
                            volume.arena(),
                            *drive,
                            index,
                        );
                        pending.push((*drive, index, *frn, path));
                    }
                }
            }
        }
        if pending.is_empty() {
            return false;
        }

        struct RefreshedMetadata {
            drive: char,
            metadata: RefreshedRecordMetadata,
        }

        let updates: Vec<RefreshedMetadata> = pending
            .into_iter()
            .filter_map(|(drive, index, frn, path)| {
                let metadata = std::fs::symlink_metadata(path).ok()?;
                let (is_dir, _) = directory_and_reparse(&metadata);
                Some(RefreshedMetadata {
                    drive,
                    metadata: RefreshedRecordMetadata {
                        index,
                        frn,
                        size: if is_dir { 0 } else { metadata.len() },
                        created_ts: crate::filetime::system_time_to_filetime(metadata.created()),
                        modified_ts: crate::filetime::system_time_to_filetime(metadata.modified()),
                        win32_attributes:
                            crate::sync_engine::folder_source::metadata_win32_attributes(&metadata),
                    },
                })
            })
            .collect();

        let mut any_updated = false;
        let mut lock = self.volumes.write().unwrap();
        for update in updates {
            let Some(volume) = lock.get_mut(&update.drive) else {
                continue;
            };
            any_updated |= volume.apply_refreshed_metadata(update.metadata);
        }
        for volume in lock.values_mut() {
            volume.ensure_directory_sizes();
        }
        any_updated
    }

    pub fn process_pending_data_changes(&self) {
        if self.process_pending_data_changes_inner() {
            self.bump_index_revision();
        }
    }

    pub(crate) fn process_pending_data_changes_inner(&self) -> bool {
        let changes_by_drive = self.drain_pending_data_changes();
        let pending_deletions = self.drain_pending_content_deletions();
        let folder_pending = self
            .folder_sources
            .read()
            .unwrap()
            .values()
            .any(FolderSource::has_pending_content_changes);
        let present: HashSet<SourceId> = self
            .folder_sources
            .read()
            .unwrap()
            .keys()
            .copied()
            .collect();
        let removed_folder_deletions = self
            .content_pipeline
            .removed_folder_document_deletions(&present);
        if changes_by_drive.is_empty()
            && pending_deletions.is_empty()
            && !folder_pending
            && removed_folder_deletions.is_empty()
        {
            return false;
        }

        let metadata_updated = if !changes_by_drive.is_empty() {
            self.refresh_pending_metadata(&changes_by_drive)
        } else {
            false
        };

        let cfg = self.config.read().unwrap().clone();
        if !cfg.content_index_enabled {
            return metadata_updated;
        }
        if matches!(
            self.content_index_status().state,
            ContentIndexState::Disabled | ContentIndexState::Error(_)
        ) {
            return metadata_updated;
        }

        let rules = ContentRules::new(&cfg, &self.self_data_dirs);
        let (mut tasks, ineligible) = self.changed_content_tasks(&changes_by_drive, &rules);
        let (folder_tasks, folder_deletions, folder_metadata_updated) =
            self.collect_folder_content_delta(&rules);
        let metadata_updated = metadata_updated || folder_metadata_updated;
        tasks.extend(folder_tasks);
        let mut pending = pending_deletions;
        pending.extend(ineligible);
        pending.extend(folder_deletions);
        let deletions = self.resolve_content_deletions(pending, &rules);
        if tasks.is_empty() && deletions.is_empty() {
            return metadata_updated;
        }
        self.send_content_command(ContentCommand::IndexChanges { tasks, deletions });
        metadata_updated
    }
}

impl MultiVolumeEngine {
    pub(super) fn run_full_backfill(&self) {
        self.run_full_backfill_with(&super::worker_process::SubprocessWorkerPort::new(self));
    }

    fn run_backfill_batches<F>(
        &self,
        port: &dyn super::worker_process::WorkerProcessPort,
        total: u64,
        processed: &mut u64,
        cleared: &mut bool,
        mut next_batch: F,
    ) -> bool
    where
        F: FnMut(usize) -> (Vec<ContentIndexTask>, usize),
    {
        let mut start = 0usize;
        loop {
            if self.content_pipeline.is_cancelled() {
                self.set_content_disabled();
                return false;
            }
            let (tasks, next) = next_batch(start);
            if tasks.is_empty() {
                if next <= start {
                    return true;
                }
                start = next;
                continue;
            }
            let clear = !*cleared;
            match self.run_worker_batch_with(port, &tasks, &[], clear) {
                BatchOutcome::Completed(summary) => {
                    *cleared = true;
                    *processed += summary.processed;
                    self.content_pipeline.note_folder_documents(&tasks, &[]);
                    self.set_content_progress(*processed, total);
                }
                BatchOutcome::Cancelled => {
                    self.set_content_disabled();
                    return false;
                }
                BatchOutcome::Failed(failure) => {
                    self.set_content_error(failure.message);
                    return false;
                }
            }
            start = next;
        }
    }

    pub(super) fn run_full_backfill_with(
        &self,
        port: &dyn super::worker_process::WorkerProcessPort,
    ) {
        if !self.content_pipeline.reset_cancel() {
            self.set_content_disabled();
            return;
        }
        self.drop_content_searcher();
        self.remove_backfill_marker();
        self.cleanup_stale_content_files();

        let cfg = self.get_config();
        if !cfg.content_index_enabled {
            self.set_content_disabled();
            return;
        }

        let rules = ContentRules::new(&cfg, &self.self_data_dirs);
        let total = self.count_eligible(&rules);
        self.set_content_progress(0, total);
        self.content_pipeline.clear_folder_documents();

        let drives: Vec<char> = self.volumes.read().unwrap().keys().copied().collect();
        let mut processed = 0u64;
        let mut cleared = false;

        for drive in drives {
            if !self.run_backfill_batches(port, total, &mut processed, &mut cleared, |start| {
                self.next_content_batch(drive, start, &rules)
            }) {
                return;
            }
        }

        let folder_identities = self.folder_source_identities();
        let mut folder_ids: Vec<SourceId> = folder_identities
            .iter()
            .map(|(_, sid)| SourceId(*sid))
            .collect();
        folder_ids.sort();
        for source_id in folder_ids {
            if !self.run_backfill_batches(port, total, &mut processed, &mut cleared, |start| {
                self.next_folder_content_batch(source_id, start, &rules)
            }) {
                return;
            }
        }

        if !cleared {
            match self.run_worker_batch_with(port, &[], &[], true) {
                BatchOutcome::Completed(_) => {}
                BatchOutcome::Cancelled => {
                    self.set_content_disabled();
                    return;
                }
                BatchOutcome::Failed(failure) => {
                    self.set_content_error(failure.message);
                    return;
                }
            }
        }

        if self.content_pipeline.is_cancelled() {
            self.set_content_disabled();
            return;
        }
        self.reopen_content_index_ready();
        if self.folder_source_identities() != folder_identities {
            tracing::warn!(
                "Folder sources changed during backfill; the backfill marker was not written and the next start will rebuild"
            );
            return;
        }
        self.write_backfill_marker(&cfg, folder_identities);
    }

    pub(super) fn run_incremental(&self, tasks: &[ContentIndexTask], deletions: &[(u64, u64)]) {
        self.run_incremental_with(tasks, deletions, |tasks, deletions, clear| {
            self.run_worker_batch(tasks, deletions, clear)
        });
    }

    pub(super) fn run_incremental_with<F>(
        &self,
        tasks: &[ContentIndexTask],
        deletions: &[(u64, u64)],
        run_batch: F,
    ) where
        F: Fn(&[ContentIndexTask], &[(u64, u64)], bool) -> BatchOutcome,
    {
        if tasks.is_empty() && deletions.is_empty() {
            return;
        }
        let cfg = self.get_config();
        if !cfg.content_index_enabled {
            self.set_content_disabled();
            return;
        }
        if self.content_pipeline.is_cancelled() {
            self.drop_content_searcher();
            self.set_content_disabled();
            return;
        }

        if tasks.is_empty() {
            match run_batch(&[], deletions, false) {
                BatchOutcome::Completed(_) => {
                    self.content_pipeline.note_folder_documents(&[], deletions);
                }
                BatchOutcome::Cancelled => {
                    self.drop_content_searcher();
                    self.set_content_disabled();
                    return;
                }
                BatchOutcome::Failed(failure) => {
                    self.keep_last_content_snapshot(&failure.message);
                    return;
                }
            }
        } else {
            let chunk_count = tasks.len().div_ceil(CONTENT_BATCH_SIZE);
            for (chunk_index, chunk) in tasks.chunks(CONTENT_BATCH_SIZE).enumerate() {
                if self.content_pipeline.is_cancelled() {
                    self.drop_content_searcher();
                    self.set_content_disabled();
                    return;
                }
                let chunk_deletions = if chunk_index + 1 == chunk_count {
                    deletions
                } else {
                    &[]
                };
                match run_batch(chunk, chunk_deletions, false) {
                    BatchOutcome::Completed(_) => {
                        self.content_pipeline
                            .note_folder_documents(chunk, chunk_deletions);
                    }
                    BatchOutcome::Cancelled => {
                        self.drop_content_searcher();
                        self.set_content_disabled();
                        return;
                    }
                    BatchOutcome::Failed(failure) => {
                        self.keep_last_content_snapshot(&failure.message);
                        return;
                    }
                }
            }
        }

        self.flush_folder_document_seed(false);
        self.reopen_content_index_ready();
    }
}

fn directory_and_reparse(metadata: &std::fs::Metadata) -> (bool, bool) {
    #[cfg(windows)]
    {
        use cairn_ntfs::usn::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT};
        use std::os::windows::fs::MetadataExt;
        let attributes = metadata.file_attributes();
        (
            attributes & FILE_ATTRIBUTE_DIRECTORY != 0,
            attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0,
        )
    }
    #[cfg(not(windows))]
    {
        (metadata.is_dir(), metadata.file_type().is_symlink())
    }
}

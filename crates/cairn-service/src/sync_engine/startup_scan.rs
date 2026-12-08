// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::index_source::IndexSource;
use super::{MultiVolumeEngine, VolumeIndex};
use cairn_core::property_store::SourceId;
#[cfg(windows)]
use cairn_ntfs::usn::UsnChange;
use cairn_ntfs::volume_identity::enumerate_volumes;
use cairn_protocol::status::VolumeState;
use std::collections::HashSet;

#[cfg(windows)]
use super::journal_reconciliation::{
    ScannedVolumeOutcome, is_device_offline_win32_error, is_live_poll_trackable,
    live_scan_is_usable, open_journal_at_scan_start, reconcile_scanned_volume, save_scanned_index,
};
use crate::persistence;

const MAX_USN_REPLAY_BACKLOG_BYTES: i64 = 64 * 1024 * 1024;

#[cfg(windows)]
struct RescanGuard<'a> {
    active: &'a std::sync::Mutex<HashSet<char>>,
    drive: char,
}

#[cfg(windows)]
impl<'a> RescanGuard<'a> {
    fn acquire(active: &'a std::sync::Mutex<HashSet<char>>, drive: char) -> Result<Self, String> {
        let normalized = drive.to_ascii_uppercase();
        let mut guard = active.lock().unwrap();
        if !guard.insert(normalized) {
            return Err(format!("volume {drive}: rescan is already in progress"));
        }
        Ok(Self {
            active,
            drive: normalized,
        })
    }
}

#[cfg(windows)]
impl Drop for RescanGuard<'_> {
    fn drop(&mut self) {
        self.active.lock().unwrap().remove(&self.drive);
    }
}

impl MultiVolumeEngine {
    fn rescan_volumes_matching<F>(&self, predicate: F) -> usize
    where
        F: Fn(&VolumeIndex) -> bool,
    {
        let target_drives: Vec<char> = {
            let vols = self.volumes.read().unwrap();
            let cfg = self.config.read().unwrap();
            vols.values()
                .filter(|v| predicate(v))
                .map(|v| v.drive_letter)
                .filter(|&d| !cfg.is_drive_excluded(d))
                .collect()
        };

        target_drives
            .into_iter()
            .filter(|drive| self.rescan_volume(*drive).is_ok())
            .count()
    }

    pub fn rescan_snapshot_volumes(&self) -> usize {
        self.rescan_volumes_matching(|v| v.status.state() == VolumeState::SnapshotMode)
    }

    pub fn rescan_rebuilding_volumes(&self) -> usize {
        self.rescan_volumes_matching(VolumeIndex::needs_baseline_recovery)
    }

    pub fn has_rebuilding_volumes(&self) -> bool {
        let vols = self.volumes.read().unwrap();
        let cfg = self.config.read().unwrap();
        vols.values()
            .any(|v| !cfg.is_drive_excluded(v.drive_letter) && v.needs_baseline_recovery())
    }

    #[cfg(windows)]
    pub(super) fn mark_volume_rebuilding(&self, drive: char) -> Option<(VolumeState, bool)> {
        let previous = {
            let mut volumes = self.volumes.write().unwrap();
            let volume = volumes.get_mut(&drive)?;
            let previous = (volume.status.state(), volume.has_baseline());
            volume.status.set(VolumeState::Rebuilding);
            previous
        };
        self.set_cached_summary_status(drive, VolumeState::Rebuilding);
        if previous.0 != VolumeState::Rebuilding {
            self.bump_index_revision();
        }
        Some(previous)
    }

    #[cfg(windows)]
    pub(super) fn restore_volume_status(&self, drive: char, status: VolumeState) {
        let mut changed = false;
        if let Some(volume) = self.volumes.write().unwrap().get_mut(&drive) {
            changed = volume.status.state() != status;
            volume.status.restore(status);
        }
        self.set_cached_summary_status(drive, status);
        if changed {
            self.bump_index_revision();
        }
    }

    #[cfg(windows)]
    fn set_cached_summary_status(&self, drive: char, status: VolumeState) {
        if let Some(summary) = self
            .summary_cache
            .lock()
            .unwrap()
            .iter_mut()
            .find(|summary| summary.drive_letter == drive)
        {
            summary.status = status;
        }
    }

    pub(super) fn incomplete_scan_status(previous: VolumeState, had_baseline: bool) -> VolumeState {
        match previous {
            VolumeState::Offline => VolumeState::Offline,
            VolumeState::Rebuilding => VolumeState::Rebuilding,
            _ if had_baseline => VolumeState::SnapshotMode,
            _ => VolumeState::Rebuilding,
        }
    }

    #[cfg(windows)]
    pub(super) fn finish_failed_rescan(
        &self,
        drive: char,
        previous_status: VolumeState,
        had_baseline: bool,
    ) {
        let _persist = self.persist_lock.lock().unwrap();
        if !had_baseline {
            persistence::remove_volume_index(&self.index_dir, drive);
        }
        let fallback = Self::incomplete_scan_status(previous_status, had_baseline);
        self.restore_volume_status(drive, fallback);
    }

    pub fn rescan_volume(&self, drive: char) -> Result<usize, String> {
        #[cfg(windows)]
        {
            if !self.volumes.read().unwrap().contains_key(&drive) {
                return Err(format!("volume {drive}: is not indexed"));
            }
            let _rescan_guard = RescanGuard::acquire(&self.rescan_in_flight, drive)?;

            let (previous_status, had_baseline) = self
                .mark_volume_rebuilding(drive)
                .ok_or_else(|| format!("volume {drive}: is not indexed"))?;
            let scan_start = open_journal_at_scan_start(drive);
            let result = match cairn_ntfs::scan_live_volume_mft(drive, 4096) {
                Ok(scan) if live_scan_is_usable(&scan) => {
                    if scan.stats.corrupt_records > 0 {
                        tracing::warn!(
                            drive = %drive,
                            corrupt_records = scan.stats.corrupt_records,
                            items = scan.items.len(),
                            "Live MFT rescan tolerated bounded transient corrupt records"
                        );
                    }
                    let count = scan.items.len();
                    let live_identity = cairn_ntfs::volume_identity::enumerate_volumes()
                        .into_iter()
                        .find(|id| {
                            id.drive_letter
                                .is_some_and(|ch| ch.eq_ignore_ascii_case(&drive))
                        });
                    let _persist = self.persist_lock.lock().unwrap();
                    let reconcile = {
                        let mut lock = self.volumes.write().unwrap();
                        let Some(vol) = lock.get_mut(&drive) else {
                            return Err(format!("volume {drive}: is not indexed"));
                        };
                        if let Some(identity) = live_identity {
                            vol.set_identity(identity);
                        }
                        vol.ingest_items(scan.items);
                        reconcile_scanned_volume(&mut *vol, scan_start)
                    };
                    match reconcile {
                        Ok(ScannedVolumeOutcome::Persistable) => {
                            let lock = self.volumes.read().unwrap();
                            if let Some(vol) = lock.get(&drive) {
                                save_scanned_index(vol, &self.index_dir);
                                tracing::info!(
                                    "Volume {drive}: rescanned {} records, state {:?}",
                                    vol.records().len(),
                                    vol.status
                                );
                            }
                            drop(lock);
                            self.bump_index_revision();
                            Ok(count)
                        }
                        Ok(ScannedVolumeOutcome::Invalidated) => {
                            persistence::remove_volume_index(&self.index_dir, drive);
                            self.bump_index_revision();
                            Err(format!(
                                "volume {drive}: full scan could not be reconciled with its USN journal"
                            ))
                        }
                        Err(err) => {
                            if !had_baseline {
                                persistence::remove_volume_index(&self.index_dir, drive);
                            }
                            self.bump_index_revision();
                            Err(err)
                        }
                    }
                }
                Ok(scan) => {
                    self.finish_failed_rescan(drive, previous_status, had_baseline);
                    if !scan.stats.is_complete() {
                        Err(format!(
                            "live MFT scan for {drive}: incomplete ({} corrupt, {} truncated)",
                            scan.stats.corrupt_records, scan.stats.truncated_records
                        ))
                    } else {
                        Err(format!("live MFT scan for {drive}: returned no records"))
                    }
                }
                Err(e) => {
                    self.finish_failed_rescan(drive, previous_status, had_baseline);
                    Err(format!("live MFT scan for {drive}: failed: {e}"))
                }
            };
            if result.is_ok()
                && let Some(source_id) = SourceId::for_drive(drive)
            {
                self.property_refresh_handles()
                    .enqueue_source_and_wake(source_id);
            }
            result
        }
        #[cfg(not(windows))]
        {
            let _ = drive;
            Err("MFT scanning is only available on Windows".to_string())
        }
    }

    pub fn update_volume<F: FnOnce(&mut VolumeIndex)>(&self, drive: char, update: F) -> bool {
        let updated = {
            let mut lock = self.volumes.write().unwrap();
            match lock.get_mut(&drive) {
                Some(volume) => {
                    update(volume);
                    true
                }
                None => false,
            }
        };
        if updated {
            self.bump_index_revision();
        }
        updated
    }

    pub fn add_volume(&self, mut vol: VolumeIndex) {
        let cfg = self.config.read().unwrap();
        if cfg.is_drive_excluded(vol.drive_letter) {
            return;
        }
        let full_path_rules = crate::exclusion::ExclusionRules::uses_full_path(&cfg.excluded_paths);
        drop(cfg);
        vol.set_full_path_exclusion_rules(full_path_rules);
        let drive_letter = vol.drive_letter;
        let mut lock = self.volumes.write().unwrap();
        let generation = lock
            .get(&drive_letter)
            .map(|previous| previous.stamp().generation.wrapping_add(1));
        if let Some(generation) = generation {
            vol.set_generation(generation);
        }
        lock.insert(drive_letter, vol);
        drop(lock);
        self.bump_index_revision();
        if let Some(source_id) = SourceId::for_drive(drive_letter) {
            self.property_refresh_handles()
                .enqueue_source_and_wake(source_id);
        }
    }

    pub fn save_all_indexes(&self) -> Result<(), persistence::PersistenceError> {
        let _persist = self.persist_lock.lock().unwrap();
        let vols = self.volumes.read().unwrap();
        for vol in vols.values() {
            if vol.can_persist() && !vol.records().is_empty() {
                vol.save_to_dir(&self.index_dir)?;
                tracing::info!(
                    "Atomically saved volume index for {}: ({} records, last_usn: {})",
                    vol.drive_letter,
                    vol.records().len(),
                    vol.last_usn
                );
            }
        }
        Ok(())
    }

    pub(super) fn cached_position_is_usable(
        cached_journal_id: u64,
        last_usn: i64,
        current: &cairn_ntfs::usn::USN_JOURNAL_DATA_V0,
    ) -> bool {
        (cached_journal_id == 0 || cached_journal_id == current.UsnJournalID)
            && last_usn >= current.FirstUsn
            && last_usn <= current.NextUsn
    }

    pub(super) fn backlog_is_too_large(last_usn: i64, next_usn: i64) -> bool {
        next_usn.saturating_sub(last_usn) > MAX_USN_REPLAY_BACKLOG_BYTES
    }

    pub fn is_catching_up(&self) -> bool {
        self.volumes
            .read()
            .unwrap()
            .values()
            .any(|volume| matches!(volume.status.state(), VolumeState::CatchingUp(_)))
    }

    pub fn poll_usn_changes(self: &std::sync::Arc<Self>) {
        let mut property_sources: Vec<SourceId> = Vec::new();
        let mut property_changes: Vec<(SourceId, Vec<u64>)> = Vec::new();
        let mut index_changed = false;
        #[cfg(windows)]
        {
            const USN_READ_BUF_BYTES: usize = 512 * 1024;
            let mut buf = self.usn_read_buf.lock().unwrap();
            if buf.len() < USN_READ_BUF_BYTES {
                buf.resize(USN_READ_BUF_BYTES, 0);
            }
            let present: HashSet<char> = enumerate_volumes()
                .into_iter()
                .filter_map(|volume| volume.drive_letter)
                .collect();
            let drives: Vec<char> = {
                let lock = self.volumes.read().unwrap();
                let cfg = self.config.read().unwrap();
                lock.keys()
                    .copied()
                    .filter(|&d| !cfg.is_drive_excluded(d))
                    .collect()
            };

            for drive in drives {
                if !present.contains(&drive) {
                    let mut lock = self.volumes.write().unwrap();
                    if let Some(vol) = lock.get_mut(&drive)
                        && vol.status.state() != VolumeState::Offline
                    {
                        tracing::info!(
                            "Volume {} disappeared from the system: marked Offline",
                            drive
                        );
                        vol.status.set(VolumeState::Offline);
                        index_changed = true;
                    }
                    continue;
                }

                let (journal_id, last_usn, live_usn_eligible) = {
                    let lock = self.volumes.read().unwrap();
                    if let Some(vol) = lock.get(&drive) {
                        (vol.journal_id, vol.last_usn, vol.can_accept_live_usn())
                    } else {
                        continue;
                    }
                };

                if !live_usn_eligible {
                    continue;
                }

                let handle = match cairn_ntfs::RawVolumeHandle::open(drive) {
                    Ok(handle) => handle,
                    Err(cairn_ntfs::VolumeError::OpenFailed { code, .. })
                        if is_device_offline_win32_error(code) =>
                    {
                        let mut lock = self.volumes.write().unwrap();
                        if let Some(vol) = lock.get_mut(&drive)
                            && vol.status.state() != VolumeState::Offline
                        {
                            tracing::info!(
                                "Volume {} open failed with Win32 error {:#x}: marked Offline",
                                drive,
                                code
                            );
                            vol.status.set(VolumeState::Offline);
                            index_changed = true;
                        }
                        continue;
                    }
                    Err(_) => continue,
                };

                let (active_jid, query_usn) = if journal_id == 0 {
                    match handle.query_usn_journal() {
                        Ok(data) => (data.UsnJournalID, data.NextUsn),
                        Err(cairn_ntfs::usn::UsnError::QueryFailed(code))
                            if is_device_offline_win32_error(code) =>
                        {
                            let mut lock = self.volumes.write().unwrap();
                            if let Some(vol) = lock.get_mut(&drive)
                                && vol.status.state() != VolumeState::Offline
                            {
                                vol.status.set(VolumeState::Offline);
                                index_changed = true;
                            }
                            continue;
                        }
                        Err(_) => continue,
                    }
                } else {
                    (journal_id, last_usn)
                };

                match handle.read_usn_journal(active_jid, query_usn, &mut buf) {
                    Ok((next_usn, changes)) => {
                        let tail_usn = handle.query_usn_journal().ok().map(|data| data.NextUsn);
                        let mut lock = self.volumes.write().unwrap();
                        if let Some(vol) = lock.get_mut(&drive)
                            && vol.can_accept_live_usn()
                        {
                            let previous_usn = vol.last_usn;
                            let previous_state = vol.status.state();
                            vol.journal_id = active_jid;
                            vol.last_usn = next_usn;
                            if !changes.is_empty() {
                                let property_enabled = self.property_pipeline.is_enabled();
                                let (needs_source_refresh, changed_records) = if property_enabled {
                                    let mut source_refresh = false;
                                    let mut records = Vec::new();
                                    for change in &changes {
                                        if usn_change_needs_source_refresh(change) {
                                            source_refresh = true;
                                        } else if let Some(frn) = property_changed_record(change) {
                                            records.push(frn);
                                        }
                                    }
                                    (source_refresh, records)
                                } else {
                                    (false, Vec::new())
                                };
                                let mut journal = self.index_journal.lock().unwrap();
                                if vol.apply_usn_changes_with_journal(
                                    changes,
                                    Some(&mut *journal),
                                    super::unix_now_secs(),
                                ) {
                                    index_changed = true;
                                }
                                vol.clear_path_cache();
                                if let Some(source_id) = SourceId::for_drive(drive) {
                                    if needs_source_refresh {
                                        property_sources.push(source_id);
                                    } else if !changed_records.is_empty() {
                                        property_changes.push((source_id, changed_records));
                                    }
                                }
                            }
                            if is_live_poll_trackable(vol.status.state()) {
                                vol.status.reconcile_poll(previous_usn, next_usn, tail_usn);
                            }
                            if vol.status.state() != previous_state {
                                index_changed = true;
                            }
                        }
                    }
                    Err(cairn_ntfs::usn::UsnError::UnsupportedRecordVersion(version)) => {
                        tracing::warn!(
                            "USN journal for {drive} returned unsupported record version {version}; \
                             marking the volume offline"
                        );
                        let mut lock = self.volumes.write().unwrap();
                        if let Some(vol) = lock.get_mut(&drive) {
                            if vol.status.state() != VolumeState::Offline {
                                index_changed = true;
                            }
                            vol.status.set(VolumeState::Offline);
                            vol.usn_parse_failed = true;
                        }
                        continue;
                    }
                    Err(cairn_ntfs::usn::UsnError::MalformedRecord(offset)) => {
                        tracing::warn!(
                            "USN journal for {drive} returned a malformed record at byte {offset}; \
                             marking the volume offline"
                        );
                        let mut lock = self.volumes.write().unwrap();
                        if let Some(vol) = lock.get_mut(&drive) {
                            if vol.status.state() != VolumeState::Offline {
                                index_changed = true;
                            }
                            vol.status.set(VolumeState::Offline);
                            vol.usn_parse_failed = true;
                        }
                        continue;
                    }
                    Err(cairn_ntfs::usn::UsnError::ReadFailed(code))
                        if is_device_offline_win32_error(code) =>
                    {
                        let mut lock = self.volumes.write().unwrap();
                        if let Some(vol) = lock.get_mut(&drive)
                            && vol.status.state() != VolumeState::Offline
                        {
                            tracing::info!(
                                "USN read on drive {}: failed with device error {:#x}: marked Offline",
                                drive,
                                code
                            );
                            vol.status.set(VolumeState::Offline);
                            index_changed = true;
                        }
                    }
                    Err(e) => {
                        tracing::trace!("USN read on drive {}: returned {:?}", drive, e);
                    }
                }
            }
        }
        self.ensure_property_runtime();
        let metadata_changed = self.process_pending_data_changes_inner();
        if index_changed || metadata_changed {
            self.bump_index_revision();
        }
        self.property_refresh_handles()
            .enqueue_batch_and_wake(&property_sources, &property_changes);
    }
}

#[cfg(windows)]
fn usn_change_needs_source_refresh(change: &UsnChange) -> bool {
    matches!(change, UsnChange::Renamed { is_dir: true, .. })
}

#[cfg(windows)]
fn property_changed_record(change: &UsnChange) -> Option<u64> {
    match change {
        UsnChange::Created { frn, .. }
        | UsnChange::Deleted { frn }
        | UsnChange::Renamed { frn, .. }
        | UsnChange::BasicInfoChanged { frn, .. }
        | UsnChange::DataChanged { frn } => Some(*frn),
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn an_incomplete_rescan_never_preserves_a_synced_claim() {
        assert_eq!(
            MultiVolumeEngine::incomplete_scan_status(VolumeState::Synced, true),
            VolumeState::SnapshotMode
        );
        assert_eq!(
            MultiVolumeEngine::incomplete_scan_status(VolumeState::CatchingUp(80), true),
            VolumeState::SnapshotMode
        );
        assert_eq!(
            MultiVolumeEngine::incomplete_scan_status(VolumeState::SnapshotMode, true),
            VolumeState::SnapshotMode
        );
        assert_eq!(
            MultiVolumeEngine::incomplete_scan_status(VolumeState::Offline, true),
            VolumeState::Offline
        );
        assert_eq!(
            MultiVolumeEngine::incomplete_scan_status(VolumeState::Rebuilding, false),
            VolumeState::Rebuilding
        );
        assert_eq!(
            MultiVolumeEngine::incomplete_scan_status(VolumeState::Synced, false),
            VolumeState::Rebuilding,
            "a synced claim without a baseline must not survive an incomplete rescan"
        );
        assert_eq!(
            MultiVolumeEngine::incomplete_scan_status(VolumeState::Offline, false),
            VolumeState::Offline
        );
    }

    #[test]
    fn usn_changes_select_source_refreshes_and_property_records() {
        let directory_rename = UsnChange::Renamed {
            frn: 10,
            parent_frn: 5,
            name: "dir".to_string(),
            is_dir: true,
            is_new_name: true,
        };
        assert!(usn_change_needs_source_refresh(&directory_rename));
        assert_eq!(property_changed_record(&directory_rename), Some(10));

        let file_rename = UsnChange::Renamed {
            frn: 11,
            parent_frn: 5,
            name: "file.png".to_string(),
            is_dir: false,
            is_new_name: true,
        };
        assert!(!usn_change_needs_source_refresh(&file_rename));

        let records = [
            (
                UsnChange::Created {
                    frn: 12,
                    parent_frn: 5,
                    name: "new.png".to_string(),
                    is_dir: false,
                    attributes: 0x20,
                    ts: 1,
                },
                12,
            ),
            (file_rename, 11),
            (
                UsnChange::BasicInfoChanged {
                    frn: 13,
                    ts: 1,
                    attributes: 0x20,
                },
                13,
            ),
            (UsnChange::DataChanged { frn: 14 }, 14),
            (UsnChange::Deleted { frn: 15 }, 15),
        ];
        for (change, frn) in records {
            assert_eq!(property_changed_record(&change), Some(frn), "{change:?}");
        }
    }
}

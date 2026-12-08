// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::FolderSource;
use crate::sync_engine::volume_index::RefreshedRecordMetadata;
use cairn_core::model::{
    FLAG_DIRECTORY, FLAG_INDEXED_ATTRIBUTES_MASK, flags_from_win32_attributes,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FolderMetadataRefresh {
    Skipped,
    AppliedUnchanged,
    AppliedChanged,
}

impl FolderMetadataRefresh {
    pub(crate) fn changed(self) -> bool {
        matches!(self, Self::AppliedChanged)
    }

    #[cfg(test)]
    pub(crate) fn applied(self) -> bool {
        !matches!(self, Self::Skipped)
    }
}

impl FolderSource {
    pub(crate) fn content_volume_id(&self) -> u64 {
        u64::from(self.source_id.0)
    }

    pub(crate) fn flush_pending_content_changes(&mut self) -> HashSet<u64> {
        std::mem::take(&mut self.pending_content_changes)
    }

    pub(crate) fn has_pending_content_changes(&self) -> bool {
        !self.pending_content_changes.is_empty() || !self.pending_content_deletions.is_empty()
    }

    pub(crate) fn clear_pending_content_changes_for(&mut self, frns: &[u64]) {
        for frn in frns {
            self.pending_content_changes.remove(frn);
        }
    }

    pub(crate) fn flush_pending_content_deletions(&mut self) -> HashSet<u64> {
        std::mem::take(&mut self.pending_content_deletions)
    }

    pub(crate) fn live_frns(&self) -> HashSet<u64> {
        self.records
            .iter()
            .filter(|record| !record.is_tombstone())
            .map(|record| record.frn)
            .collect()
    }

    pub(super) fn live_content_keys(&self) -> HashMap<u64, (u64, i64, i64)> {
        self.records
            .iter()
            .filter(|record| !record.is_tombstone())
            .map(|record| {
                (
                    record.frn,
                    (record.size, record.modified_ts, record.created_ts),
                )
            })
            .collect()
    }

    pub(super) fn reconcile_content_pending(
        &mut self,
        previous_live: &HashMap<u64, (u64, i64, i64)>,
    ) {
        let queued_changes = std::mem::take(&mut self.pending_content_changes);
        let queued_deletions = std::mem::take(&mut self.pending_content_deletions);
        let live = self.live_content_keys();
        let mut changes = HashSet::new();
        let mut deletions = HashSet::new();
        for (frn, meta) in &live {
            if previous_live.get(frn) != Some(meta) || queued_changes.contains(frn) {
                changes.insert(*frn);
            }
        }
        for frn in previous_live.keys() {
            if !live.contains_key(frn) {
                deletions.insert(*frn);
            }
        }
        for frn in queued_changes {
            if !live.contains_key(&frn) {
                deletions.insert(frn);
            }
        }
        for frn in queued_deletions {
            if live.contains_key(&frn) {
                changes.insert(frn);
            } else {
                deletions.insert(frn);
            }
        }
        self.pending_content_changes = changes;
        self.pending_content_deletions = deletions;
    }

    pub(crate) fn apply_refreshed_record_metadata(
        &mut self,
        update: RefreshedRecordMetadata,
    ) -> bool {
        let Some(rec) = self.records.get(update.index as usize).copied() else {
            return false;
        };
        if rec.frn != update.frn || rec.is_tombstone() {
            return false;
        }
        let was_dir = rec.is_dir();
        let old_size = rec.size;
        let parent_idx = rec.parent_idx;
        let refreshed_flags = flags_from_win32_attributes(update.win32_attributes);
        let next_flags = (rec.flags & !FLAG_INDEXED_ATTRIBUTES_MASK) | refreshed_flags;
        let flags_changed = rec.flags != next_flags;
        let is_dir = (refreshed_flags & FLAG_DIRECTORY) != 0;
        let dates_changed =
            rec.created_ts != update.created_ts || rec.modified_ts != update.modified_ts;
        let kind_changed = was_dir != is_dir;
        let size_changed = !is_dir && update.size != old_size;
        let next_size = if kind_changed || !is_dir {
            if is_dir { 0 } else { update.size }
        } else {
            old_size
        };
        if !flags_changed
            && !dates_changed
            && !kind_changed
            && !size_changed
            && next_size == old_size
        {
            return false;
        }
        {
            let rec = &mut self.records[update.index as usize];
            rec.flags = next_flags;
            rec.created_ts = update.created_ts;
            rec.modified_ts = update.modified_ts;
            rec.size = next_size;
        }
        let ancestor_delta = if kind_changed && was_dir && !is_dir {
            update.size as i128
        } else if kind_changed && !was_dir && is_dir {
            -(old_size as i128)
        } else if size_changed {
            update.size as i128 - old_size as i128
        } else {
            0
        };
        if ancestor_delta != 0 {
            self.adjust_ancestors(parent_idx, ancestor_delta);
        }
        let sizes_changed = kind_changed || size_changed;
        if dates_changed || sizes_changed {
            self.note_presorted_changed(
                [update.index],
                super::super::volume_index::presort::PresortedChange {
                    appended: false,
                    names: false,
                    sizes: sizes_changed,
                    dates: dates_changed,
                    path: false,
                },
            )
        }
        true
    }

    pub(crate) fn queue_pending_content_change(&mut self, frn: u64) {
        self.pending_content_changes.insert(frn);
    }

    pub(crate) fn record_path_at(&self, index: usize) -> Option<String> {
        self.records.get(index)?;
        Some(self.path_cache.get_full_path_with_root(
            &self.records,
            &self.arena,
            &self.root_prefix,
            index as u32,
        ))
    }

    pub(crate) fn apply_refreshed_record_metadata_checked(
        &mut self,
        update: RefreshedRecordMetadata,
        snapshot_path: &str,
    ) -> FolderMetadataRefresh {
        let Some(record) = self.records.get(update.index as usize).copied() else {
            self.queue_pending_content_change(update.frn);
            return FolderMetadataRefresh::Skipped;
        };
        if record.frn != update.frn {
            self.queue_pending_content_change(update.frn);
            return FolderMetadataRefresh::Skipped;
        }
        if record.is_tombstone() {
            return FolderMetadataRefresh::Skipped;
        }
        if self.record_path_at(update.index as usize).as_deref() != Some(snapshot_path) {
            self.queue_pending_content_change(update.frn);
            return FolderMetadataRefresh::Skipped;
        }
        if self.apply_refreshed_record_metadata(update) {
            FolderMetadataRefresh::AppliedChanged
        } else {
            FolderMetadataRefresh::AppliedUnchanged
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync_engine::folder_source::FolderSource;
    use cairn_core::property_store::SourceId;
    use cairn_core::sort::SortColumn;

    fn scanned_folder() -> (tempfile::TempDir, FolderSource, u32, u64, u64) {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("a.txt"), "hello").expect("a");
        std::fs::write(dir.path().join("b.txt"), "world!").expect("b");
        let mut folder = FolderSource::new(SourceId(1000), dir.path()).expect("folder source");
        folder.rescan(&[]).expect("rescan");
        let (idx, frn) = folder
            .records()
            .iter()
            .enumerate()
            .filter_map(|(i, record)| {
                if record.is_tombstone() || record.is_dir() {
                    return None;
                }
                let name = folder.arena().get_name(record.name_offset, record.name_len);
                (name == "a.txt").then_some((i as u32, record.frn))
            })
            .next()
            .expect("a.txt record");
        let other_frn = folder
            .records()
            .iter()
            .find(|record| !record.is_tombstone() && !record.is_dir() && record.frn != frn)
            .expect("other file record")
            .frn;
        (dir, folder, idx, frn, other_frn)
    }

    fn update_for(
        _folder: &FolderSource,
        idx: u32,
        frn: u64,
        size: u64,
        created_ts: i64,
        modified_ts: i64,
        win32_attributes: u32,
    ) -> RefreshedRecordMetadata {
        RefreshedRecordMetadata {
            index: idx,
            frn,
            size,
            created_ts,
            modified_ts,
            win32_attributes: if win32_attributes == 0 {
                0x20
            } else {
                win32_attributes
            },
        }
    }

    #[test]
    fn refreshed_metadata_with_wrong_frn_never_writes_the_record() {
        let (_dir, mut folder, idx, frn, other_frn) = scanned_folder();
        let before = folder.records()[idx as usize];
        folder.apply_refreshed_record_metadata(update_for(
            &folder,
            idx,
            other_frn,
            999,
            before.created_ts + 10,
            before.modified_ts + 10,
            0,
        ));
        let after = folder.records()[idx as usize];
        assert_eq!(after.size, before.size);
        assert_eq!(after.modified_ts, before.modified_ts);
        assert_eq!(after.created_ts, before.created_ts);
        assert_eq!(after.frn, frn);

        folder.apply_refreshed_record_metadata(update_for(
            &folder,
            idx,
            frn,
            42,
            before.created_ts,
            before.modified_ts + 5,
            0,
        ));
        let refreshed = folder.records()[idx as usize];
        assert_eq!(refreshed.size, 42);
        assert_eq!(refreshed.modified_ts, before.modified_ts + 5);
    }

    #[test]
    fn refreshed_metadata_for_a_moved_record_is_discarded_and_requeued() {
        let (_dir, mut folder, idx, frn, other_frn) = scanned_folder();
        let _ = folder.flush_pending_content_changes();
        assert!(folder.flush_pending_content_changes().is_empty());
        let before = folder.records()[idx as usize];
        let snapshot_path = folder
            .record_path_at(idx as usize)
            .expect("record path before the move");
        let other = folder
            .records()
            .iter()
            .find(|record| !record.is_tombstone() && !record.is_dir() && record.frn == other_frn)
            .copied()
            .expect("other file record");
        folder.records[idx as usize].name_offset = other.name_offset;
        folder.records[idx as usize].name_len = other.name_len;
        folder.records[idx as usize].ext_offset = other.ext_offset;
        folder.path_cache.clear();

        let outcome = folder.apply_refreshed_record_metadata_checked(
            update_for(
                &folder,
                idx,
                frn,
                999,
                before.created_ts,
                before.modified_ts + 10,
                0,
            ),
            &snapshot_path,
        );
        assert!(
            !outcome.applied() && !outcome.changed(),
            "a stale snapshot path must not overwrite the moved record"
        );
        assert_eq!(folder.records()[idx as usize].size, before.size);
        assert_eq!(
            folder.records()[idx as usize].modified_ts,
            before.modified_ts
        );
        assert!(
            folder.flush_pending_content_changes().contains(&frn),
            "a discarded refresh requeues the file"
        );

        let current_path = folder
            .record_path_at(idx as usize)
            .expect("record path after the move");
        assert_ne!(current_path, snapshot_path);
        let outcome = folder.apply_refreshed_record_metadata_checked(
            update_for(
                &folder,
                idx,
                frn,
                999,
                before.created_ts,
                before.modified_ts + 10,
                0,
            ),
            &current_path,
        );
        assert_eq!(
            outcome,
            FolderMetadataRefresh::AppliedChanged,
            "a matching snapshot path with different metadata applies and reports changed"
        );
        let repeat = folder.apply_refreshed_record_metadata_checked(
            update_for(
                &folder,
                idx,
                frn,
                999,
                before.created_ts,
                before.modified_ts + 10,
                0,
            ),
            &current_path,
        );
        assert_eq!(
            repeat,
            FolderMetadataRefresh::AppliedUnchanged,
            "reapplying identical metadata must report unchanged"
        );
        assert_eq!(folder.records()[idx as usize].size, 999);
        assert_eq!(
            folder.records()[idx as usize].modified_ts,
            before.modified_ts + 10
        );
    }

    #[test]
    fn refreshed_metadata_marks_dates_dirty_on_timestamp_only_change() {
        let (_dir, mut folder, idx, frn, _) = scanned_folder();
        folder.ensure_presorted_column(SortColumn::DateModified);
        assert!(folder.presorted_order(SortColumn::DateModified).is_some());
        let before = folder.records()[idx as usize];
        folder.apply_refreshed_record_metadata(update_for(
            &folder,
            idx,
            frn,
            before.size,
            before.created_ts,
            before.modified_ts + 1,
            0,
        ));
        assert_eq!(
            folder.records()[idx as usize].modified_ts,
            before.modified_ts + 1
        );
        assert!(
            folder.presorted_order(SortColumn::DateModified).is_none(),
            "a modified_ts-only change must dirty the dates column"
        );
    }

    #[test]
    fn refreshed_metadata_marks_sizes_dirty_on_kind_change() {
        let (_dir, mut folder, idx, frn, _) = scanned_folder();
        folder.ensure_presorted_column(SortColumn::Size);
        assert!(folder.presorted_order(SortColumn::Size).is_some());
        let before = folder.records()[idx as usize];
        folder.apply_refreshed_record_metadata(update_for(
            &folder,
            idx,
            frn,
            before.size,
            before.created_ts,
            before.modified_ts,
            0x10,
        ));
        assert!(folder.records()[idx as usize].is_dir());
        assert!(
            folder.presorted_order(SortColumn::Size).is_none(),
            "a kind change must dirty the sizes column"
        );
    }

    #[test]
    fn reconcile_treats_created_ts_change_as_a_content_change() {
        let (_dir, mut folder, _idx, frn, _) = scanned_folder();
        let _ = folder.flush_pending_content_changes();
        assert!(folder.flush_pending_content_changes().is_empty());
        let mut previous = folder.live_content_keys();
        let (size, modified_ts, created_ts) = previous[&frn];
        previous.insert(frn, (size, modified_ts, created_ts + 1));
        folder.reconcile_content_pending(&previous);
        assert!(
            folder.flush_pending_content_changes().contains(&frn),
            "created_ts is part of the reconcile key"
        );
    }
}

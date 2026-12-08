// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;

impl VolumeIndex {
    pub fn apply_refreshed_metadata(&mut self, update: RefreshedRecordMetadata) -> bool {
        let Some(record) = self.records.get_mut(update.index as usize) else {
            return false;
        };
        if record.frn != update.frn || record.is_tombstone() {
            return false;
        }
        let was_dir = record.is_dir();
        let old_size = record.size;
        let refreshed_flags = flags_from_win32_attributes(update.win32_attributes);
        let is_dir = (refreshed_flags & FLAG_DIRECTORY) != 0;
        let flags = (record.flags & !FLAG_INDEXED_ATTRIBUTES_MASK) | refreshed_flags;
        let flags_changed = record.flags != flags;
        let modified_changed = record.modified_ts != update.modified_ts;
        let created_changed = record.created_ts != update.created_ts;
        let size_changed = !is_dir && old_size != update.size;
        record.flags = flags;
        record.created_ts = update.created_ts;
        record.modified_ts = update.modified_ts;
        let kind_changed = was_dir != is_dir;
        if kind_changed {
            record.size = if is_dir { 0 } else { update.size };
            self.live_file_bytes = if is_dir {
                self.live_file_bytes.saturating_sub(old_size)
            } else {
                self.live_file_bytes.saturating_add(update.size)
            };
        }
        if modified_changed || created_changed || kind_changed {
            self.note_presorted_changed(
                std::iter::once(update.index),
                PresortedChange {
                    appended: false,
                    names: false,
                    sizes: kind_changed,
                    dates: modified_changed || created_changed,
                    path: false,
                },
            );
        }
        if kind_changed {
            self.mark_directory_sizes_dirty();
        } else if !is_dir {
            self.update_file_size(update.index, update.size);
        }
        flags_changed || modified_changed || created_changed || kind_changed || size_changed
    }

    pub fn ingest_items(&mut self, items: Vec<ExtractedItem>) {
        self.clear();
        self.directory_sizes_valid = false;
        self.append_items(items);
        self.recompute_directory_sizes();

        self.presorted.reset(false);
        self.status.set(VolumeState::Rebuilding);
    }

    pub fn append_items(&mut self, items: Vec<ExtractedItem>) {
        let name_bytes: usize = items
            .iter()
            .map(|item| item.name.len().min(u16::MAX as usize))
            .sum();
        if self.records.is_empty() {
            self.records.reserve_exact(
                items
                    .len()
                    .saturating_add(headroom_for_records(items.len())),
            );
            self.arena
                .reserve(name_bytes.saturating_add(headroom_for_arena(name_bytes)));
        } else {
            self.records.reserve(items.len());
            self.arena.reserve(name_bytes);
        }
        self.frn_to_idx.reserve(items.len());
        let first_new = self.records.len();
        let mut parent_frns: Vec<u64> = Vec::with_capacity(items.len());

        for item in items {
            if self.excluded_frns.contains(&item.frn) {
                continue;
            }
            if self.excluded_frns.contains(&item.parent_frn) {
                if item.is_dir || item.flags & FLAG_DIRECTORY != 0 {
                    self.excluded_frns.insert(item.frn);
                }
                continue;
            }

            let (name_offset, name_len, ext_offset) = self.arena.insert(&item.name);
            let idx = self.records.len() as u32;

            self.records.push(FileRecord {
                frn: item.frn,
                parent_idx: FileRecord::ROOT_PARENT,
                name_offset,
                name_len,
                ext_offset,
                volume_id: FileRecord::volume_id_from_drive(self.drive_letter)
                    .expect("volume drive letter is an ASCII letter"),
                flags: item.flags,
                size: item.size,
                modified_ts: item.modified_ts,
                created_ts: item.created_ts,
            });
            self.live_count = self.live_count.saturating_add(1);
            if self.records[idx as usize].is_file() {
                self.live_file_bytes = self.live_file_bytes.saturating_add(item.size);
            }

            self.frn_to_idx.push(item.frn, idx);
            parent_frns.push(item.parent_frn);
        }

        for (offset, &parent_frn) in parent_frns.iter().enumerate() {
            if let Some(parent_idx) = self.frn_to_idx.first(parent_frn) {
                self.records[first_new + offset].parent_idx = parent_idx;
            }
        }

        if self.directory_sizes_valid {
            for offset in 0..parent_frns.len() {
                let idx = first_new + offset;
                let record = &self.records[idx];
                if record.is_file() {
                    let own_size = record.size as i128;
                    self.adjust_record_ancestors(idx as u32, own_size);
                }
            }
        }

        self.note_presorted_changed(
            (first_new..self.records.len()).map(|index| index as u32),
            PresortedChange {
                appended: true,
                ..Default::default()
            },
        );
    }

    pub(crate) fn recompute_directory_sizes(&mut self) {
        DirectorySizeIndex::apply_directory_sizes(&mut self.records, &self.arena);
        self.directory_sizes_valid = true;
        let directories: Vec<u32> = self
            .records
            .iter()
            .enumerate()
            .filter(|(_, record)| record.is_dir() && !record.is_tombstone())
            .map(|(index, _)| index as u32)
            .collect();
        self.note_presorted_changed(
            directories,
            PresortedChange {
                appended: false,
                names: false,
                sizes: true,
                dates: false,
                path: false,
            },
        );
    }

    pub(crate) fn mark_directory_sizes_dirty(&mut self) {
        self.directory_sizes_valid = false;
    }

    pub(crate) fn ensure_directory_sizes(&mut self) {
        if !self.directory_sizes_valid {
            self.recompute_directory_sizes();
        }
    }

    fn adjust_parent_sizes(&mut self, mut parent_idx: u32, delta: i128) {
        let tracks_sizes = self.presorted.column == Some(SortColumn::Size);
        let mut changed: Vec<u32> = Vec::new();
        let mut steps = 0usize;
        while parent_idx != FileRecord::ROOT_PARENT && (parent_idx as usize) < self.records.len() {
            let record = &mut self.records[parent_idx as usize];
            if record.is_tombstone() {
                break;
            }
            record.size = apply_size_delta(record.size, delta);
            if tracks_sizes {
                changed.push(parent_idx);
            }
            if record.parent_idx == parent_idx {
                break;
            }
            parent_idx = record.parent_idx;
            steps += 1;
            if steps > self.records.len() {
                break;
            }
        }
        if !changed.is_empty() {
            self.note_presorted_changed(
                changed,
                PresortedChange {
                    appended: false,
                    names: false,
                    sizes: true,
                    dates: false,
                    path: false,
                },
            );
        }
    }

    fn has_tombstone_ancestor(&self, mut parent_idx: u32) -> bool {
        let mut steps = 0usize;
        while parent_idx != FileRecord::ROOT_PARENT && (parent_idx as usize) < self.records.len() {
            let record = &self.records[parent_idx as usize];
            if record.is_tombstone() {
                return true;
            }
            if record.parent_idx == parent_idx {
                return false;
            }
            parent_idx = record.parent_idx;
            steps += 1;
            if steps > self.records.len() {
                return true;
            }
        }
        false
    }

    fn adjust_record_ancestors(&mut self, index: u32, delta: i128) {
        if delta == 0 {
            return;
        }
        let Some(record) = self.records.get(index as usize) else {
            return;
        };
        if record.is_tombstone() {
            return;
        }
        let parent_idx = record.parent_idx;
        if !self.has_tombstone_ancestor(parent_idx) {
            self.adjust_parent_sizes(parent_idx, delta);
        }
    }

    pub(crate) fn update_file_size(&mut self, index: u32, new_size: u64) {
        let Some(record) = self.records.get(index as usize) else {
            return;
        };
        if record.is_tombstone() || record.is_dir() || record.size == new_size {
            return;
        }
        let delta = new_size as i128 - record.size as i128;
        self.records[index as usize].size = new_size;
        self.live_file_bytes = if delta >= 0 {
            self.live_file_bytes.saturating_add(delta as u64)
        } else {
            self.live_file_bytes.saturating_sub((-delta) as u64)
        };
        self.adjust_record_ancestors(index, delta);
        self.note_presorted_changed(
            std::iter::once(index),
            PresortedChange {
                appended: false,
                names: false,
                sizes: true,
                dates: false,
                path: false,
            },
        );
    }

    fn has_live_record_at(&self, frn: u64, parent_frn: u64, name: &str) -> bool {
        self.frn_to_idx.get(frn).is_some_and(|indices| {
            indices.iter().copied().any(|idx| {
                let rec = &self.records[idx as usize];
                if rec.is_tombstone() || self.arena.get_name(rec.name_offset, rec.name_len) != name
                {
                    return false;
                }
                match rec.parent_idx {
                    FileRecord::ROOT_PARENT => true,
                    parent_idx if (parent_idx as usize) < self.records.len() => {
                        self.records[parent_idx as usize].frn == parent_frn
                    }
                    _ => false,
                }
            })
        })
    }

    pub fn apply_usn_changes(&mut self, changes: impl IntoIterator<Item = UsnChange>) {
        let _ = self.apply_usn_changes_with_journal(changes, None, 0);
    }

    pub fn apply_usn_changes_with_journal(
        &mut self,
        changes: impl IntoIterator<Item = UsnChange>,
        mut journal: Option<&mut IndexJournal>,
        now_unix: i64,
    ) -> bool {
        let mut changed = false;
        for change in changes {
            changed |= self.apply_usn_change_inner(change, journal.as_deref_mut(), now_unix);
        }
        self.ensure_directory_sizes();
        changed
    }

    fn record_journal_event(
        &self,
        journal: &mut Option<&mut IndexJournal>,
        frn: u64,
        kind: JournalChangeKind,
        path: String,
        old_path: Option<String>,
        now_unix: i64,
    ) {
        if let (Some(j), Some(sid)) = (
            journal.as_deref_mut(),
            SourceId::for_drive(self.drive_letter),
        ) {
            j.push(IndexJournalChange {
                source_id: sid,
                frn,
                kind,
                path,
                old_path,
                timestamp_ts: now_unix,
            });
        }
    }

    fn apply_usn_change_inner(
        &mut self,
        change: UsnChange,
        mut journal: Option<&mut IndexJournal>,
        now_unix: i64,
    ) -> bool {
        match change {
            UsnChange::Deleted { frn } => {
                self.pending_renames.remove(&frn);
                if self.excluded_frns.remove(&frn) {
                    return false;
                }
                let Some(indices) = self.frn_to_idx.get(frn) else {
                    return false;
                };
                let deleted_path = journal.as_ref().map(|_| {
                    self.path_cache.get_full_path(
                        &self.records,
                        &self.arena,
                        self.drive_letter,
                        indices[0],
                    )
                });
                self.pending_content_deletions
                    .insert((self.content_volume_id(), frn));
                if indices.len() == 1 {
                    self.tombstone_record_at(indices[0]);
                } else {
                    let indices = indices.to_vec();
                    for idx in indices {
                        self.tombstone_record_at(idx);
                    }
                }
                if let Some(path) = deleted_path {
                    self.record_journal_event(
                        &mut journal,
                        frn,
                        JournalChangeKind::Deleted,
                        path,
                        None,
                        now_unix,
                    );
                }
                true
            }
            UsnChange::Created {
                frn,
                parent_frn,
                name,
                is_dir,
                attributes,
                ts,
            } => {
                let mut flags = flags_from_win32_attributes(attributes);
                if is_dir {
                    flags |= FLAG_DIRECTORY;
                }

                if self.excluded_frns.contains(&frn) {
                    return false;
                }
                if self.excluded_frns.contains(&parent_frn) {
                    if flags & FLAG_DIRECTORY != 0 {
                        self.excluded_frns.insert(frn);
                    }
                    return false;
                }

                if self.has_live_record_at(frn, parent_frn, &name) {
                    return false;
                }

                let (name_offset, name_len, ext_offset) = self.arena.insert(&name);
                let parent_idx = self
                    .frn_to_idx
                    .first(parent_frn)
                    .unwrap_or(FileRecord::ROOT_PARENT);

                let new_idx = self.records.len() as u32;
                self.push_record_bounded(FileRecord {
                    frn,
                    parent_idx,
                    name_offset,
                    name_len,
                    ext_offset,
                    volume_id: FileRecord::volume_id_from_drive(self.drive_letter)
                        .expect("volume drive letter is an ASCII letter"),
                    flags,
                    size: 0,
                    modified_ts: ts,
                    created_ts: ts,
                });
                self.live_count = self.live_count.saturating_add(1);
                self.frn_to_idx.push(frn, new_idx);
                self.note_presorted_changed(
                    std::iter::once(new_idx),
                    PresortedChange {
                        appended: true,
                        ..Default::default()
                    },
                );
                if journal.is_some() {
                    let path = self.path_cache.get_full_path(
                        &self.records,
                        &self.arena,
                        self.drive_letter,
                        new_idx,
                    );
                    self.record_journal_event(
                        &mut journal,
                        frn,
                        JournalChangeKind::Created,
                        path,
                        None,
                        now_unix,
                    );
                }
                if !is_dir {
                    self.pending_data_changes.insert(frn);
                }
                true
            }
            UsnChange::Renamed {
                frn,
                parent_frn,
                name,
                is_dir,
                is_new_name,
            } => {
                if self.excluded_frns.contains(&frn) {
                    self.pending_renames.remove(&frn);
                    return false;
                }
                if self.excluded_frns.contains(&parent_frn) {
                    self.pending_renames.remove(&frn);
                    if is_new_name && is_dir {
                        self.excluded_frns.insert(frn);
                    }
                    return false;
                }
                if !is_new_name {
                    self.pending_renames.insert(frn, (parent_frn, name));
                    false
                } else {
                    let old_info = self.pending_renames.remove(&frn);
                    let target_idx = self.frn_to_idx.get(frn).and_then(|indices| {
                        if let Some((_old_parent, old_name)) = old_info {
                            indices
                                .iter()
                                .copied()
                                .find(|&idx| {
                                    let r = &self.records[idx as usize];
                                    !r.is_tombstone()
                                        && self.arena.get_name(r.name_offset, r.name_len)
                                            == old_name
                                })
                                .or_else(|| indices.first().copied())
                        } else {
                            indices.first().copied()
                        }
                    });

                    if let Some(idx) = target_idx {
                        let old_path = journal.as_ref().map(|_| {
                            self.path_cache.get_full_path(
                                &self.records,
                                &self.arena,
                                self.drive_letter,
                                idx,
                            )
                        });
                        let (name_offset, name_len, ext_offset) = self.arena.insert(&name);
                        let parent_idx = self
                            .frn_to_idx
                            .first(parent_frn)
                            .unwrap_or(FileRecord::ROOT_PARENT);

                        let (old_parent, moved_size, old_name) = {
                            let rec = &self.records[idx as usize];
                            (
                                rec.parent_idx,
                                rec.size as i128,
                                self.arena
                                    .get_name(rec.name_offset, rec.name_len)
                                    .to_string(),
                            )
                        };
                        if old_parent != parent_idx && !self.records[idx as usize].is_tombstone() {
                            if !self.has_tombstone_ancestor(old_parent) {
                                self.adjust_parent_sizes(old_parent, -moved_size);
                            }
                            if !self.has_tombstone_ancestor(parent_idx) {
                                self.adjust_parent_sizes(parent_idx, moved_size);
                            }
                        }

                        let rec = &mut self.records[idx as usize];
                        rec.name_offset = name_offset;
                        rec.name_len = name_len;
                        rec.ext_offset = ext_offset;
                        rec.parent_idx = parent_idx;

                        self.path_cache.clear();
                        if let Some(old_path) = old_path {
                            let new_path = self.path_cache.get_full_path(
                                &self.records,
                                &self.arena,
                                self.drive_letter,
                                idx,
                            );
                            self.record_journal_event(
                                &mut journal,
                                frn,
                                JournalChangeKind::Renamed,
                                new_path,
                                Some(old_path),
                                now_unix,
                            );
                        }
                        self.pending_data_changes.insert(frn);
                        self.note_presorted_changed(
                            std::iter::once(idx),
                            PresortedChange {
                                appended: false,
                                names: true,
                                sizes: true,
                                dates: true,
                                path: self.records[idx as usize].is_dir(),
                            },
                        );
                        if self.full_path_exclusion_rules
                            || self.rename_changes_exclusion_states(
                                &old_name, &name, old_parent, parent_idx,
                            )
                        {
                            self.stamp.exclusion_epoch = self.stamp.exclusion_epoch.wrapping_add(1);
                        }
                        true
                    } else {
                        false
                    }
                }
            }
            UsnChange::BasicInfoChanged {
                frn,
                ts,
                attributes,
            } => {
                if self.excluded_frns.contains(&frn) {
                    return false;
                }
                let mapped = flags_from_win32_attributes(attributes);
                let mut kind_changed = false;
                let mut changed = false;
                if let Some(indices) = self.frn_to_idx.get(frn) {
                    for &idx in indices {
                        let record = &mut self.records[idx as usize];
                        let old_ts = record.modified_ts;
                        let old_flags = record.flags;
                        let next_flags = (record.flags
                            & !(FLAG_DIRECTORY | cairn_core::FLAG_REPARSE_POINT))
                            | mapped;
                        record.modified_ts = ts;
                        let was_dir = record.is_dir();
                        record.flags = next_flags;
                        if old_ts != ts || old_flags != next_flags {
                            changed = true;
                        }
                        if was_dir != record.is_dir() {
                            if !was_dir {
                                self.live_file_bytes =
                                    self.live_file_bytes.saturating_sub(record.size);
                            }
                            record.size = 0;
                            kind_changed = true;
                            changed = true;
                        }
                    }
                }
                if changed && let Some(indices) = self.frn_to_idx.get(frn) {
                    let affected: Vec<u32> = indices.to_vec();
                    let modified_idx = affected.first().copied();
                    self.note_presorted_changed(
                        affected.iter().copied(),
                        PresortedChange {
                            appended: false,
                            names: false,
                            sizes: kind_changed,
                            dates: true,
                            path: false,
                        },
                    );
                    if journal.is_some()
                        && let Some(idx) = modified_idx
                    {
                        let path = self.path_cache.get_full_path(
                            &self.records,
                            &self.arena,
                            self.drive_letter,
                            idx,
                        );
                        self.record_journal_event(
                            &mut journal,
                            frn,
                            JournalChangeKind::AttributeChanged,
                            path,
                            None,
                            now_unix,
                        );
                    }
                }
                if kind_changed {
                    self.mark_directory_sizes_dirty();
                }
                self.pending_data_changes.insert(frn);
                changed
            }
            UsnChange::DataChanged { frn } => {
                if self.excluded_frns.contains(&frn) {
                    return false;
                }
                if journal.is_some()
                    && let Some(idx) = self.first_record_index_for_frn(frn)
                {
                    let path = self.path_cache.get_full_path(
                        &self.records,
                        &self.arena,
                        self.drive_letter,
                        idx,
                    );
                    self.record_journal_event(
                        &mut journal,
                        frn,
                        JournalChangeKind::Modified,
                        path,
                        None,
                        now_unix,
                    );
                }
                self.pending_data_changes.insert(frn);
                false
            }
        }
    }

    fn tombstone_record_at(&mut self, idx: u32) {
        let rec = &self.records[idx as usize];
        if rec.is_tombstone() {
            return;
        }
        let parent_idx = rec.parent_idx;
        let size = rec.size as i128;
        let was_file = !rec.is_dir();
        if !self.has_tombstone_ancestor(parent_idx) {
            self.adjust_parent_sizes(parent_idx, -size);
        }
        self.live_count = self.live_count.saturating_sub(1);
        if was_file {
            self.live_file_bytes = self.live_file_bytes.saturating_sub(size as u64);
        }
        self.records[idx as usize].mark_tombstone();
        self.presorted.bump_version();
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Folder watch-event application: bounded live updates with rescan fallback.

use super::super::index_journal::{IndexJournal, IndexJournalChange};
use super::{
    FOLDER_CHANGE_BUFFER_CAP, FolderApplyOutcome, FolderSource, FolderWatchEvent, LiveUpsertOutcome,
};
use crate::exclusion::ExclusionPath;
use cairn_core::path_cache::canonical_parent_path;
use cairn_protocol::status::JournalChangeKind;

impl FolderSource {
    /// Applies a bounded batch of change events. Returns the rescan requirement and the record keys
    /// touched by the batch so callers can refresh derived indexes for exactly those records.
    pub fn apply_folder_events(
        &mut self,
        events: &[FolderWatchEvent],
        mut journal: Option<&mut IndexJournal>,
        now_unix: i64,
    ) -> FolderApplyOutcome {
        if self.scan_pending {
            if events.len() + self.pending_events.len() > FOLDER_CHANGE_BUFFER_CAP
                || events.iter().any(|event| {
                    matches!(
                        event,
                        FolderWatchEvent::Overflow | FolderWatchEvent::WatchFailed
                    )
                })
            {
                self.pending_overflow = true;
                self.pending_events.clear();
            } else {
                self.pending_events.extend_from_slice(events);
            }
            return FolderApplyOutcome {
                mutated: false,
                needs_rescan: false,
                changed_records: Vec::new(),
            };
        }
        if events.len() > FOLDER_CHANGE_BUFFER_CAP
            || events.iter().any(|e| {
                matches!(
                    e,
                    FolderWatchEvent::Overflow | FolderWatchEvent::WatchFailed
                )
            })
        {
            if let Some(j) = journal.as_deref_mut() {
                j.push(IndexJournalChange {
                    source_id: self.source_id,
                    frn: 0,
                    kind: JournalChangeKind::OverflowRescan,
                    path: self.display_root().to_string(),
                    old_path: None,
                    timestamp_ts: now_unix,
                });
            }
            return FolderApplyOutcome {
                mutated: false,
                needs_rescan: true,
                changed_records: Vec::new(),
            };
        }
        let mut needs_rescan = false;
        let mut table_changed = false;
        let mut changed_records = Vec::new();

        for event in events {
            match event {
                FolderWatchEvent::Overflow | FolderWatchEvent::WatchFailed => {
                    self.pending_content_changes
                        .extend(changed_records.iter().copied());
                    return FolderApplyOutcome {
                        mutated: table_changed,
                        needs_rescan: true,
                        changed_records,
                    };
                }
                FolderWatchEvent::Added(path) | FolderWatchEvent::Modified(path) => {
                    let raw_path = path;
                    let path = &canonical_parent_path(path);
                    match self.upsert_live_path(path, &mut changed_records) {
                        Some(LiveUpsertOutcome::Changed { frn, kind }) => {
                            table_changed = true;
                            changed_records.push(frn);
                            if let Some(j) = journal.as_deref_mut() {
                                j.push(IndexJournalChange {
                                    source_id: self.source_id,
                                    frn,
                                    kind,
                                    path: path.to_string_lossy().into_owned(),
                                    old_path: None,
                                    timestamp_ts: now_unix,
                                });
                            }
                        }
                        Some(LiveUpsertOutcome::Unchanged { frn }) => {
                            changed_records.push(frn);
                        }
                        None => {
                            if (self.relative_key(path).is_some()
                                && path.exists()
                                && !self
                                    .exclusion_rules
                                    .excludes(&ExclusionPath::new(&path.to_string_lossy())))
                                || self
                                    .removal_key(path, raw_path)
                                    .is_some_and(|(_, _, used_lexical)| used_lexical)
                            {
                                needs_rescan = true;
                            }
                        }
                    }
                }
                FolderWatchEvent::Removed(path) => {
                    let raw_path = path;
                    let path = &canonical_parent_path(path);
                    if let Some((rel_key, _, used_lexical)) = self.removal_key(path, raw_path) {
                        let removed_frn = self.tombstone_subtree(&rel_key, &mut changed_records);
                        if let Some(frn) = removed_frn {
                            table_changed = true;
                            if let Some(j) = journal.as_deref_mut() {
                                j.push(IndexJournalChange {
                                    source_id: self.source_id,
                                    frn,
                                    kind: JournalChangeKind::Deleted,
                                    path: if used_lexical {
                                        raw_path.to_string_lossy().into_owned()
                                    } else {
                                        path.to_string_lossy().into_owned()
                                    },
                                    old_path: None,
                                    timestamp_ts: now_unix,
                                });
                            }
                        }
                    }
                }
                FolderWatchEvent::Renamed { old_path, new_path } => {
                    let raw_old_path = old_path;
                    let raw_new_path = new_path;
                    let old_path = &canonical_parent_path(old_path);
                    let new_path = &canonical_parent_path(new_path);
                    let mut moved_frn = None;
                    let mut renamed_mutated = false;
                    if let Some((old_key, _, used_lexical)) =
                        self.removal_key(old_path, raw_old_path)
                    {
                        if used_lexical {
                            needs_rescan = true;
                        }
                        if let Some(&idx) = self.path_to_idx.get(&old_key)
                            && self.records[idx as usize].is_dir()
                        {
                            needs_rescan = true;
                        }
                        if let Some(frn) = self.tombstone_subtree(&old_key, &mut changed_records) {
                            moved_frn = Some(frn);
                            renamed_mutated = true;
                        }
                    }
                    match self.upsert_live_path(new_path, &mut changed_records) {
                        Some(LiveUpsertOutcome::Changed { frn, .. }) => {
                            moved_frn = Some(frn);
                            renamed_mutated = true;
                            changed_records.push(frn);
                            if self
                                .frn_to_idx
                                .first(frn)
                                .is_some_and(|idx| self.records[idx as usize].is_dir())
                            {
                                needs_rescan = true;
                            }
                        }
                        Some(LiveUpsertOutcome::Unchanged { frn }) => {
                            changed_records.push(frn);
                        }
                        None => {
                            if self
                                .removal_key(new_path, raw_new_path)
                                .is_some_and(|(_, _, used_lexical)| used_lexical)
                            {
                                needs_rescan = true;
                            }
                        }
                    }
                    if renamed_mutated {
                        table_changed = true;
                        if let Some(j) = journal.as_deref_mut() {
                            j.push(IndexJournalChange {
                                source_id: self.source_id,
                                frn: moved_frn.unwrap_or(0),
                                kind: JournalChangeKind::Renamed,
                                path: new_path.to_string_lossy().into_owned(),
                                old_path: Some(old_path.to_string_lossy().into_owned()),
                                timestamp_ts: now_unix,
                            });
                        }
                    }
                }
            }
        }

        if table_changed {
            self.path_cache.clear();
        }
        self.pending_content_changes
            .extend(changed_records.iter().copied());
        FolderApplyOutcome {
            mutated: table_changed,
            needs_rescan,
            changed_records,
        }
    }
}

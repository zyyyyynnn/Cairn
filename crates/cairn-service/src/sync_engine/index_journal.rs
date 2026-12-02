// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Bounded in-memory change journal (`IDX-13`).
//!
//! Records index changes across NTFS volumes and folder sources with strict FIFO eviction
//! bounded by both entry count (`200_000`) and heap memory (`32 MiB`). The IPC surface exposes
//! read-only queries and an enable/disable toggle without destructive clear or edit operations.

use cairn_core::property_store::SourceId;
use cairn_protocol::status::{IndexJournalEntry, IndexJournalStatus, JournalChangeKind};
use std::collections::VecDeque;
use std::mem::size_of;

pub const INDEX_JOURNAL_MAX_ENTRIES: usize = 200_000;
pub const INDEX_JOURNAL_MAX_BYTES: usize = 32 * 1024 * 1024;
const INDEX_JOURNAL_TARGET_BYTES: usize = INDEX_JOURNAL_MAX_BYTES - 256 * 1024;
const MAX_JOURNAL_QUERY_LIMIT: usize = 10_000;

const NO_OLD_PATH: u32 = u32::MAX;

#[derive(Debug)]
struct JournalEntry {
    seq: u64,
    timestamp_ts: i64,
    source_id: SourceId,
    frn: u64,
    kind: JournalChangeKind,
    path_start: u32,
    path_len: u32,
    old_path_start: u32,
    old_path_len: u32,
}

#[derive(Debug)]
pub struct IndexJournalChange {
    pub source_id: SourceId,
    pub frn: u64,
    pub kind: JournalChangeKind,
    pub path: String,
    pub old_path: Option<String>,
    pub timestamp_ts: i64,
}

#[derive(Debug)]
pub struct IndexJournal {
    enabled: bool,
    next_seq: u64,
    entries: VecDeque<JournalEntry>,
    strings: VecDeque<u8>,
    strings_base: u32,
    next_string_offset: u32,
}

impl Default for IndexJournal {
    fn default() -> Self {
        Self::new(true)
    }
}

impl IndexJournal {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            next_seq: 1,
            entries: VecDeque::new(),
            strings: VecDeque::new(),
            strings_base: 0,
            next_string_offset: 0,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Toggles journal recording. Disabling clears buffered entries to release heap memory.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.entries = VecDeque::new();
            self.strings = VecDeque::new();
            self.strings_base = 0;
            self.next_string_offset = 0;
        }
    }

    fn total_resident_bytes(&self) -> usize {
        self.entries.capacity() * size_of::<JournalEntry>() + self.strings.capacity()
    }

    /// Appends one normalized change entry when enabled, evicting oldest entries FIFO to honor
    /// [`INDEX_JOURNAL_MAX_ENTRIES`] and [`INDEX_JOURNAL_MAX_BYTES`].
    pub fn push(&mut self, change: IndexJournalChange) {
        if !self.enabled {
            return;
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        let added_strings = change.path.len() + change.old_path.as_ref().map_or(0, String::len);
        let min_entry_cost = size_of::<JournalEntry>() + added_strings;
        if min_entry_cost > INDEX_JOURNAL_TARGET_BYTES {
            return;
        }

        loop {
            let projected_entries = self
                .entries
                .capacity()
                .max(self.entries.len().saturating_add(1));
            let projected_strings = self
                .strings
                .capacity()
                .max(self.strings.len().saturating_add(added_strings));
            let projected_bytes =
                projected_entries.saturating_mul(size_of::<JournalEntry>()) + projected_strings;
            if self.entries.len() < INDEX_JOURNAL_MAX_ENTRIES
                && projected_bytes <= INDEX_JOURNAL_TARGET_BYTES
            {
                break;
            }
            if !self.evict_front() {
                break;
            }
        }

        if self.entries.len() == self.entries.capacity() {
            self.entries.reserve_exact(1);
        }
        if self.strings.len().saturating_add(added_strings) > self.strings.capacity() {
            self.strings.reserve_exact(added_strings);
        }

        let path_start = self.next_string_offset;
        self.strings.extend(change.path.bytes());
        self.next_string_offset = self
            .next_string_offset
            .wrapping_add(change.path.len() as u32);
        let path_len = change.path.len() as u32;
        let (old_path_start, old_path_len) = if let Some(old_path) = change.old_path {
            let start = self.next_string_offset;
            self.strings.extend(old_path.bytes());
            self.next_string_offset = self.next_string_offset.wrapping_add(old_path.len() as u32);
            (start, old_path.len() as u32)
        } else {
            (NO_OLD_PATH, NO_OLD_PATH)
        };
        self.entries.push_back(JournalEntry {
            seq,
            timestamp_ts: change.timestamp_ts,
            source_id: change.source_id,
            frn: change.frn,
            kind: change.kind,
            path_start,
            path_len,
            old_path_start,
            old_path_len,
        });

        while self.total_resident_bytes() > INDEX_JOURNAL_MAX_BYTES {
            if !self.evict_front() {
                break;
            }
            self.entries.shrink_to_fit();
            self.strings.shrink_to_fit();
        }
    }

    /// Read-only cursor query returning entries strictly after `after_seq`, up to `limit`.
    pub fn query(&self, after_seq: u64, limit: usize) -> Vec<IndexJournalEntry> {
        let cap = limit.min(MAX_JOURNAL_QUERY_LIMIT);
        if cap == 0 || self.entries.is_empty() {
            return Vec::new();
        }
        let start = self.entries.partition_point(|entry| entry.seq <= after_seq);
        self.entries
            .iter()
            .skip(start)
            .take(cap)
            .map(|entry| self.materialize(entry))
            .collect()
    }

    pub fn status(&self) -> IndexJournalStatus {
        IndexJournalStatus {
            enabled: self.enabled,
            entry_count: self.entries.len(),
            resident_bytes: self.total_resident_bytes(),
            max_entries: INDEX_JOURNAL_MAX_ENTRIES,
            max_bytes: INDEX_JOURNAL_MAX_BYTES,
            oldest_seq: self.entries.front().map_or(0, |entry| entry.seq),
            newest_seq: self.entries.back().map_or(0, |entry| entry.seq),
        }
    }

    fn materialize(&self, entry: &JournalEntry) -> IndexJournalEntry {
        let path = self.copy_string(entry.path_start, entry.path_len);
        let old_path = if entry.old_path_len == NO_OLD_PATH {
            None
        } else {
            Some(self.copy_string(entry.old_path_start, entry.old_path_len))
        };
        IndexJournalEntry {
            seq: entry.seq,
            timestamp_ts: entry.timestamp_ts,
            source_id: entry.source_id,
            frn: entry.frn,
            kind: entry.kind,
            path,
            old_path,
        }
    }

    fn copy_string(&self, start: u32, len: u32) -> String {
        let relative = start.wrapping_sub(self.strings_base) as usize;
        let mut bytes = Vec::with_capacity(len as usize);
        for offset in 0..len as usize {
            bytes.push(self.strings[relative + offset]);
        }
        String::from_utf8(bytes).expect("journal strings must remain valid UTF-8")
    }

    fn evict_front(&mut self) -> bool {
        let Some(entry) = self.entries.pop_front() else {
            return false;
        };
        let removed = entry.path_len as usize
            + if entry.old_path_len == NO_OLD_PATH {
                0
            } else {
                entry.old_path_len as usize
            };
        self.strings_base = self.strings_base.wrapping_add(removed as u32);
        drop(self.strings.drain(..removed));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_renamed_entry(journal: &mut IndexJournal, frn: u64, name: &str) {
        journal.push(IndexJournalChange {
            source_id: SourceId(9000),
            frn,
            kind: JournalChangeKind::Renamed,
            path: format!(r"C:\library\{name}.txt"),
            old_path: Some(format!(r"C:\library\old-{name}.txt")),
            timestamp_ts: 10,
        });
    }

    #[test]
    fn compact_entry_is_smaller_than_the_wire_entry() {
        assert!(size_of::<JournalEntry>() <= 48);
        assert!(size_of::<JournalEntry>() < size_of::<IndexJournalEntry>());
    }

    #[test]
    fn compact_journal_keeps_fixed_overhead_bounded() {
        let mut journal = IndexJournal::new(true);
        for index in 0..100_000u32 {
            journal.push(IndexJournalChange {
                source_id: SourceId(9000),
                frn: u64::from(index),
                kind: JournalChangeKind::Modified,
                path: format!(r"C:\library\{index:06}.txt"),
                old_path: None,
                timestamp_ts: 10,
            });
        }
        let status = journal.status();
        assert_eq!(status.entry_count, 100_000);
        assert!(
            status.resident_bytes < 10 * 1024 * 1024,
            "compact journal used {} bytes",
            status.resident_bytes
        );
    }

    #[test]
    fn cursor_queries_are_strict_and_status_reports_the_live_window() {
        let mut journal = IndexJournal::new(true);
        for (frn, name) in [(1, "one"), (2, "two"), (3, "three")] {
            push_renamed_entry(&mut journal, frn, name);
        }

        assert_eq!(
            journal
                .query(0, 2)
                .iter()
                .map(|entry| entry.seq)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(
            journal
                .query(1, 10)
                .iter()
                .map(|entry| entry.seq)
                .collect::<Vec<_>>(),
            [2, 3]
        );
        assert!(journal.query(3, 10).is_empty());
        assert!(journal.query(0, 0).is_empty());

        let renamed = journal.query(0, 1).remove(0);
        assert_eq!(renamed.kind, JournalChangeKind::Renamed);
        assert_eq!(renamed.path, r"C:\library\one.txt");
        assert_eq!(renamed.old_path.as_deref(), Some(r"C:\library\old-one.txt"));

        let status = journal.status();
        assert!(status.enabled);
        assert_eq!(status.entry_count, 3);
        assert_eq!(status.oldest_seq, 1);
        assert_eq!(status.newest_seq, 3);
        assert_eq!(status.max_entries, INDEX_JOURNAL_MAX_ENTRIES);
        assert_eq!(status.max_bytes, INDEX_JOURNAL_MAX_BYTES);
        assert!(status.resident_bytes > 0);
        assert!(status.resident_bytes <= status.max_bytes);
    }

    #[test]
    fn query_limit_is_capped_without_changing_the_cursor() {
        let mut journal = IndexJournal::new(true);
        for index in 0..=MAX_JOURNAL_QUERY_LIMIT {
            journal.push(IndexJournalChange {
                source_id: SourceId(9000),
                frn: index as u64,
                kind: JournalChangeKind::Modified,
                path: format!(r"C:\library\{index}.txt"),
                old_path: None,
                timestamp_ts: 10,
            });
        }

        let page = journal.query(0, usize::MAX);
        assert_eq!(page.len(), MAX_JOURNAL_QUERY_LIMIT);
        assert_eq!(page.first().map(|entry| entry.seq), Some(1));
        assert_eq!(
            page.last().map(|entry| entry.seq),
            Some(MAX_JOURNAL_QUERY_LIMIT as u64)
        );
        assert_eq!(journal.status().entry_count, MAX_JOURNAL_QUERY_LIMIT + 1);
        assert_eq!(
            journal.query(MAX_JOURNAL_QUERY_LIMIT as u64, 1)[0].seq,
            MAX_JOURNAL_QUERY_LIMIT as u64 + 1
        );
    }

    #[test]
    fn reenabling_after_disable_starts_a_new_sequence_window() {
        let mut journal = IndexJournal::new(true);
        push_renamed_entry(&mut journal, 1, "one");
        journal.set_enabled(false);
        push_renamed_entry(&mut journal, 2, "ignored");
        journal.set_enabled(true);
        push_renamed_entry(&mut journal, 3, "two");

        let entries = journal.query(0, 10);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].seq, 2);
        assert_eq!(entries[0].path, r"C:\library\two.txt");
        let status = journal.status();
        assert!(status.enabled);
        assert_eq!(status.oldest_seq, 2);
        assert_eq!(status.newest_seq, 2);
    }
}

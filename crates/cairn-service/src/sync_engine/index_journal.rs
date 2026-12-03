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
const MAX_JOURNAL_QUERY_LIMIT: usize = 10_000;
const ENTRY_GROWTH: usize = 4_096;
const STRING_GROWTH: usize = 256 * 1024;
const MAX_STRING_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct JournalSpan {
    start: u32,
    len: u32,
}

impl JournalSpan {
    const NONE: Self = Self {
        start: u32::MAX,
        len: 0,
    };

    fn new(start: u32, len: usize) -> Self {
        Self {
            start,
            len: len as u32,
        }
    }

    fn len(self) -> usize {
        self.len as usize
    }
}

#[derive(Debug)]
struct JournalEntry {
    seq: u64,
    timestamp_ts: i64,
    source_id: SourceId,
    frn: u64,
    kind: JournalChangeKind,
    path: JournalSpan,
    old_path: JournalSpan,
    has_old_path: bool,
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

    fn resident_bytes(&self) -> usize {
        self.entries.capacity() * size_of::<JournalEntry>() + self.strings.capacity()
    }

    /// Appends one normalized change entry when enabled, evicting oldest entries FIFO to honor
    /// [`INDEX_JOURNAL_MAX_ENTRIES`] and [`INDEX_JOURNAL_MAX_BYTES`].
    pub fn push(&mut self, change: IndexJournalChange) {
        if !self.enabled {
            return;
        }
        let added_strings = change
            .path
            .len()
            .saturating_add(change.old_path.as_ref().map_or(0, String::len));
        if !self.ensure_room(added_strings) {
            return;
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);

        let path = JournalSpan::new(self.next_string_offset, change.path.len());
        self.strings.extend(change.path.bytes());
        self.next_string_offset = self
            .next_string_offset
            .wrapping_add(change.path.len() as u32);
        let (old_path, has_old_path) = if let Some(old_path) = change.old_path {
            let span = JournalSpan::new(self.next_string_offset, old_path.len());
            self.strings.extend(old_path.bytes());
            self.next_string_offset = self.next_string_offset.wrapping_add(old_path.len() as u32);
            (span, true)
        } else {
            (JournalSpan::NONE, false)
        };
        self.entries.push_back(JournalEntry {
            seq,
            timestamp_ts: change.timestamp_ts,
            source_id: change.source_id,
            frn: change.frn,
            kind: change.kind,
            path,
            old_path,
            has_old_path,
        });
    }

    fn ensure_room(&mut self, added_strings: usize) -> bool {
        if added_strings > MAX_STRING_BYTES {
            return false;
        }
        loop {
            if self.entries.len() >= INDEX_JOURNAL_MAX_ENTRIES {
                if !self.evict_front() {
                    return false;
                }
                continue;
            }
            if self.entries.len() == self.entries.capacity()
                && self.entries.capacity() < INDEX_JOURNAL_MAX_ENTRIES
            {
                let before = self.entries.capacity();
                let remaining = INDEX_JOURNAL_MAX_ENTRIES - self.entries.capacity();
                self.entries
                    .reserve_exact(ENTRY_GROWTH.min(remaining).max(1));
                if self.entries.capacity() > before {
                    continue;
                }
                if !self.evict_front() {
                    return false;
                }
                continue;
            }
            if self.strings.len().saturating_add(added_strings) <= self.strings.capacity() {
                return true;
            }
            if self.strings.capacity() < MAX_STRING_BYTES {
                let before = self.strings.capacity();
                let target = self
                    .strings
                    .len()
                    .saturating_add(added_strings)
                    .max(before.saturating_add(STRING_GROWTH))
                    .min(MAX_STRING_BYTES);
                let additional = target.saturating_sub(self.strings.len()).max(1);
                self.strings.reserve_exact(additional);
                if self.strings.capacity() > before {
                    continue;
                }
            }
            if !self.evict_front() {
                return false;
            }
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
            resident_bytes: self.resident_bytes(),
            max_entries: INDEX_JOURNAL_MAX_ENTRIES,
            max_bytes: INDEX_JOURNAL_MAX_BYTES,
            oldest_seq: self.entries.front().map_or(0, |entry| entry.seq),
            newest_seq: self.entries.back().map_or(0, |entry| entry.seq),
        }
    }

    fn materialize(&self, entry: &JournalEntry) -> IndexJournalEntry {
        let path = self.copy_span(entry.path);
        let old_path = if entry.has_old_path {
            Some(self.copy_span(entry.old_path))
        } else {
            None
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

    fn copy_span(&self, span: JournalSpan) -> String {
        let relative = span.start.wrapping_sub(self.strings_base) as usize;
        let bytes = self
            .strings
            .range(relative..relative + span.len())
            .copied()
            .collect();
        String::from_utf8(bytes).expect("journal strings must remain valid UTF-8")
    }

    fn evict_front(&mut self) -> bool {
        let Some(entry) = self.entries.pop_front() else {
            return false;
        };
        let removed = entry.path.len() + entry.old_path.len();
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
    fn long_path_storage_stays_within_budget() {
        let mut journal = IndexJournal::new(true);
        let long_path = format!("C:\\{}\\payload.bin", "segment\\".repeat(120));
        let count = INDEX_JOURNAL_MAX_BYTES / long_path.len() + 500;
        for index in 0..count {
            journal.push(IndexJournalChange {
                source_id: SourceId(9000),
                frn: index as u64,
                kind: JournalChangeKind::Renamed,
                path: format!("{long_path}_{index}"),
                old_path: Some(format!("{long_path}_old_{index}")),
                timestamp_ts: 10,
            });
        }
        let status = journal.status();
        assert!(
            status.resident_bytes <= INDEX_JOURNAL_MAX_BYTES,
            "resident={} entries_cap={} strings_cap={} entry_size={} max_strings={}",
            status.resident_bytes,
            journal.entries.capacity(),
            journal.strings.capacity(),
            size_of::<JournalEntry>(),
            MAX_STRING_BYTES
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

    #[test]
    fn small_entries_do_not_grow_the_string_buffer_per_entry() {
        let mut journal = IndexJournal::new(true);
        let mut capacity = 0;
        let mut growths = 0;
        for index in 0..1_024u32 {
            journal.push(IndexJournalChange {
                source_id: SourceId(9000),
                frn: u64::from(index),
                kind: JournalChangeKind::Modified,
                path: "x".repeat(32),
                old_path: None,
                timestamp_ts: 10,
            });
            if journal.strings.capacity() != capacity {
                capacity = journal.strings.capacity();
                growths += 1;
            }
        }
        assert!(growths <= 2, "string buffer grew {growths} times");
    }

    #[test]
    fn string_growth_after_eviction_does_not_loop() {
        let mut journal = IndexJournal::new(true);
        let chunk = "x".repeat(8 * 1024);
        for index in 0..64u32 {
            journal.push(IndexJournalChange {
                source_id: SourceId(9000),
                frn: u64::from(index),
                kind: JournalChangeKind::Modified,
                path: chunk.clone(),
                old_path: None,
                timestamp_ts: 10,
            });
        }
        while journal.strings.len() > 64 * 1024 {
            assert!(journal.evict_front());
        }
        let capacity = journal.strings.capacity();
        let big = "y".repeat(600 * 1024);
        journal.push(IndexJournalChange {
            source_id: SourceId(9000),
            frn: 100,
            kind: JournalChangeKind::Modified,
            path: big.clone(),
            old_path: None,
            timestamp_ts: 10,
        });

        assert!(journal.status().entry_count > 0);
        assert!(journal.strings.capacity() > capacity);
        assert!(journal.strings.capacity() >= journal.strings.len());
        assert_eq!(
            journal
                .query(0, 10)
                .into_iter()
                .find(|entry| entry.frn == 100)
                .map(|entry| entry.path),
            Some(big)
        );
    }

    #[test]
    fn a_failed_push_does_not_consume_a_sequence() {
        let mut journal = IndexJournal::new(true);
        journal.push(IndexJournalChange {
            source_id: SourceId(9000),
            frn: 1,
            kind: JournalChangeKind::Modified,
            path: "x".repeat(MAX_STRING_BYTES + 1),
            old_path: None,
            timestamp_ts: 10,
        });
        assert_eq!(journal.status().entry_count, 0);
        assert_eq!(journal.next_seq, 1);

        journal.push(IndexJournalChange {
            source_id: SourceId(9000),
            frn: 2,
            kind: JournalChangeKind::Modified,
            path: r"C:\library\kept.txt".to_string(),
            old_path: None,
            timestamp_ts: 10,
        });
        let entries = journal.query(0, 10);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].seq, 1);
    }

    #[test]
    fn old_path_survives_a_string_offset_near_the_u32_limit() {
        let mut journal = IndexJournal::new(true);
        journal.strings_base = u32::MAX - 4;
        journal.next_string_offset = u32::MAX - 4;
        journal.push(IndexJournalChange {
            source_id: SourceId(9000),
            frn: 1,
            kind: JournalChangeKind::Renamed,
            path: "path".to_string(),
            old_path: Some("old!".to_string()),
            timestamp_ts: 10,
        });

        let entries = journal.query(0, 10);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "path");
        assert_eq!(entries[0].old_path.as_deref(), Some("old!"));
    }
}

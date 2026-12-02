// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::sync_engine::folder_source::FolderSource;
use cairn_core::property_store::SourceId;
use cairn_core::sort::{SortColumn, SortDirection, SortSpec};
use std::collections::HashMap;

pub(in crate::sync_engine) fn supports_presorted_column(col: SortColumn) -> bool {
    matches!(
        col,
        SortColumn::Name | SortColumn::Size | SortColumn::DateModified | SortColumn::Path
    )
}

pub(in crate::sync_engine) fn orders_for<'a>(
    sort: &SortSpec,
    single_source: bool,
    volumes: &[&'a VolumeIndex],
    folders: &[&'a FolderSource],
) -> HashMap<SourceId, &'a [u32]> {
    if !single_source
        || sort.keys.len() != 1
        || sort.primary().direction != SortDirection::Ascending
        || !supports_presorted_column(sort.primary().column)
    {
        return HashMap::new();
    }
    let column = sort.primary().column;
    let mut orders = HashMap::new();
    for &volume in volumes {
        if let (Some(sid), Some(order)) = (
            SourceId::for_drive(volume.drive_letter),
            volume.presorted_order(column),
        ) {
            orders.insert(sid, order);
        }
    }
    for &folder in folders {
        if let Some(order) = folder.presorted_order(column) {
            orders.insert(folder.source_id, order);
        }
    }
    orders
}

pub(in crate::sync_engine) struct PresortedCache {
    pub(in crate::sync_engine) indices: PresortedIndices,
    pub(in crate::sync_engine) column: Option<SortColumn>,
    pub(in crate::sync_engine) pending: BitSet,
    pub(in crate::sync_engine) removed: BitSet,
    pub(in crate::sync_engine) delta: Vec<u32>,
    pub(in crate::sync_engine) path_stale: bool,
    pub(in crate::sync_engine) version: u64,
}

impl Default for PresortedCache {
    fn default() -> Self {
        Self {
            indices: PresortedIndices::default(),
            column: None,
            pending: BitSet::with_capacity(0),
            removed: BitSet::with_capacity(0),
            delta: Vec::new(),
            path_stale: false,
            version: 0,
        }
    }
}

impl PresortedCache {
    pub(in crate::sync_engine) fn supports_column(col: SortColumn) -> bool {
        matches!(
            col,
            SortColumn::Name | SortColumn::Size | SortColumn::DateModified | SortColumn::Path
        )
    }

    pub(in crate::sync_engine) fn reset(&mut self, increment_version: bool) {
        self.indices.clear_and_shrink();
        self.column = None;
        self.clear_tracking();
        if increment_version {
            self.version = self.version.wrapping_add(1);
        }
    }

    pub(in crate::sync_engine) fn clear_tracking(&mut self) {
        self.pending = BitSet::with_capacity(0);
        self.removed = BitSet::with_capacity(0);
        self.delta.clear();
        self.path_stale = false;
    }

    pub(in crate::sync_engine) fn bump_version(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    pub(in crate::sync_engine) fn column_slice(&self, col: SortColumn) -> Option<&[u32]> {
        let slice = match col {
            SortColumn::Name => &self.indices.by_name,
            SortColumn::Size => &self.indices.by_size,
            SortColumn::DateModified => &self.indices.by_date_modified,
            SortColumn::Path => &self.indices.by_path,
            _ => return None,
        };
        (!slice.is_empty()).then_some(slice.as_slice())
    }

    pub(in crate::sync_engine) fn order_snapshot(&self, sort_by: SortColumn) -> Option<&[u32]> {
        if self.column != Some(sort_by) {
            return None;
        }
        self.column_slice(sort_by)
    }

    pub(in crate::sync_engine) fn order(&self, sort_by: SortColumn) -> Option<&[u32]> {
        if self.column != Some(sort_by) || !self.delta.is_empty() {
            return None;
        }
        if sort_by == SortColumn::Path && self.path_stale {
            return None;
        }
        self.column_slice(sort_by)
    }

    pub(in crate::sync_engine) fn needs_column(
        &self,
        record_count: usize,
        col: SortColumn,
    ) -> bool {
        if record_count == 0 || !Self::supports_column(col) {
            return false;
        }
        self.column != Some(col)
            || !self.delta.is_empty()
            || (col == SortColumn::Path && self.path_stale)
    }

    pub(in crate::sync_engine) fn mark_appended(
        &mut self,
        record_count: usize,
        indices: impl IntoIterator<Item = u32>,
    ) {
        if self.column.is_none() {
            return;
        }
        self.pending.ensure_capacity(record_count);
        for index in indices {
            if self.pending.insert(index as usize) {
                self.delta.push(index);
            }
        }
    }

    pub(in crate::sync_engine) fn mark_repositioned(
        &mut self,
        record_count: usize,
        indices: impl IntoIterator<Item = u32>,
        names: bool,
        sizes: bool,
        dates: bool,
    ) {
        let affects = match self.column {
            Some(SortColumn::Name | SortColumn::Path) => names,
            Some(SortColumn::Size) => sizes,
            Some(SortColumn::DateModified) => dates,
            _ => false,
        };
        if !affects {
            return;
        }
        self.pending.ensure_capacity(record_count);
        self.removed.ensure_capacity(record_count);
        for index in indices {
            if self.pending.insert(index as usize) {
                self.delta.push(index);
            }
            self.removed.insert(index as usize);
        }
    }

    pub(in crate::sync_engine) fn mark_path_stale(&mut self) {
        self.path_stale = true;
        self.bump_version();
    }

    pub(in crate::sync_engine) fn ensure_column(
        &mut self,
        col: SortColumn,
        records: &[FileRecord],
        arena: &NamePool,
        path_cache: &DirectoryPathCache,
        root: &Arc<str>,
    ) {
        if records.is_empty() || !Self::supports_column(col) {
            return;
        }
        let built = self.column == Some(col) && self.column_slice(col).is_some();
        let path_stale = col == SortColumn::Path && self.path_stale;
        if built && self.delta.is_empty() && !path_stale {
            return;
        }
        let rebuild = !built || path_stale || self.delta.len().saturating_mul(4) > records.len();
        if rebuild {
            self.indices.clear_and_shrink();
            self.indices
                .ensure_column_with_root(col, records, arena, path_cache, root);
            self.column = Some(col);
            self.clear_tracking();
            self.bump_version();
            return;
        }

        let mut changed = std::mem::take(&mut self.delta);
        let sort_ctx = cairn_core::SortContext::for_root(records, arena, path_cache, root);
        let removed = &self.removed;
        self.indices.merge_changed(
            col,
            &mut changed,
            |i| removed.contains(i as usize),
            &sort_ctx,
        );
        self.pending = BitSet::with_capacity(0);
        self.removed = BitSet::with_capacity(0);
        self.bump_version();
    }

    pub(in crate::sync_engine) fn version(&self) -> u64 {
        self.version
    }

    pub(in crate::sync_engine) fn allocated_bytes(&self) -> usize {
        self.indices.allocated_bytes()
            + self.delta.capacity() * std::mem::size_of::<u32>()
            + (self.pending.words.capacity() + self.removed.words.capacity())
                * std::mem::size_of::<u64>()
    }
}

impl VolumeIndex {
    pub fn is_presorted_dirty(&self) -> bool {
        !self.presorted.delta.is_empty()
    }

    pub fn needs_presorted_column(&self, col: SortColumn) -> bool {
        self.presorted.needs_column(self.records.len(), col)
    }

    pub fn mark_presorted_dirty(&mut self) {
        self.presorted.reset(true);
    }

    pub fn mark_presorted_appended(&mut self, indices: impl IntoIterator<Item = u32>) {
        self.presorted.mark_appended(self.records.len(), indices);
    }

    pub fn mark_presorted_names_changed(&mut self, indices: impl IntoIterator<Item = u32>) {
        self.presorted
            .mark_repositioned(self.records.len(), indices, true, true, true);
    }

    pub fn mark_presorted_sizes_changed(&mut self, indices: impl IntoIterator<Item = u32>) {
        self.presorted
            .mark_repositioned(self.records.len(), indices, false, true, false);
    }

    pub fn mark_presorted_dates_changed(&mut self, indices: impl IntoIterator<Item = u32>) {
        self.presorted
            .mark_repositioned(self.records.len(), indices, false, false, true);
    }

    pub fn mark_presorted_path_stale(&mut self) {
        self.presorted.mark_path_stale();
    }

    pub fn has_presorted_column(&self, col: SortColumn) -> bool {
        self.presorted.column == Some(col) && self.presorted.order(col).is_some()
    }

    pub fn presorted_order_snapshot(&self, sort_by: SortColumn) -> Option<&[u32]> {
        self.presorted.order_snapshot(sort_by)
    }

    pub fn presorted_order(&self, sort_by: SortColumn) -> Option<&[u32]> {
        self.presorted.order(sort_by)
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

    pub fn presorted_version(&self) -> u64 {
        self.presorted.version
    }
}

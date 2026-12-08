// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::super::index_source::{IndexSource, SourceStamp};
use super::*;
use crate::sync_engine::folder_source::FolderSource;
use cairn_core::query::single_ascending_column;
use cairn_core::sort::SortSpec;

fn collect_order<'a>(
    orders: &mut HashMap<SourceId, (SortColumn, &'a [u32])>,
    source: &'a dyn IndexSource,
    column: SortColumn,
) {
    if let (Some(sid), Some(order)) = (source.source_id(), source.presorted_order(column)) {
        orders.insert(sid, (column, order));
    }
}

pub(in crate::sync_engine) fn orders_for<'a>(
    sort: &SortSpec,
    single_source: bool,
    volumes: &[&'a VolumeIndex],
    folders: &[&'a FolderSource],
) -> HashMap<SourceId, (SortColumn, &'a [u32])> {
    let Some(column) = single_ascending_column(sort) else {
        return HashMap::new();
    };
    if !single_source || !column.supports_presorted() {
        return HashMap::new();
    }
    let mut orders = HashMap::new();
    for &volume in volumes {
        collect_order(&mut orders, volume, column);
    }
    for &folder in folders {
        collect_order(&mut orders, folder, column);
    }
    orders
}

impl super::super::index_source::IndexSource for VolumeIndex {
    fn view(&self) -> SourceView<'_> {
        VolumeIndex::view(self)
    }

    fn stamp(&self) -> SourceStamp {
        self.stamp
    }

    fn presorted_order(&self, col: SortColumn) -> Option<&[u32]> {
        VolumeIndex::presorted_order(self, col)
    }

    fn frn_lookup(&self) -> &FrnLookup {
        VolumeIndex::frn_lookup(self)
    }

    fn source_id(&self) -> Option<SourceId> {
        SourceId::for_drive(self.drive_letter)
    }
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
    pub(in crate::sync_engine) fn reset(&mut self, increment_version: bool) {
        self.indices.clear();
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
        self.indices.column_slice(col)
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
        if record_count == 0 || !col.supports_presorted() {
            return false;
        }
        self.column != Some(col)
            || !self.delta.is_empty()
            || (col == SortColumn::Path && self.path_stale)
    }

    fn mark_appended(&mut self, record_count: usize, indices: impl IntoIterator<Item = u32>) {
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
            Some(SortColumn::Name | SortColumn::Path | SortColumn::Extension) => names,
            Some(SortColumn::Size) => sizes,
            Some(SortColumn::DateModified | SortColumn::DateCreated) => dates,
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

    fn mark_path_stale(&mut self) {
        self.path_stale = true;
        if self.column == Some(SortColumn::Path) {
            self.bump_version();
        }
    }

    pub(in crate::sync_engine) fn ensure_column(
        &mut self,
        col: SortColumn,
        records: &[FileRecord],
        arena: &NamePool,
        path_cache: &DirectoryPathCache,
        root: &Arc<str>,
    ) {
        if records.is_empty() || !col.supports_presorted() {
            return;
        }
        let built = self.column == Some(col) && self.column_slice(col).is_some();
        let path_stale = col == SortColumn::Path && self.path_stale;
        if built && self.delta.is_empty() && !path_stale {
            return;
        }
        let rebuild = !built || path_stale || self.delta.len().saturating_mul(4) > records.len();
        if rebuild {
            self.indices.clear();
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
            + self.delta.capacity() * size_of::<u32>()
            + (self.pending.words.capacity() + self.removed.words.capacity()) * size_of::<u64>()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PresortedChange {
    pub appended: bool,
    pub names: bool,
    pub sizes: bool,
    pub dates: bool,
    pub path: bool,
}

impl PresortedChange {
    pub(crate) const APPENDED: Self = Self {
        appended: true,
        names: false,
        sizes: false,
        dates: false,
        path: false,
    };
    pub(crate) const SIZES: Self = Self {
        appended: false,
        names: false,
        sizes: true,
        dates: false,
        path: false,
    };
}

pub(in crate::sync_engine) fn apply_presorted_change(
    cache: &mut PresortedCache,
    record_count: usize,
    indices: impl IntoIterator<Item = u32>,
    change: PresortedChange,
) {
    if change.appended && (change.names || change.sizes || change.dates) {
        let indices: Vec<u32> = indices.into_iter().collect();
        cache.mark_appended(record_count, indices.iter().copied());
        cache.mark_repositioned(
            record_count,
            indices,
            change.names,
            change.sizes,
            change.dates,
        );
    } else if change.appended {
        cache.mark_appended(record_count, indices);
    } else if change.names || change.sizes || change.dates {
        cache.mark_repositioned(
            record_count,
            indices,
            change.names,
            change.sizes,
            change.dates,
        );
    }
    if change.path {
        cache.mark_path_stale();
    }
}

impl VolumeIndex {
    pub fn needs_presorted_column(&self, col: SortColumn) -> bool {
        self.presorted.needs_column(self.records.len(), col)
    }

    pub(crate) fn reset_presorted(&mut self) {
        self.presorted.reset(true);
    }

    pub(crate) fn note_presorted_changed(
        &mut self,
        indices: impl IntoIterator<Item = u32>,
        change: PresortedChange,
    ) {
        apply_presorted_change(&mut self.presorted, self.records.len(), indices, change);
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
#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Vec<FileRecord>, NamePool) {
        let mut arena = NamePool::default();
        let mut records = Vec::new();
        for (name, created_ts) in [
            ("b.TXT", 30),
            ("a.txt", 10),
            ("c.log", 10),
            ("d", 20),
            ("e.TXT", 10),
            ("f.rs", 40),
        ] {
            let (name_offset, name_len, ext_offset) = arena.insert(name);
            records.push(FileRecord {
                frn: records.len() as u64 + 1,
                parent_idx: FileRecord::ROOT_PARENT,
                name_offset,
                name_len,
                ext_offset,
                volume_id: 0,
                flags: 0,
                size: 0,
                modified_ts: 0,
                created_ts,
            });
        }
        (records, arena)
    }

    fn full_sort(
        records: &[FileRecord],
        arena: &NamePool,
        path_cache: &DirectoryPathCache,
        root: &Arc<str>,
        col: SortColumn,
    ) -> Vec<u32> {
        let ctx = cairn_core::SortContext::for_root(records, arena, path_cache, root);
        let mut indices: Vec<u32> = (0..records.len() as u32).collect();
        cairn_core::sort::sort_indices_with_spec(
            &mut indices,
            &ctx,
            &cairn_core::sort::SortSpec::single(col, cairn_core::sort::SortDirection::Ascending),
            &cairn_core::engine::CancellationToken::new(),
        );
        indices
    }

    #[test]
    fn date_created_and_extension_are_supported_and_match_full_sort() {
        assert!(SortColumn::DateCreated.supports_presorted());
        assert!(SortColumn::Extension.supports_presorted());
        assert!(!SortColumn::Length.supports_presorted());
        assert!(!SortColumn::Author.supports_presorted());

        let (records, arena) = fixture();
        let path_cache = DirectoryPathCache::new();
        let root = cairn_core::path_cache::root_path_for_drive('C');
        let mut cache = PresortedCache::default();
        for col in [SortColumn::DateCreated, SortColumn::Extension] {
            cache.ensure_column(col, &records, &arena, &path_cache, &root);
            assert_eq!(
                cache.order(col).expect("column built"),
                full_sort(&records, &arena, &path_cache, &root, col).as_slice(),
                "{col:?}"
            );
        }
    }

    #[test]
    fn reposition_flags_gate_date_created_and_extension_snapshots() {
        let (mut records, mut arena) = fixture();
        let path_cache = DirectoryPathCache::new();
        let root = cairn_core::path_cache::root_path_for_drive('C');
        let mut cache = PresortedCache::default();

        cache.ensure_column(
            SortColumn::DateCreated,
            &records,
            &arena,
            &path_cache,
            &root,
        );
        let before = cache
            .order(SortColumn::DateCreated)
            .expect("built")
            .to_vec();
        records[5].created_ts = 5;
        cache.mark_repositioned(records.len(), [5], false, true, false);
        assert_eq!(
            cache.order(SortColumn::DateCreated),
            Some(before.as_slice()),
            "a size-only change must not invalidate the date-created snapshot"
        );
        cache.mark_repositioned(records.len(), [5], false, false, true);
        assert_eq!(cache.order(SortColumn::DateCreated), None);
        cache.ensure_column(
            SortColumn::DateCreated,
            &records,
            &arena,
            &path_cache,
            &root,
        );
        assert_eq!(
            cache.order(SortColumn::DateCreated),
            Some(
                full_sort(
                    &records,
                    &arena,
                    &path_cache,
                    &root,
                    SortColumn::DateCreated
                )
                .as_slice()
            )
        );

        cache.ensure_column(SortColumn::Extension, &records, &arena, &path_cache, &root);
        let (name_offset, name_len, ext_offset) = arena.insert("f.md");
        records[5].name_offset = name_offset;
        records[5].name_len = name_len;
        records[5].ext_offset = ext_offset;
        cache.mark_repositioned(records.len(), [5], false, true, true);
        assert!(
            cache.order(SortColumn::Extension).is_some(),
            "size and date changes must not invalidate the extension snapshot"
        );
        cache.mark_repositioned(records.len(), [5], true, false, false);
        assert_eq!(cache.order(SortColumn::Extension), None);
        cache.ensure_column(SortColumn::Extension, &records, &arena, &path_cache, &root);
        assert_eq!(
            cache.order(SortColumn::Extension),
            Some(full_sort(&records, &arena, &path_cache, &root, SortColumn::Extension).as_slice())
        );
    }

    #[test]
    fn appended_records_rebuild_past_the_dirty_ratio() {
        let (mut records, mut arena) = fixture();
        let path_cache = DirectoryPathCache::new();
        let root = cairn_core::path_cache::root_path_for_drive('C');
        let mut cache = PresortedCache::default();
        cache.ensure_column(SortColumn::Extension, &records, &arena, &path_cache, &root);

        let first_new = records.len() as u32;
        for name in ["g.c", "h.log", "i.txt"] {
            let (name_offset, name_len, ext_offset) = arena.insert(name);
            let idx = records.len() as u64;
            records.push(FileRecord {
                frn: idx + 1,
                parent_idx: FileRecord::ROOT_PARENT,
                name_offset,
                name_len,
                ext_offset,
                volume_id: 0,
                flags: 0,
                size: 0,
                modified_ts: 0,
                created_ts: 60,
            });
        }
        cache.mark_appended(records.len(), first_new..records.len() as u32);
        assert_eq!(cache.order(SortColumn::Extension), None);
        cache.ensure_column(SortColumn::Extension, &records, &arena, &path_cache, &root);
        assert_eq!(
            cache.order(SortColumn::Extension),
            Some(full_sort(&records, &arena, &path_cache, &root, SortColumn::Extension).as_slice())
        );
    }

    #[test]
    fn mark_path_stale_only_bumps_version_when_path_column_is_cached() {
        let (records, arena) = fixture();
        let path_cache = DirectoryPathCache::new();
        let root = cairn_core::path_cache::root_path_for_drive('C');
        let mut cache = PresortedCache::default();

        cache.ensure_column(SortColumn::Name, &records, &arena, &path_cache, &root);
        let name_version = cache.version;
        cache.mark_path_stale();
        assert_eq!(cache.version, name_version);

        cache.ensure_column(SortColumn::Path, &records, &arena, &path_cache, &root);
        let path_version = cache.version;
        cache.mark_path_stale();
        assert!(cache.version > path_version);
    }
}

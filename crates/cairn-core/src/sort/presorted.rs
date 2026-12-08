// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Resident presorted columns for zero-latency sorting on large datasets.

use super::{
    NameSortEntry, SortColumn, SortContext, cmp_ascii_ignore_case, cmp_indices, cmp_name_entries,
    cmp_name_only, make_name_entry,
};
use crate::arena::NamePool;
use crate::model::FileRecord;
use crate::path_cache::DirectoryPathCache;
use rayon::prelude::*;
use std::cmp::Ordering;
use std::sync::Arc;

/// Presorted arrays of record indices for zero-latency sorting on large datasets.
/// Each presorted index consumes exactly 4 Bytes / record (16 MB for 4 million items).
#[derive(Default, Clone)]
pub struct PresortedIndices {
    pub by_name: Vec<u32>,
    pub by_size: Vec<u32>,
    pub by_date_modified: Vec<u32>,
    pub by_date_created: Vec<u32>,
    pub by_extension: Vec<u32>,
    pub by_path: Vec<u32>,
}

fn build_presorted_by_key<K: Send + Sync>(
    count: u32,
    records: &[FileRecord],
    arena: &NamePool,
    make_key: impl Fn(u32, &FileRecord) -> K + Sync,
    cmp_key: impl Fn(&K, &K) -> Ordering + Sync,
) -> Vec<u32> {
    let mut entries: Vec<(K, NameSortEntry)> = (0..count)
        .into_par_iter()
        .map(|idx| {
            let rec = &records[idx as usize];
            (make_key(idx, rec), make_name_entry(rec, idx, arena))
        })
        .collect();
    entries.par_sort_unstable_by(|(ka, na), (kb, nb)| {
        cmp_key(ka, kb)
            .then_with(|| cmp_name_entries(na, nb, arena))
            .then_with(|| na.idx.cmp(&nb.idx))
    });
    let mut out = Vec::with_capacity(count as usize);
    out.extend(entries.into_iter().map(|(_, n)| n.idx));
    out
}

impl PresortedIndices {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn column_slice(&self, col: SortColumn) -> Option<&[u32]> {
        let slice = match col {
            SortColumn::Name => &self.by_name,
            SortColumn::Size => &self.by_size,
            SortColumn::DateModified => &self.by_date_modified,
            SortColumn::DateCreated => &self.by_date_created,
            SortColumn::Extension => &self.by_extension,
            SortColumn::Path => &self.by_path,
            SortColumn::Length
            | SortColumn::Author
            | SortColumn::Tags
            | SortColumn::Dimensions
            | SortColumn::Framerate => return None,
        };
        (!slice.is_empty()).then_some(slice.as_slice())
    }

    pub fn column_mut(&mut self, col: SortColumn) -> Option<&mut Vec<u32>> {
        match col {
            SortColumn::Name => Some(&mut self.by_name),
            SortColumn::Size => Some(&mut self.by_size),
            SortColumn::DateModified => Some(&mut self.by_date_modified),
            SortColumn::DateCreated => Some(&mut self.by_date_created),
            SortColumn::Extension => Some(&mut self.by_extension),
            SortColumn::Path => Some(&mut self.by_path),
            SortColumn::Length
            | SortColumn::Author
            | SortColumn::Tags
            | SortColumn::Dimensions
            | SortColumn::Framerate => None,
        }
    }

    /// Returns allocated backing bytes across all built presorted columns.
    pub fn allocated_bytes(&self) -> usize {
        (self.by_name.capacity()
            + self.by_size.capacity()
            + self.by_date_modified.capacity()
            + self.by_date_created.capacity()
            + self.by_extension.capacity()
            + self.by_path.capacity())
            * size_of::<u32>()
    }

    /// Ensures a single resident presorted column (`Name`, `Size`, `DateModified`, `DateCreated`, `Extension`, or `Path`) is built.
    /// Builds or updates one column's order under an arbitrary pre-normalized `root`.
    pub fn ensure_column_with_root(
        &mut self,
        col: SortColumn,
        records: &[FileRecord],
        arena: &NamePool,
        path_cache: &DirectoryPathCache,
        root: &Arc<str>,
    ) {
        let count = records.len() as u32;
        if count == 0 || !col.supports_presorted() {
            return;
        }

        match col {
            SortColumn::Name if self.by_name.is_empty() => {
                let mut entries: Vec<NameSortEntry> = (0..count)
                    .into_par_iter()
                    .map(|idx| make_name_entry(&records[idx as usize], idx, arena))
                    .collect();
                entries.par_sort_unstable_by(|a, b| {
                    cmp_name_entries(a, b, arena).then_with(|| a.idx.cmp(&b.idx))
                });
                let mut by_name = Vec::with_capacity(count as usize);
                by_name.extend(entries.into_iter().map(|e| e.idx));
                self.by_name = by_name;
            }
            SortColumn::Size if self.by_size.is_empty() => {
                self.by_size =
                    build_presorted_by_key(count, records, arena, |_, r| r.size, Ord::cmp);
            }
            SortColumn::DateModified if self.by_date_modified.is_empty() => {
                self.by_date_modified =
                    build_presorted_by_key(count, records, arena, |_, r| r.modified_ts, Ord::cmp);
            }
            SortColumn::DateCreated if self.by_date_created.is_empty() => {
                self.by_date_created =
                    build_presorted_by_key(count, records, arena, |_, r| r.created_ts, Ord::cmp);
            }
            SortColumn::Extension if self.by_extension.is_empty() => {
                self.by_extension = build_presorted_by_key(
                    count,
                    records,
                    arena,
                    |_, r| arena.get_ext(r.name_offset, r.name_len, r.ext_offset),
                    |a: &&str, b: &&str| cmp_ascii_ignore_case(a, b),
                );
            }
            SortColumn::Path if self.by_path.is_empty() => {
                let mut by_path: Vec<u32> = (0..count).collect();
                by_path.par_sort_unstable_by(|&a, &b| {
                    let pa = path_cache.get_parent_path_with_root(records, arena, root, a);
                    let pb = path_cache.get_parent_path_with_root(records, arena, root, b);
                    pa.cmp(&pb)
                        .then_with(|| cmp_name_only(records, arena, a, b))
                        .then_with(|| a.cmp(&b))
                });
                self.by_path = by_path;
            }
            SortColumn::Length
            | SortColumn::Author
            | SortColumn::Tags
            | SortColumn::Dimensions
            | SortColumn::Framerate => {}
            SortColumn::Name
            | SortColumn::Size
            | SortColumn::DateModified
            | SortColumn::DateCreated
            | SortColumn::Extension
            | SortColumn::Path => {}
        }
    }

    /// Merges changed/inserted records into the cached column, filtering out `removed` indices.
    pub fn merge_changed(
        &mut self,
        col: SortColumn,
        changed: &mut Vec<u32>,
        removed: impl Fn(u32) -> bool,
        ctx: &SortContext<'_>,
    ) {
        if !col.supports_presorted() {
            return;
        }
        let Some(base) = self.column_mut(col) else {
            return;
        };
        changed.sort_unstable_by(|&a, &b| cmp_indices(col, a, b, ctx).then_with(|| a.cmp(&b)));
        let base_len = base.len();
        let mut merged = Vec::with_capacity(base_len + changed.len());
        let (mut left, mut right) = (0usize, 0usize);
        loop {
            while left < base_len && removed(base[left]) {
                left += 1;
            }
            if left >= base_len || right >= changed.len() {
                break;
            }
            let ord = cmp_indices(col, base[left], changed[right], ctx)
                .then_with(|| base[left].cmp(&changed[right]));
            if ord == Ordering::Greater {
                merged.push(changed[right]);
                right += 1;
            } else {
                merged.push(base[left]);
                left += 1;
            }
        }
        while left < base_len {
            if !removed(base[left]) {
                merged.push(base[left]);
            }
            left += 1;
        }
        merged.extend_from_slice(&changed[right..]);
        *base = merged;
        changed.clear();
    }
}

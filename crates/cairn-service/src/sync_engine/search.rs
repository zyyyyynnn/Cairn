// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::folder_source::FolderSource;
use super::index_source::{IndexSource, SourceStamp};
use super::path_exclusions::PathExclusions;
use super::volume_index::{BitSet, SUBTREE_EXCLUDED, calculate_matched_bytes_for_records};
use super::{MultiVolumeEngine, VolumeIndex};
use crate::exclusion::{ExclusionPath, ExclusionRules};
use cairn_content::ContentSearcher;
use cairn_core::FileRecord;
use cairn_core::engine::CancellationToken;
use cairn_core::frn_index::FrnLookup;
use cairn_core::property_store::SourceId;
use cairn_core::query::{QueryDegradedReason, SourceView};
use cairn_core::sort::{SortColumn, SortDirection, SortSpec};
use cairn_core::syntax::QueryExpr;
use cairn_protocol::message::FileRowData;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

const ALL_FILES_PREFIX_BLOCK_SIZE: usize = 1024;

/// One match the engine found: a record of one indexed source, observed at that source's table
/// generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchResultItem {
    pub source_id: SourceId,
    pub record_idx: u32,
    pub generation: u64,
}

/// The rows a query produced. A whole-volume textless query is answered by the volume's
/// presorted order itself; every other query carries its materialized match list.
pub enum MatchSet {
    Items(MatchedRows),
    AllFiles(AllFilesView),
}

/// Ordered row references kept for subsequent pages of a filtered query.
pub enum MatchedRows {
    SingleSource {
        source_id: SourceId,
        generation: u64,
        indices: Box<[u32]>,
    },
    Merged(Box<[SearchResultItem]>),
}

impl MatchedRows {
    pub fn len(&self) -> usize {
        match self {
            Self::SingleSource { indices, .. } => indices.len(),
            Self::Merged(items) => items.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn iter(
        &self,
    ) -> impl ExactSizeIterator<Item = SearchResultItem> + DoubleEndedIterator + '_ {
        (0..self.len()).map(|i| match self {
            Self::SingleSource {
                source_id,
                generation,
                indices,
            } => SearchResultItem {
                source_id: *source_id,
                generation: *generation,
                record_idx: indices[i],
            },
            Self::Merged(items) => items[i],
        })
    }
}

/// Which indexed source a whole-source presorted view reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllFilesOrigin {
    Volume { drive_letter: char },
    Folder,
}

struct SourceSnapshot<'a> {
    stamp: SourceStamp,
    presorted_version: u64,
    column: Option<&'a [u32]>,
    filter: VisibilityFilter<'a>,
}

/// One source's live records in presorted order, plus the exclusions the query applied.
pub struct AllFilesView {
    pub(crate) source_id: SourceId,
    pub(crate) origin: AllFilesOrigin,
    pub(crate) sort_by: SortColumn,
    pub(crate) sort_asc: bool,
    pub(crate) stamp: SourceStamp,
    pub(crate) presorted_version: u64,
    pub(crate) exclusions: PathExclusions,
    block_prefix: OnceLock<Box<[u32]>>,
}

/// Complete output of one multi-source search.
pub struct SearchOutcome {
    pub rows: MatchSet,
    pub total: usize,
    pub highlight_terms: Vec<String>,
    pub snippets: HashMap<(u32, u64), Vec<String>>,
    pub total_bytes: u64,
    pub applied_sort: SortSpec,
    pub degraded: Option<QueryDegradedReason>,
}

pub(crate) struct SessionQueryOutcome {
    pub session_id: u64,
    pub total_matches: usize,
    pub total_bytes: u64,
    pub applied_sort: SortSpec,
    pub degraded: Option<QueryDegradedReason>,
    pub first_page: Vec<FileRowData>,
}

pub(super) struct PreparedSearch {
    pub(super) excluded_drives: Vec<char>,
    pub(super) excluded_paths: Vec<String>,
    pub(super) query_expr: QueryExpr,
    pub(super) highlight_terms: Vec<String>,
    pub(super) applied_sort: SortSpec,
    pub(super) drive_scope: Option<char>,
    pub(super) presorted_source: Option<SourceId>,
    pub(super) content_plan: Option<(Arc<ContentSearcher>, ContentHits, Vec<String>)>,
    pub(super) source_scope: Option<SourceId>,
}

impl SearchOutcome {
    pub(super) fn empty(
        highlight_terms: Vec<String>,
        applied_sort: SortSpec,
        degraded: Option<QueryDegradedReason>,
    ) -> Self {
        Self {
            rows: MatchSet::Items(MatchedRows::Merged(Box::default())),
            total: 0,
            highlight_terms,
            snippets: HashMap::new(),
            total_bytes: 0,
            applied_sort,
            degraded,
        }
    }
}

#[derive(Clone, Copy)]
enum VisibilityFilter<'a> {
    None,
    TombstonesOnly(&'a [FileRecord]),
    Segment {
        states: &'a [u8],
        records: Option<&'a [FileRecord]>,
    },
    Full {
        exclusions: &'a PathExclusions,
        view: SourceView<'a>,
        records: Option<&'a [FileRecord]>,
    },
    FolderRules {
        rules: &'a ExclusionRules,
        view: SourceView<'a>,
        records: Option<&'a [FileRecord]>,
    },
}

impl<'a> VisibilityFilter<'a> {
    fn for_folder(folder: &'a FolderSource) -> Self {
        let records = folder.has_tombstones().then_some(folder.records());
        let rules = folder.exclusion_rules();
        if rules.is_empty() {
            return match records {
                Some(records) => Self::TombstonesOnly(records),
                None => Self::None,
            };
        }
        Self::FolderRules {
            rules,
            view: folder.view(),
            records,
        }
    }

    fn new(view: &'a AllFilesView, volume: &'a VolumeIndex) -> Self {
        let records = volume.has_tombstones().then_some(volume.records());
        if view.exclusions.is_empty() {
            return match records {
                Some(records) => Self::TombstonesOnly(records),
                None => Self::None,
            };
        }
        if view.exclusions.uses_segment_table() {
            if let Some(states) = view.exclusions.drive_states(volume.drive_letter) {
                return Self::Segment { states, records };
            }
            return match records {
                Some(records) => Self::TombstonesOnly(records),
                None => Self::None,
            };
        }
        Self::Full {
            exclusions: &view.exclusions,
            view: volume.view(),
            records,
        }
    }

    #[inline(always)]
    fn is_visible(self, idx: u32) -> bool {
        match self {
            Self::None => true,
            Self::TombstonesOnly(records) => !records[idx as usize].is_tombstone(),
            Self::Segment { states, records } => {
                if states.get(idx as usize).copied() == Some(SUBTREE_EXCLUDED) {
                    return false;
                }
                records.is_none_or(|recs| !recs[idx as usize].is_tombstone())
            }
            Self::Full {
                exclusions,
                view,
                records,
            } => {
                if let Some(recs) = records
                    && recs[idx as usize].is_tombstone()
                {
                    return false;
                }
                !exclusions.excludes(&view, idx)
            }
            Self::FolderRules {
                rules,
                view,
                records,
            } => {
                if let Some(recs) = records
                    && recs[idx as usize].is_tombstone()
                {
                    return false;
                }
                let path = view.path_cache.get_full_path_with_root(
                    view.records,
                    view.arena,
                    view.root_prefix,
                    idx,
                );
                !rules.excludes(&ExclusionPath::new(&path))
            }
        }
    }
}

impl AllFilesView {
    pub(crate) fn for_volume(
        volume: &VolumeIndex,
        sort_by: SortColumn,
        sort_asc: bool,
        exclusions: PathExclusions,
    ) -> Self {
        let source_id =
            SourceId::for_drive(volume.drive_letter).expect("NTFS drive letter maps to a SourceId");
        Self {
            source_id,
            origin: AllFilesOrigin::Volume {
                drive_letter: volume.drive_letter,
            },
            sort_by,
            sort_asc,
            stamp: volume.stamp(),
            presorted_version: volume.presorted_version(),
            exclusions,
            block_prefix: OnceLock::new(),
        }
    }

    pub(crate) fn for_folder(folder: &FolderSource, sort_by: SortColumn, sort_asc: bool) -> Self {
        Self {
            source_id: folder.source_id,
            origin: AllFilesOrigin::Folder,
            sort_by,
            sort_asc,
            stamp: folder.stamp(),
            presorted_version: folder.presorted_version(),
            exclusions: PathExclusions::new(&HashMap::new(), &[]),
            block_prefix: OnceLock::new(),
        }
    }

    pub(crate) fn visit_visible(
        &self,
        volume: &VolumeIndex,
        offset: usize,
        limit: usize,
        visit: impl FnMut(u32),
    ) -> bool {
        self.visit_visible_until(volume, offset, limit, || false, visit)
    }

    fn materialize_visible(
        &self,
        column: &[u32],
        filter: VisibilityFilter<'_>,
        expected: usize,
        cancel: &CancellationToken,
    ) -> Option<Vec<u32>> {
        let mut visible = Vec::with_capacity(expected);
        let mut prefix = Vec::with_capacity(column.len().div_ceil(ALL_FILES_PREFIX_BLOCK_SIZE) + 1);
        prefix.push(0);
        let mut acc = 0u32;
        for chunk in column.chunks(ALL_FILES_PREFIX_BLOCK_SIZE) {
            if cancel.is_cancelled() {
                return None;
            }
            for &idx in chunk {
                if filter.is_visible(idx) {
                    visible.push(idx);
                    acc = acc.saturating_add(1);
                }
            }
            prefix.push(acc);
        }
        let _ = self.block_prefix.set(prefix.into_boxed_slice());
        Some(visible)
    }

    pub(crate) fn visit_visible_folder(
        &self,
        folder: &FolderSource,
        offset: usize,
        limit: usize,
        visit: impl FnMut(u32),
    ) -> bool {
        self.visit_source(
            offset,
            limit,
            || false,
            visit,
            SourceSnapshot {
                stamp: folder.stamp(),
                presorted_version: folder.presorted_version(),
                column: folder.presorted_order_snapshot(self.sort_by),
                filter: VisibilityFilter::for_folder(folder),
            },
        )
    }

    pub(crate) fn visit_visible_until(
        &self,
        volume: &VolumeIndex,
        offset: usize,
        limit: usize,
        stop: impl Fn() -> bool,
        visit: impl FnMut(u32),
    ) -> bool {
        self.visit_source(
            offset,
            limit,
            stop,
            visit,
            SourceSnapshot {
                stamp: volume.stamp(),
                presorted_version: volume.presorted_version(),
                column: volume.presorted_order_snapshot(self.sort_by),
                filter: VisibilityFilter::new(self, volume),
            },
        )
    }

    fn visit_source(
        &self,
        offset: usize,
        limit: usize,
        stop: impl Fn() -> bool,
        mut visit: impl FnMut(u32),
        snapshot: SourceSnapshot<'_>,
    ) -> bool {
        let SourceSnapshot {
            stamp,
            presorted_version,
            column,
            filter,
        } = snapshot;
        if stamp != self.stamp || presorted_version != self.presorted_version {
            return false;
        }
        let Some(column) = column else {
            return false;
        };
        if limit == 0 {
            return true;
        }

        if matches!(filter, VisibilityFilter::None) {
            return visit_unfiltered_slice(column, self.sort_asc, offset, limit, stop, visit);
        }

        if limit < usize::MAX
            && (offset >= ALL_FILES_PREFIX_BLOCK_SIZE || self.block_prefix.get().is_some())
        {
            let prefix = self.prefix_counts(column, filter);
            visit_with_prefix(column, prefix, self.sort_asc, filter, offset, limit, visit);
            return true;
        }

        let end = offset.saturating_add(limit);
        let mut visible = 0usize;
        let mut stopped = false;
        let mut take = |idx: u32, visible: &mut usize| -> bool {
            if *visible & 0xFFF == 0 && stop() {
                stopped = true;
                return true;
            }
            if *visible >= end {
                return true;
            }
            if !filter.is_visible(idx) {
                return false;
            }
            if *visible >= offset {
                visit(idx);
            }
            *visible += 1;
            *visible >= end
        };
        if self.sort_asc {
            for &idx in column {
                if take(idx, &mut visible) {
                    break;
                }
            }
        } else {
            for &idx in column.iter().rev() {
                if take(idx, &mut visible) {
                    break;
                }
            }
        }
        !stopped
    }

    fn prefix_counts(&self, column: &[u32], filter: VisibilityFilter<'_>) -> &[u32] {
        self.block_prefix.get_or_init(|| {
            let block_counts: Vec<u32> = column
                .par_chunks(ALL_FILES_PREFIX_BLOCK_SIZE)
                .map(|chunk| chunk.iter().filter(|&&idx| filter.is_visible(idx)).count() as u32)
                .collect();
            let mut prefix = Vec::with_capacity(block_counts.len() + 1);
            prefix.push(0);
            let mut acc = 0u32;
            for count in block_counts {
                acc = acc.saturating_add(count);
                prefix.push(acc);
            }
            prefix.into_boxed_slice()
        })
    }
}

fn visit_unfiltered_slice(
    column: &[u32],
    sort_asc: bool,
    offset: usize,
    limit: usize,
    stop: impl Fn() -> bool,
    mut visit: impl FnMut(u32),
) -> bool {
    let len = column.len();
    if offset >= len {
        return true;
    }
    let end = offset.saturating_add(limit).min(len);
    if sort_asc {
        for (i, &idx) in column[offset..end].iter().enumerate() {
            if i & 0xFFF == 0 && stop() {
                return false;
            }
            visit(idx);
        }
    } else {
        let rev_start = len - end;
        let rev_end = len - offset;
        for (i, &idx) in column[rev_start..rev_end].iter().rev().enumerate() {
            if i & 0xFFF == 0 && stop() {
                return false;
            }
            visit(idx);
        }
    }
    true
}

fn visit_with_prefix(
    column: &[u32],
    prefix: &[u32],
    sort_asc: bool,
    filter: VisibilityFilter<'_>,
    offset: usize,
    limit: usize,
    mut visit: impl FnMut(u32),
) {
    let total_visible = *prefix.last().unwrap_or(&0) as usize;
    if offset >= total_visible || limit == 0 {
        return;
    }
    let take_count = limit.min(total_visible - offset);
    let num_blocks = prefix.len().saturating_sub(1);
    if num_blocks == 0 {
        return;
    }

    if sort_asc {
        let end = offset + take_count;
        let mut cursor = offset;
        let mut block_idx = prefix.partition_point(|&c| (c as usize) <= offset) - 1;
        while cursor < end && block_idx < num_blocks {
            let block_start = prefix[block_idx] as usize;
            let block_end = prefix[block_idx + 1] as usize;
            if block_start < block_end {
                let elem_start = block_idx * ALL_FILES_PREFIX_BLOCK_SIZE;
                let elem_end = (elem_start + ALL_FILES_PREFIX_BLOCK_SIZE).min(column.len());
                let block_slice = &column[elem_start..elem_end];
                if block_end - block_start == block_slice.len() {
                    let skip = cursor - block_start;
                    let take = (end - cursor).min(block_slice.len() - skip);
                    for &idx in &block_slice[skip..skip + take] {
                        visit(idx);
                    }
                    cursor += take;
                } else {
                    let mut rank = block_start;
                    for &idx in block_slice {
                        if !filter.is_visible(idx) {
                            continue;
                        }
                        if rank >= cursor {
                            visit(idx);
                            cursor += 1;
                            if cursor >= end {
                                break;
                            }
                        }
                        rank += 1;
                    }
                }
            }
            block_idx += 1;
        }
        return;
    }

    let mut remaining = take_count;
    let mut cursor_end = total_visible - offset;
    let mut block_idx = prefix.partition_point(|&c| (c as usize) < cursor_end) - 1;
    while remaining > 0 {
        let block_start = prefix[block_idx] as usize;
        let block_end = prefix[block_idx + 1] as usize;
        if block_start < block_end {
            let elem_start = block_idx * ALL_FILES_PREFIX_BLOCK_SIZE;
            let elem_end = (elem_start + ALL_FILES_PREFIX_BLOCK_SIZE).min(column.len());
            let block_slice = &column[elem_start..elem_end];
            if block_end - block_start == block_slice.len() {
                let take_end = cursor_end - block_start;
                let take = remaining.min(take_end);
                for &idx in block_slice[take_end - take..take_end].iter().rev() {
                    visit(idx);
                }
                remaining -= take;
                cursor_end -= take;
            } else {
                let mut rank = block_end;
                for &idx in block_slice.iter().rev() {
                    if !filter.is_visible(idx) {
                        continue;
                    }
                    rank -= 1;
                    if rank < cursor_end {
                        visit(idx);
                        remaining -= 1;
                        cursor_end -= 1;
                        if remaining == 0 {
                            break;
                        }
                    }
                }
            }
        }
        if block_idx == 0 {
            break;
        }
        block_idx -= 1;
    }
}

#[cfg(test)]
impl MultiVolumeEngine {
    pub(crate) fn test_items(&self, rows: MatchSet) -> Vec<SearchResultItem> {
        match rows {
            MatchSet::Items(items) => items.iter().collect(),
            MatchSet::AllFiles(view) => match view.origin {
                AllFilesOrigin::Volume { drive_letter } => {
                    let volumes = self.volumes.read().unwrap();
                    let volume = volumes.get(&drive_letter).expect("viewed volume");
                    let mut items = Vec::new();
                    let visible = view.visit_visible(volume, 0, usize::MAX, |idx| {
                        items.push(SearchResultItem {
                            source_id: view.source_id,
                            record_idx: idx,
                            generation: view.stamp.generation,
                        });
                    });
                    if visible { items } else { Default::default() }
                }
                AllFilesOrigin::Folder => {
                    let folders = self.folder_sources.read().unwrap();
                    let folder = folders.get(&view.source_id).expect("viewed folder source");
                    let mut items = Vec::new();
                    let visible = view.visit_visible_folder(folder, 0, usize::MAX, |idx| {
                        items.push(SearchResultItem {
                            source_id: view.source_id,
                            record_idx: idx,
                            generation: view.stamp.generation,
                        });
                    });
                    if visible { items } else { Default::default() }
                }
            },
        }
    }
}

pub(super) struct QuerySource<'a> {
    pub(super) view: SourceView<'a>,
    pub(super) frn_to_idx: &'a FrnLookup,
}

impl<'a> QuerySource<'a> {
    pub(super) fn from_source<S: IndexSource + ?Sized>(source: &'a S) -> Self {
        Self {
            view: source.view(),
            frn_to_idx: source.frn_lookup(),
        }
    }
}

pub(super) enum ContentHits {
    Disjunction(HashMap<SourceId, Vec<u64>>),
    Conjunction(HashMap<SourceId, Vec<u64>>),
    General {
        term_index: HashMap<String, usize>,
        by_source: HashMap<SourceId, Vec<Vec<u64>>>,
    },
}

pub(super) fn folder_is_on_drive(folder: &FolderSource, drive: char) -> bool {
    let bytes = folder.display_root().as_bytes();
    bytes.len() >= 2 && bytes[1] == b':' && (bytes[0] as char).eq_ignore_ascii_case(&drive)
}

fn group_frn_pairs_by_source(pairs: Vec<(u64, u64)>) -> HashMap<SourceId, Vec<u64>> {
    let mut grouped: HashMap<SourceId, Vec<u64>> = HashMap::new();
    for (source_raw, frn) in pairs {
        if let Ok(sid) = u32::try_from(source_raw) {
            grouped.entry(SourceId(sid)).or_default().push(frn);
        }
    }
    grouped
}

pub(super) fn collect_content_hits(
    searcher: &ContentSearcher,
    query_expr: &QueryExpr,
    content_queries: &[String],
    cancel: &CancellationToken,
) -> Option<(ContentHits, Vec<String>)> {
    if cancel.is_cancelled() {
        return None;
    }
    if let Some(terms) = query_expr.pure_content_disjunction() {
        let pairs = match searcher.search_all_frns_union(&terms) {
            Ok(hits) => hits,
            Err(err) => {
                tracing::warn!("content union search for {terms:?} failed: {err}");
                return None;
            }
        };
        if cancel.is_cancelled() || pairs.is_empty() {
            return None;
        }
        return Some((
            ContentHits::Disjunction(group_frn_pairs_by_source(pairs)),
            terms,
        ));
    }

    if is_positive_conjunction(query_expr) {
        let pairs = match searcher.search_terms_all_frns(content_queries) {
            Ok(hits) => hits,
            Err(err) => {
                tracing::warn!("content conjunction search for {content_queries:?} failed: {err}");
                return None;
            }
        };
        if cancel.is_cancelled() || pairs.is_empty() {
            return None;
        }
        return Some((
            ContentHits::Conjunction(group_frn_pairs_by_source(pairs)),
            content_queries.to_vec(),
        ));
    }

    let term_count = content_queries.len();
    let term_index: HashMap<String, usize> = content_queries
        .iter()
        .enumerate()
        .map(|(slot, term)| (term.clone(), slot))
        .collect();
    let mut by_source: HashMap<SourceId, Vec<Vec<u64>>> = HashMap::new();
    for (slot, term) in content_queries.iter().enumerate() {
        if cancel.is_cancelled() {
            return None;
        }
        let pairs = match searcher.search_all_frns(term) {
            Ok(pairs) => pairs,
            Err(err) => {
                tracing::warn!("content search for {term:?} failed: {err}");
                return None;
            }
        };
        for (source_raw, frn) in pairs {
            if let Ok(sid) = u32::try_from(source_raw) {
                by_source
                    .entry(SourceId(sid))
                    .or_insert_with(|| vec![Vec::new(); term_count])[slot]
                    .push(frn);
            }
        }
    }
    if cancel.is_cancelled() {
        return None;
    }
    Some((
        ContentHits::General {
            term_index,
            by_source,
        },
        query_expr.extract_positive_content_queries(),
    ))
}

impl MultiVolumeEngine {
    pub(super) fn all_files_view_drive(&self, drive_scope: Option<char>) -> Option<char> {
        let excluded_drives = self.config.read().unwrap().excluded_drives.clone();
        let volumes = self.volumes.read().unwrap();
        let folders = self.folder_sources.read().unwrap();
        let active_folders: Vec<&FolderSource> =
            folders.values().filter(|f| f.is_active()).collect();
        match drive_scope {
            Some(drive) => volumes
                .values()
                .find(|vol| {
                    vol.drive_letter == drive
                        && vol.is_active(&excluded_drives)
                        && !active_folders
                            .iter()
                            .any(|folder| folder_is_on_drive(folder, drive))
                })
                .map(|vol| vol.drive_letter),
            None => {
                if !active_folders.is_empty() {
                    return None;
                }
                let mut active = volumes
                    .values()
                    .filter(|vol| vol.is_active(&excluded_drives));
                let first = active.next()?;
                active.next().is_none().then_some(first.drive_letter)
            }
        }
    }

    pub(super) fn ensure_presorted_column_for(&self, drive: char, col: SortColumn) {
        let needs_work = self
            .volumes
            .read()
            .unwrap()
            .get(&drive)
            .is_some_and(|volume| volume.needs_presorted_column(col));
        if !needs_work {
            return;
        }
        let mut volumes = self.volumes.write().unwrap();
        if let Some(volume) = volumes.get_mut(&drive) {
            volume.ensure_presorted_column(col);
        }
    }

    pub(super) fn ensure_folder_presorted_column_for(&self, scope: SourceId, col: SortColumn) {
        let needs_work = self
            .folder_sources
            .read()
            .unwrap()
            .get(&scope)
            .is_some_and(|folder| folder.needs_presorted_column(col));
        if !needs_work {
            return;
        }
        let mut folders = self.folder_sources.write().unwrap();
        if let Some(folder) = folders.get_mut(&scope) {
            folder.ensure_presorted_column(col);
        }
    }

    pub(super) fn all_files_outcome(
        volume: &VolumeIndex,
        applied_sort: SortSpec,
        exclusions: PathExclusions,
        cancel: &CancellationToken,
        highlight_terms: Vec<String>,
        degraded: Option<QueryDegradedReason>,
    ) -> SearchOutcome {
        let primary = applied_sort.primary();
        let view = AllFilesView::for_volume(
            volume,
            primary.column,
            primary.direction == SortDirection::Ascending,
            exclusions,
        );
        let (total, view_bytes) = if view.exclusions.is_empty() {
            (volume.live_count() as usize, volume.live_file_bytes())
        } else if view.exclusions.uses_segment_table() {
            let states = view.exclusions.drive_states(volume.drive_letter);
            let records = volume.records();
            let mut total = 0usize;
            let mut root_size = None;
            let mut top_level_bytes = 0u64;
            for (idx, record) in records.iter().enumerate() {
                if idx & 0xFFF == 0 && cancel.is_cancelled() {
                    return SearchOutcome::empty(highlight_terms, applied_sort, degraded);
                }
                if record.is_tombstone()
                    || states.is_some_and(|table| table.get(idx).copied() == Some(SUBTREE_EXCLUDED))
                {
                    continue;
                }
                total += 1;
                if record.parent_idx == idx as u32 {
                    root_size = Some(record.size);
                } else if record.parent_idx == FileRecord::ROOT_PARENT {
                    top_level_bytes = top_level_bytes.saturating_add(record.size);
                }
            }
            (total, root_size.unwrap_or(top_level_bytes))
        } else {
            let Some(column) = volume.presorted_order_snapshot(view.sort_by) else {
                return SearchOutcome::empty(highlight_terms, applied_sort, degraded);
            };
            let filter = VisibilityFilter::new(&view, volume);
            let Some(visible) =
                view.materialize_visible(column, filter, volume.live_count() as usize, cancel)
            else {
                return SearchOutcome::empty(highlight_terms, applied_sort, degraded);
            };
            (visible.len(), volume.calculate_matched_bytes(&visible))
        };
        SearchOutcome {
            rows: MatchSet::AllFiles(view),
            total,
            highlight_terms,
            snippets: HashMap::new(),
            total_bytes: view_bytes,
            applied_sort,
            degraded,
        }
    }

    pub(super) fn folder_all_files_outcome(
        folder: &FolderSource,
        applied_sort: SortSpec,
        cancel: &CancellationToken,
        highlight_terms: Vec<String>,
        degraded: Option<QueryDegradedReason>,
    ) -> SearchOutcome {
        let primary = applied_sort.primary();
        let view = AllFilesView::for_folder(
            folder,
            primary.column,
            primary.direction == SortDirection::Ascending,
        );
        let (total, view_bytes) = {
            let Some(column) = folder.presorted_order_snapshot(primary.column) else {
                return SearchOutcome::empty(highlight_terms, applied_sort, degraded);
            };
            let filter = VisibilityFilter::for_folder(folder);
            let Some(visible) =
                view.materialize_visible(column, filter, folder.live_count() as usize, cancel)
            else {
                return SearchOutcome::empty(highlight_terms, applied_sort, degraded);
            };
            (
                visible.len(),
                calculate_matched_bytes_for_records(folder.records(), &visible),
            )
        };
        SearchOutcome {
            rows: MatchSet::AllFiles(view),
            total,
            highlight_terms,
            snippets: HashMap::new(),
            total_bytes: view_bytes,
            applied_sort,
            degraded,
        }
    }
}

pub(super) fn filter_unique_source_matches(
    view: &SourceView<'_>,
    matches: &mut Vec<u32>,
    exclusions: &PathExclusions,
    cancel: &CancellationToken,
) -> Option<u64> {
    let mut write = 0usize;
    for read in 0..matches.len() {
        if (read & 0xFFF) == 0 && cancel.is_cancelled() {
            return None;
        }
        let idx = matches[read];
        if exclusions.excludes(view, idx) {
            continue;
        }
        matches[write] = idx;
        write += 1;
    }
    matches.truncate(write);
    Some(calculate_matched_bytes_for_records(view.records, matches))
}

fn is_positive_conjunction(expr: &QueryExpr) -> bool {
    match expr {
        QueryExpr::Term(_) => true,
        QueryExpr::And(subs) => !subs.is_empty() && subs.iter().all(is_positive_conjunction),
        _ => false,
    }
}

const HIT_RESOLVE_CHUNK: usize = 16_384;

pub(super) fn hit_bitset_for_source(
    source: &QuerySource<'_>,
    frns: &[u64],
    cancel: &CancellationToken,
) -> BitSet {
    if frns.is_empty() {
        return BitSet::with_capacity(0);
    }
    let total_records = source.view.records.len();
    frns.par_chunks(HIT_RESOLVE_CHUNK)
        .map(|chunk| {
            if cancel.is_cancelled() {
                return BitSet::with_capacity(total_records);
            }
            let mut bits = BitSet::with_capacity(total_records);
            for &frn in chunk {
                if let Some(indices) = source.frn_to_idx.get(frn) {
                    for &idx in indices {
                        bits.insert(idx as usize);
                    }
                }
            }
            bits
        })
        .reduce(
            || BitSet::with_capacity(total_records),
            |mut left, right| {
                left.merge(&right);
                left
            },
        )
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! High-level query execution across indexed sources, extended properties, and multi-key sorting.

use crate::arena::NamePool;
use crate::engine::{
    CancellationToken, ContentHitResolver, EvalContext, execute_query_with_context, glob_match,
};
use crate::filter::DupeMode;
use crate::model::FileRecord;
use crate::path_cache::{
    DirectoryPathCache, MAX_PATH_DEPTH, drive_letter_prefix, strip_device_prefix,
};
use crate::property_store::{PropertyKind, PropertySideTables, SourceId};
use crate::sort::{SortColumn, SortContext, SortDirection, SortSpec, sort_indices_with_spec};
use crate::syntax::{QueryExpr, SearchTerm};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Borrowed read-only projection of one indexed source (NTFS volume or folder source).
#[derive(Clone, Copy)]
pub struct SourceView<'a> {
    pub source_id: SourceId,
    /// Canonical root prefix normalized with a trailing backslash (e.g. `C:\` or `D:\Projects\`).
    pub root_prefix: &'a Arc<str>,
    pub records: &'a [FileRecord],
    pub arena: &'a NamePool,
    pub path_cache: &'a DirectoryPathCache,
    pub generation: u64,
}

impl<'a> SourceView<'a> {
    pub fn drive_letter(&self) -> Option<char> {
        drive_letter_prefix(strip_device_prefix(self.root_prefix))
    }

    pub fn sort_context(&self, properties: Option<&'a PropertySideTables>) -> SortContext<'a> {
        SortContext {
            records: self.records,
            arena: self.arena,
            path_cache: self.path_cache,
            root: self.root_prefix,
            source_id: self.source_id,
            properties,
        }
    }
}

/// Execution policy passed to [`execute_query`].
#[derive(Clone, Default)]
pub struct QueryPolicy<'a> {
    pub sort: SortSpec,
    pub content_hit: Option<ContentHitResolver<'a>>,
    /// Skip per-source sorting when the caller merges and sorts results across multiple sources.
    pub skip_sort: bool,
    /// A precomputed ascending order and its column. Queries whose match set is large relative
    /// to the source can take their order from this slice instead of sorting matches.
    pub presorted_order: Option<(SortColumn, &'a [u32])>,
}

/// Explicit degradation reason emitted when an extended capability was requested while disabled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum QueryDegradedReason {
    PropertyIndexDisabled { requested: Vec<PropertyKind> },
}

/// Complete output of [`execute_query`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryResult {
    pub rows: Vec<u32>,
    pub applied_sort: SortSpec,
    pub highlight_terms: Vec<String>,
    pub degraded: Option<QueryDegradedReason>,
}

/// Evaluates `expr` against `source` honoring `properties`, `policy`, and `cancel`.
pub fn execute_query(
    source: &SourceView<'_>,
    properties: &PropertySideTables,
    expr: &QueryExpr,
    policy: &QueryPolicy<'_>,
    cancel: &CancellationToken,
) -> QueryResult {
    let mut applied_sort = expr
        .extract_sort_spec()
        .unwrap_or_else(|| policy.sort.clone());
    if applied_sort.keys.is_empty() {
        applied_sort = SortSpec::default();
    }
    let presorted_order = policy.presorted_order.and_then(|(column, order)| {
        (single_ascending_column(&applied_sort) == Some(column)).then_some(order)
    });

    let highlight_terms = expr.collect_highlight_terms();
    let degraded = detect_degraded_properties(properties, expr, &applied_sort);

    if cancel.is_cancelled() {
        return QueryResult {
            rows: Vec::new(),
            applied_sort,
            highlight_terms,
            degraded,
        };
    }

    if !properties.is_enabled() && definitely_empty_without_properties(expr) {
        return QueryResult {
            rows: Vec::new(),
            applied_sort,
            highlight_terms,
            degraded,
        };
    }

    let hierarchy = expr.uses_hierarchy().then(|| {
        HierarchyOracle::build(
            source.records,
            source.arena,
            source.root_prefix,
            expr,
            cancel,
        )
    });
    let dupes = expr
        .uses_dupes()
        .then(|| DupeOracle::build(source.records, source.arena, expr, cancel));

    let eval_ctx = EvalContext {
        source_id: source.source_id,
        records: source.records,
        arena: source.arena,
        path_cache: source.path_cache,
        root: source.root_prefix,
        drive_letter: source.drive_letter(),
        content_hit: policy.content_hit,
        properties: Some(properties),
        hierarchy: hierarchy.as_ref(),
        dupes: dupes.as_ref(),
    };

    let eval_expr = if expr.is_unfiltered() {
        QueryExpr::And(Vec::new())
    } else {
        expr.clone()
    };
    let mut matched = execute_query_with_context(&eval_ctx, &eval_expr, cancel);

    if !policy.skip_sort && !cancel.is_cancelled() && matched.len() > 1 {
        let ordered = if wants_presorted_order(&applied_sort, matched.len(), source.records.len()) {
            presorted_order
                .and_then(|order| order_matched_by_presorted(order, &matched, source.records.len()))
        } else {
            None
        };
        if let Some(ordered) = ordered {
            matched = ordered;
        } else {
            let sort_ctx = source.sort_context(Some(properties));
            sort_indices_with_spec(&mut matched, &sort_ctx, &applied_sort, cancel);
        }
    }

    QueryResult {
        rows: matched,
        applied_sort,
        highlight_terms,
        degraded,
    }
}

const PRESORTED_FILTER_MIN_RATIO: usize = 16;

/// Returns the sole column when `spec` has exactly one ascending key.
pub fn single_ascending_column(spec: &SortSpec) -> Option<SortColumn> {
    (spec.keys.len() == 1 && spec.primary().direction == SortDirection::Ascending)
        .then(|| spec.primary().column)
}

fn wants_presorted_order(spec: &SortSpec, matched: usize, total: usize) -> bool {
    single_ascending_column(spec).is_some()
        && total > 0
        && matched.saturating_mul(PRESORTED_FILTER_MIN_RATIO) >= total
}

fn order_matched_by_presorted(order: &[u32], matched: &[u32], total: usize) -> Option<Vec<u32>> {
    if order.is_empty() || total == 0 || matched.is_empty() {
        return None;
    }
    let mut bits = vec![0u64; total.div_ceil(64)];
    for &idx in matched {
        let slot = idx as usize;
        if slot >= total {
            return None;
        }
        bits[slot / 64] |= 1u64 << (slot % 64);
    }
    let mut ordered = Vec::with_capacity(matched.len());
    for &idx in order {
        let slot = idx as usize;
        if slot < total && (bits[slot / 64] >> (slot % 64)) & 1 == 1 {
            ordered.push(idx);
            bits[slot / 64] &= !(1u64 << (slot % 64));
        }
    }
    (ordered.len() == matched.len()).then_some(ordered)
}

pub fn detect_degraded_properties(
    properties: &PropertySideTables,
    expr: &QueryExpr,
    sort: &SortSpec,
) -> Option<QueryDegradedReason> {
    if properties.is_enabled() {
        return None;
    }
    let mut requested = expr.required_property_kinds();
    for key in &sort.keys {
        if let Some(kind) = key.column.property_kind() {
            requested.push(kind);
        }
    }
    if requested.is_empty() {
        return None;
    }
    requested.sort();
    requested.dedup();
    Some(QueryDegradedReason::PropertyIndexDisabled { requested })
}

fn definitely_empty_without_properties(expr: &QueryExpr) -> bool {
    match expr {
        QueryExpr::Term(t) => {
            t.length_filter.is_some()
                || t.author_filter.is_some()
                || t.tags_filter.is_some()
                || t.dimensions_filter.is_some()
                || t.framerate_filter.is_some()
        }
        QueryExpr::And(subs) => subs.iter().any(definitely_empty_without_properties),
        QueryExpr::Or(subs) => {
            !subs.is_empty() && subs.iter().all(definitely_empty_without_properties)
        }
        QueryExpr::Not(_) => false,
    }
}

pub(crate) fn eval_extra_term(
    term: &SearchTerm,
    rec: &FileRecord,
    idx: u32,
    ctx: &EvalContext<'_>,
) -> bool {
    if let Some(df) = &term.depth_filter {
        let Some(h) = ctx.hierarchy else {
            return false;
        };
        let depth = h.depths.get(idx as usize).copied().unwrap_or(0) as u64;
        if !df.matches(depth) {
            return false;
        }
    }

    if term.empty_folder_only
        || term.child_count_filter.is_some()
        || term.child_file_count_filter.is_some()
        || term.child_folder_count_filter.is_some()
    {
        if !rec.is_dir() {
            return false;
        }
        let Some(h) = ctx.hierarchy else {
            return false;
        };
        let (files, folders) = h.child_counts.get(idx as usize).copied().unwrap_or((0, 0));
        let total = (files + folders) as u64;
        if term.empty_folder_only && total != 0 {
            return false;
        }
        if let Some(f) = &term.child_count_filter
            && !f.matches(total)
        {
            return false;
        }
        if let Some(f) = &term.child_file_count_filter
            && !f.matches(files as u64)
        {
            return false;
        }
        if let Some(f) = &term.child_folder_count_filter
            && !f.matches(folders as u64)
        {
            return false;
        }
    }

    if let Some(child_pat) = &term.child_filter {
        if !rec.is_dir() {
            return false;
        }
        let Some(h) = ctx.hierarchy else {
            return false;
        };
        if !h
            .child_matches
            .get(child_pat)
            .and_then(|bits| bits.get(idx as usize))
            .copied()
            .unwrap_or(false)
        {
            return false;
        }
    }

    if let Some(mode) = term.dupe_mode {
        let Some(d) = ctx.dupes else {
            return false;
        };
        if !d.matches(mode, idx) {
            return false;
        }
    }

    if term.length_filter.is_some()
        || term.author_filter.is_some()
        || term.tags_filter.is_some()
        || term.dimensions_filter.is_some()
        || term.framerate_filter.is_some()
    {
        let Some(properties) = ctx.properties else {
            return false;
        };
        let Some(props) = properties.get(ctx.source_id, rec.frn, rec.modified_ts) else {
            return false;
        };
        if let Some(lf) = &term.length_filter
            && !props.length_ms.is_some_and(|ms| lf.matches(ms))
        {
            return false;
        }
        if let Some(pat) = &term.author_filter
            && !props.author.is_some_and(|a| matches_property_text(a, pat))
        {
            return false;
        }
        if let Some(pat) = &term.tags_filter
            && !props.tags.is_some_and(|t| matches_property_text(t, pat))
        {
            return false;
        }
        if let Some(dim_f) = &term.dimensions_filter
            && !props.dimensions.is_some_and(|(w, h)| dim_f.matches(w, h))
        {
            return false;
        }
        if let Some(fps_f) = &term.framerate_filter
            && !props
                .framerate_mfps
                .is_some_and(|mfps| fps_f.matches(mfps as u64))
        {
            return false;
        }
    }

    true
}

#[inline]
fn matches_property_text(value: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        return true;
    }
    if pattern.contains('*') || pattern.contains('?') {
        glob_match(pattern, value, false)
    } else if pattern.is_ascii() && value.is_ascii() {
        value
            .as_bytes()
            .windows(pattern.len())
            .any(|w| w.eq_ignore_ascii_case(pattern.as_bytes()))
    } else {
        value.to_lowercase().contains(&pattern.to_lowercase())
    }
}

#[derive(Default)]
pub(crate) struct HierarchyOracle {
    depths: Vec<u16>,
    child_counts: Vec<(u32, u32)>,
    child_matches: HashMap<String, Vec<bool>>,
}

impl HierarchyOracle {
    fn build(
        records: &[FileRecord],
        arena: &NamePool,
        root: &str,
        expr: &QueryExpr,
        cancel: &CancellationToken,
    ) -> Self {
        let mut need_depth = false;
        let mut need_counts = false;
        let mut child_patterns = Vec::new();
        collect_hierarchy_needs(expr, &mut need_depth, &mut need_counts, &mut child_patterns);
        child_patterns.sort();
        child_patterns.dedup();

        let len = records.len();
        let child_counts = if need_counts {
            let mut counts = vec![(0u32, 0u32); len];
            for (idx, rec) in records.iter().enumerate() {
                if (idx & 0x3FFF) == 0 && cancel.is_cancelled() {
                    return Self::default();
                }
                if rec.is_tombstone()
                    || rec.parent_idx == FileRecord::ROOT_PARENT
                    || rec.parent_idx == idx as u32
                {
                    continue;
                }
                if let Some(entry) = counts.get_mut(rec.parent_idx as usize) {
                    if rec.is_dir() {
                        entry.1 = entry.1.saturating_add(1);
                    } else {
                        entry.0 = entry.0.saturating_add(1);
                    }
                }
            }
            counts
        } else {
            Vec::new()
        };

        let mut child_matches = HashMap::with_capacity(child_patterns.len());
        if !child_patterns.is_empty() {
            for pat in &child_patterns {
                child_matches.insert(pat.clone(), vec![false; len]);
            }
            for (idx, rec) in records.iter().enumerate() {
                if (idx & 0x3FFF) == 0 && cancel.is_cancelled() {
                    return Self::default();
                }
                if rec.is_tombstone()
                    || rec.parent_idx == FileRecord::ROOT_PARENT
                    || rec.parent_idx == idx as u32
                {
                    continue;
                }
                let p_idx = rec.parent_idx as usize;
                if p_idx >= len {
                    continue;
                }
                let name = arena.get_name(rec.name_offset, rec.name_len);
                for pat in &child_patterns {
                    let hits = child_matches.get_mut(pat).expect("inserted pattern");
                    if !hits[p_idx] && matches_property_text(name, pat) {
                        hits[p_idx] = true;
                    }
                }
            }
        }

        let depths = if need_depth && !cancel.is_cancelled() {
            compute_depths(records, root, cancel)
        } else {
            Vec::new()
        };

        Self {
            depths,
            child_counts,
            child_matches,
        }
    }
}

fn collect_hierarchy_needs(
    expr: &QueryExpr,
    need_depth: &mut bool,
    need_counts: &mut bool,
    child_patterns: &mut Vec<String>,
) {
    match expr {
        QueryExpr::Term(t) => {
            if t.depth_filter.is_some() {
                *need_depth = true;
            }
            if t.empty_folder_only
                || t.child_count_filter.is_some()
                || t.child_file_count_filter.is_some()
                || t.child_folder_count_filter.is_some()
            {
                *need_counts = true;
            }
            if let Some(pat) = &t.child_filter {
                child_patterns.push(pat.clone());
            }
        }
        QueryExpr::And(v) | QueryExpr::Or(v) => {
            for s in v {
                collect_hierarchy_needs(s, need_depth, need_counts, child_patterns);
            }
        }
        QueryExpr::Not(inner) => {
            collect_hierarchy_needs(inner, need_depth, need_counts, child_patterns);
        }
    }
}

fn compute_depths(records: &[FileRecord], root: &str, cancel: &CancellationToken) -> Vec<u16> {
    let base_depth = root
        .trim_start_matches('\\')
        .split('\\')
        .filter(|seg| !seg.is_empty())
        .count() as u16;
    let mut depths = vec![0u16; records.len()];
    let mut stack = Vec::with_capacity(32);

    for idx in 0..records.len() {
        if (idx & 0x3FFF) == 0 && cancel.is_cancelled() {
            return Vec::new();
        }
        if depths[idx] != 0 || records[idx].is_tombstone() {
            continue;
        }
        stack.clear();
        let mut curr = idx as u32;
        let mut resolved = base_depth;

        while (curr as usize) < records.len() && stack.len() < MAX_PATH_DEPTH {
            let cur_usize = curr as usize;
            if depths[cur_usize] != 0 {
                resolved = depths[cur_usize].saturating_add(1);
                break;
            }
            stack.push(cur_usize);
            let parent = records[cur_usize].parent_idx;
            if parent == FileRecord::ROOT_PARENT
                || parent == curr
                || stack.contains(&(parent as usize))
            {
                resolved = base_depth;
                break;
            }
            curr = parent;
        }

        for (step, &node) in stack.iter().rev().enumerate() {
            depths[node] = resolved.saturating_add(step as u16);
        }
    }
    depths
}

pub(crate) struct DupeOracle {
    modes: HashMap<DupeMode, Vec<bool>>,
}

impl DupeOracle {
    fn build(
        records: &[FileRecord],
        arena: &NamePool,
        expr: &QueryExpr,
        cancel: &CancellationToken,
    ) -> Self {
        let mut requested = HashSet::new();
        collect_dupe_modes(expr, &mut requested);

        let mut modes = HashMap::with_capacity(requested.len());
        for mode in requested {
            if cancel.is_cancelled() {
                break;
            }
            modes.insert(mode, build_dupe_bitmap(records, arena, mode, cancel));
        }
        Self { modes }
    }

    fn matches(&self, mode: DupeMode, idx: u32) -> bool {
        self.modes
            .get(&mode)
            .and_then(|bits| bits.get(idx as usize))
            .copied()
            .unwrap_or(false)
    }
}

fn collect_dupe_modes(expr: &QueryExpr, out: &mut HashSet<DupeMode>) {
    match expr {
        QueryExpr::Term(t) => {
            if let Some(m) = t.dupe_mode {
                out.insert(m);
            }
        }
        QueryExpr::And(v) | QueryExpr::Or(v) => {
            for s in v {
                collect_dupe_modes(s, out);
            }
        }
        QueryExpr::Not(inner) => collect_dupe_modes(inner, out),
    }
}

fn build_dupe_bitmap(
    records: &[FileRecord],
    arena: &NamePool,
    mode: DupeMode,
    cancel: &CancellationToken,
) -> Vec<bool> {
    let mut out = vec![false; records.len()];
    if cancel.is_cancelled() {
        return out;
    }
    match mode {
        DupeMode::Name | DupeMode::UniqueName => {
            let mut counts: HashMap<&[u8], u32> = HashMap::new();
            for (idx, rec) in records.iter().enumerate() {
                if (idx & 0x3FFF) == 0 && cancel.is_cancelled() {
                    return Vec::new();
                }
                if rec.is_tombstone() {
                    continue;
                }
                let key = arena.get_folded(rec.name_offset, rec.name_len);
                *counts.entry(key).or_insert(0) += 1;
            }
            for (idx, rec) in records.iter().enumerate() {
                if (idx & 0x3FFF) == 0 && cancel.is_cancelled() {
                    return Vec::new();
                }
                if rec.is_tombstone() {
                    continue;
                }
                let key = arena.get_folded(rec.name_offset, rec.name_len);
                let count = counts.get(key).copied().unwrap_or(0);
                out[idx] = match mode {
                    DupeMode::Name => count >= 2,
                    DupeMode::UniqueName => count == 1,
                    _ => unreachable!(),
                };
            }
        }
        DupeMode::Size => {
            let mut counts: HashMap<u64, u32> = HashMap::new();
            for (idx, rec) in records.iter().enumerate() {
                if (idx & 0x3FFF) == 0 && cancel.is_cancelled() {
                    return Vec::new();
                }
                if rec.is_tombstone() || rec.is_dir() {
                    continue;
                }
                *counts.entry(rec.size).or_insert(0) += 1;
            }
            for (idx, rec) in records.iter().enumerate() {
                if (idx & 0x3FFF) == 0 && cancel.is_cancelled() {
                    return Vec::new();
                }
                if rec.is_tombstone() || rec.is_dir() {
                    continue;
                }
                out[idx] = counts.get(&rec.size).copied().unwrap_or(0) >= 2;
            }
        }
        DupeMode::NamePart => {
            let mut counts: HashMap<&[u8], u32> = HashMap::new();
            for (idx, rec) in records.iter().enumerate() {
                if (idx & 0x3FFF) == 0 && cancel.is_cancelled() {
                    return Vec::new();
                }
                if rec.is_tombstone() {
                    continue;
                }
                let key = folded_stem(arena, rec);
                *counts.entry(key).or_insert(0) += 1;
            }
            for (idx, rec) in records.iter().enumerate() {
                if (idx & 0x3FFF) == 0 && cancel.is_cancelled() {
                    return Vec::new();
                }
                if rec.is_tombstone() {
                    continue;
                }
                let key = folded_stem(arena, rec);
                out[idx] = counts.get(key).copied().unwrap_or(0) >= 2;
            }
        }
        DupeMode::NameAndSize => {
            let mut counts: HashMap<(&[u8], u64), u32> = HashMap::new();
            for (idx, rec) in records.iter().enumerate() {
                if (idx & 0x3FFF) == 0 && cancel.is_cancelled() {
                    return Vec::new();
                }
                if rec.is_tombstone() || rec.is_dir() {
                    continue;
                }
                let key = (arena.get_folded(rec.name_offset, rec.name_len), rec.size);
                *counts.entry(key).or_insert(0) += 1;
            }
            for (idx, rec) in records.iter().enumerate() {
                if (idx & 0x3FFF) == 0 && cancel.is_cancelled() {
                    return Vec::new();
                }
                if rec.is_tombstone() || rec.is_dir() {
                    continue;
                }
                let key = (arena.get_folded(rec.name_offset, rec.name_len), rec.size);
                out[idx] = counts.get(&key).copied().unwrap_or(0) >= 2;
            }
        }
    }
    out
}

#[inline]
fn folded_stem<'a>(arena: &'a NamePool, rec: &FileRecord) -> &'a [u8] {
    let folded = arena.get_folded(rec.name_offset, rec.name_len);
    if rec.has_ext() {
        let dot_pos = (rec.ext_offset as usize).saturating_sub(1);
        if dot_pos <= folded.len() {
            return &folded[..dot_pos];
        }
    }
    folded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FLAG_DIRECTORY;
    use crate::syntax::parse_query;

    #[test]
    fn self_parent_cycle_and_pre_cancelled_oracle_return_cleanly() {
        let mut arena = NamePool::default();
        let (off, len, ext) = arena.insert("loopdir");
        let records = vec![FileRecord {
            frn: 10,
            parent_idx: 0,
            name_offset: off,
            name_len: len,
            ext_offset: ext,
            volume_id: 0,
            flags: FLAG_DIRECTORY,
            size: 0,
            modified_ts: 100,
            created_ts: 100,
        }];
        let path_cache = DirectoryPathCache::new();
        let root_prefix = crate::path_cache::root_path_for_drive('C');
        let view = SourceView {
            source_id: SourceId::for_drive('C').unwrap(),
            root_prefix: &root_prefix,
            records: &records,
            arena: &arena,
            path_cache: &path_cache,
            generation: 0,
        };
        let props = PropertySideTables::default();
        let policy = QueryPolicy::default();

        let empty_dir = execute_query(
            &view,
            &props,
            &parse_query("empty:"),
            &policy,
            &CancellationToken::new(),
        );
        assert_eq!(empty_dir.rows, vec![0]);

        let cancel = CancellationToken::new();
        cancel.cancel();
        let cancelled = execute_query(
            &view,
            &props,
            &parse_query("dupe: depth:>0"),
            &policy,
            &cancel,
        );
        assert!(cancelled.rows.is_empty());
    }

    #[test]
    fn presorted_date_created_and_extension_match_full_sort() {
        let mut arena = NamePool::default();
        let mut records = Vec::new();
        for i in 0..32u64 {
            let ext = ["txt", "log", "rs", "TXT"][(i % 4) as usize];
            let (name_offset, name_len, ext_offset) = arena.insert(&format!("file{i:02}.{ext}"));
            records.push(FileRecord {
                frn: i + 1,
                parent_idx: FileRecord::ROOT_PARENT,
                name_offset,
                name_len,
                ext_offset,
                volume_id: 0,
                flags: 0,
                size: i * 10,
                modified_ts: 1000 + i as i64,
                created_ts: 2000 - (i % 8) as i64,
            });
        }
        let path_cache = DirectoryPathCache::new();
        let root_prefix = crate::path_cache::root_path_for_drive('C');
        let view = SourceView {
            source_id: SourceId::for_drive('C').unwrap(),
            root_prefix: &root_prefix,
            records: &records,
            arena: &arena,
            path_cache: &path_cache,
            generation: 0,
        };
        let props = PropertySideTables::default();
        let mut presorted = crate::sort::PresortedIndices::default();
        for col in [SortColumn::DateCreated, SortColumn::Extension] {
            presorted.ensure_column_with_root(col, &records, &arena, &path_cache, &root_prefix);
            let order: &[u32] = match col {
                SortColumn::DateCreated => &presorted.by_date_created,
                SortColumn::Extension => &presorted.by_extension,
                _ => unreachable!(),
            };
            let run = |order: Option<(SortColumn, &[u32])>| {
                execute_query(
                    &view,
                    &props,
                    &parse_query(""),
                    &QueryPolicy {
                        sort: SortSpec::single(col, SortDirection::Ascending),
                        presorted_order: order,
                        ..Default::default()
                    },
                    &CancellationToken::new(),
                )
                .rows
            };
            assert_eq!(run(Some((col, order))), run(None), "{col:?}");
            let other = match col {
                SortColumn::DateCreated => SortColumn::Extension,
                _ => SortColumn::DateCreated,
            };
            assert_eq!(
                run(Some((other, order))),
                run(None),
                "{col:?} mismatched order"
            );
        }
    }
}

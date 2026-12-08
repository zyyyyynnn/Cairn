// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Result table model: the fetched row window, selection, sort, and the viewport state that drives
//! windowed rendering.
//!
//! The table owns viewport state only. Rendering a row stays with the view, and the view asks
//! [`visible_range`] which absolute row indices the current scroll position actually requires. The
//! scroll extent is the server-reported `total_rows`, so the scrollbar reflects the whole result set
//! even while a smaller window has arrived; indices outside [`TableState::loaded_range`] render as
//! loading placeholders and are fetched through the `(offset, limit)` contract.
//!
//! Row indices handed to this type are always *absolute* positions in the result set, never
//! positions inside `rows`, so selection and keyboard navigation keep working when the fetched
//! window moves.
//!
//! ## Design notes
//! - `SELECT_ALL_LIMIT` caps Ctrl+A at 1000 rows, and Ctrl+A selects only the fetched window, never the whole virtual result set, so one bulk action can never collect unbounded rows.
//! - `TableState::selection_anchor` is kept apart from `focused_idx` because focus moves with every Shift extension; a fixed anchor lets extending out and back cover the same range.
//! - `TableState::refresh_rows` merges a newer first page without moving the viewport, because the refresh cannot replace a window the reader paged away from; the window is then marked for revalidation since the first page cannot vouch for rows already on screen. Selection, focus, and anchor follow surviving rows by `(path, name)` identity and drop only rows that disappeared. The scroll position is kept so a background refresh never yanks the reader to the top.
//! - `TableState::apply_page` installs a page at its absolute offset, extending a contiguous or overlapping window and truncating from the edge it grew toward; a page answering a revalidation replaces the stale window outright, and an empty page records its offset so render-driven paging does not ask again every frame.
//! - `TableState::page_request` extends a still-overlapping window from the front to keep visible rows, page-aligns and replaces it when the viewport jumped fully outside, and still fetches the visible range while a revalidation window contains it.
//! - `TableState::note_page_request` remembers the requested offset so the revalidation response replaces the stale window, and a page already in flight when the refresh landed is not mistaken for that replacement.
//! - `TableState::rename_row` renames the loaded row in place, keeping its position, selection and the table order; new-name highlights are cleared because they describe the old text, and the background refresh reconciles the row with the index.
//! - `TableState::select_range` replaces the selection on Shift+click unless Ctrl is also held, and the anchor stays fixed so repeated extensions do not creep.
//! - `TableState::clear_selection` is called when a press lands outside the result rows, so a selected row never survives a click into the search box or sidebar.
//! - `TableState::sole_selected_row` is the target for single-row actions such as rename: exactly one selected row, and it must be inside the fetched window so its name and path are known.
//! - `TableState::set_primary_sort` replaces the sort with one primary key for local listings, which only support the columns their table shows.
//! - `format_timestamp` renders `YYYY.MM.DD HH:mm` in the user's local time through the bounded minute-bucket cache.

use super::columns::{SortColumn, SortDirection, SortSpec};
use cairn_protocol::message::{FileRowData, MAX_SORT_KEYS, SourceId};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;

pub(crate) const OVERSCAN_ROWS: usize = 3;

pub const SELECT_ALL_LIMIT: usize = 1000;

pub fn visible_range(
    scroll_top: f32,
    viewport_height: f32,
    row_height: f32,
    total: usize,
) -> Range<usize> {
    if total == 0 || row_height <= 0.0 || viewport_height <= 0.0 {
        return 0..0;
    }
    let row_h = row_height as f64;
    let vp_h = viewport_height as f64;
    let max_scroll_top = ((total as f64) * row_h - vp_h).max(0.0);
    let scroll_top = (scroll_top as f64).max(0.0).min(max_scroll_top);

    let start_row = (scroll_top / row_h).floor() as usize;
    let visible_rows = (vp_h / row_h).ceil() as usize + 1;

    let start = start_row.saturating_sub(OVERSCAN_ROWS).min(total);
    let end = start_row
        .saturating_add(visible_rows)
        .saturating_add(OVERSCAN_ROWS)
        .min(total);
    start..end
}

pub const MAX_LOADED_ROWS: usize = 2000;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum RowKey {
    Indexed {
        source_id: SourceId,
        frn: u64,
        path_lower: String,
        name_lower: String,
    },
    LocalPath {
        path_lower: String,
        name_lower: String,
    },
}

impl RowKey {
    fn of(row: &FileRowData) -> Self {
        let path_lower = row.path.to_lowercase();
        let name_lower = row.name.to_lowercase();
        if row.frn != 0 {
            Self::Indexed {
                source_id: row.source_id,
                frn: row.frn,
                path_lower,
                name_lower,
            }
        } else {
            Self::LocalPath {
                path_lower,
                name_lower,
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct RowOccurrence {
    key: RowKey,
    rank: usize,
}

#[derive(Clone, Debug)]
struct SelectionSnapshot {
    generation: u64,
    indexed_frns: HashSet<(SourceId, u64)>,
    has_local: bool,
    selected: HashSet<RowOccurrence>,
    focused: Option<RowOccurrence>,
    anchor: Option<RowOccurrence>,
}

impl SelectionSnapshot {
    fn is_empty(&self) -> bool {
        self.selected.is_empty() && self.focused.is_none() && self.anchor.is_none()
    }
}

#[derive(Debug, Default)]
pub struct TableState {
    rows: VecDeque<FileRowData>,
    rows_offset: usize,
    total_rows: usize,
    empty_page_offsets: HashSet<usize>,
    fresh_page_end: usize,
    last_visible_end: usize,
    revalidate: bool,
    revalidate_offset: Option<usize>,
    refresh_generation: u64,
    pending_selection: Option<SelectionSnapshot>,
    pub selected_indices: HashSet<usize>,
    pub focused_idx: Option<usize>,
    pub selection_anchor: Option<usize>,
    pub sort_spec: SortSpec,
    pub scroll_top: f32,
    pub viewport_height: f32,
}

impl TableState {
    pub fn set_rows(&mut self, mut rows: Vec<FileRowData>, total_rows: usize) {
        if rows.len() > MAX_LOADED_ROWS {
            rows.truncate(MAX_LOADED_ROWS);
        }
        self.rows = VecDeque::from(rows);
        self.rows_offset = 0;
        self.total_rows = total_rows;
        self.empty_page_offsets.clear();
        self.empty_page_offsets.shrink_to_fit();
        self.fresh_page_end = self.rows.len();
        self.last_visible_end = 0;
        self.revalidate = false;
        self.revalidate_offset = None;
        self.refresh_generation = self.refresh_generation.wrapping_add(1);
        self.pending_selection = None;
        self.selected_indices.clear();
        self.selected_indices.shrink_to_fit();
        self.focused_idx = None;
        self.selection_anchor = None;
        self.scroll_top = 0.0;
    }

    pub fn clear_empty_pages(&mut self) {
        self.empty_page_offsets.clear();
        self.empty_page_offsets.shrink_to_fit();
    }

    pub fn discard_pending_selection(&mut self) {
        self.pending_selection = None;
    }

    pub fn needs_revalidation(&self) -> bool {
        self.revalidate
    }

    pub fn fresh_top_end(&self) -> usize {
        if self.rows_offset == 0 {
            self.fresh_page_end
        } else {
            0
        }
    }

    pub fn set_last_visible_end(&mut self, visible_end: usize) {
        self.last_visible_end = visible_end;
    }

    pub fn top_page_covers_viewport(&self) -> bool {
        self.rows_offset == 0
            && self.fresh_page_end > 0
            && (self.last_visible_end > 0 || self.scroll_top <= 0.0)
            && self.last_visible_end <= self.fresh_page_end
    }

    fn for_each_ranked(
        rows: &VecDeque<FileRowData>,
        rows_offset: usize,
        range: Range<usize>,
        include: impl Fn(&FileRowData) -> bool,
        mut visit: impl FnMut(usize, &FileRowData, RowOccurrence),
    ) {
        let mut counts: HashMap<RowKey, usize> = HashMap::new();
        for ix in range {
            let Some(local) = ix.checked_sub(rows_offset) else {
                continue;
            };
            let Some(row) = rows.get(local) else {
                continue;
            };
            if !include(row) {
                continue;
            }
            let key = RowKey::of(row);
            let rank = *counts
                .entry(key.clone())
                .and_modify(|c| *c += 1)
                .or_insert(0);
            visit(ix, row, RowOccurrence { key, rank });
        }
    }

    fn capture_selection(&self, generation: u64) -> Option<SelectionSnapshot> {
        if self.selected_indices.is_empty()
            && self.focused_idx.is_none()
            && self.selection_anchor.is_none()
        {
            return None;
        }
        let mut indexed_frns = HashSet::new();
        let mut has_local = false;
        let mut selected = HashSet::new();
        let mut focused = None;
        let mut anchor = None;

        let range = self.loaded_range();
        let rows_offset = self.rows_offset;
        Self::for_each_ranked(
            &self.rows,
            rows_offset,
            range,
            |_| true,
            |ix, row, occ| {
                let is_selected = self.selected_indices.contains(&ix);
                let is_focused = self.focused_idx == Some(ix);
                let is_anchor = self.selection_anchor == Some(ix);
                if is_selected || is_focused || is_anchor {
                    if row.frn != 0 {
                        indexed_frns.insert((row.source_id, row.frn));
                    } else {
                        has_local = true;
                    }
                    if is_selected {
                        selected.insert(occ.clone());
                    }
                    if is_focused {
                        focused = Some(occ.clone());
                    }
                    if is_anchor {
                        anchor = Some(occ);
                    }
                }
            },
        );
        if selected.is_empty() && focused.is_none() && anchor.is_none() {
            return None;
        }
        Some(SelectionSnapshot {
            generation,
            indexed_frns,
            has_local,
            selected,
            focused,
            anchor,
        })
    }

    fn restore_selection_in(
        &mut self,
        snapshot: &mut SelectionSnapshot,
        range: Range<usize>,
        replace_existing: bool,
        consume_matched: bool,
    ) {
        if replace_existing {
            self.selected_indices.clear();
            self.focused_idx = None;
            self.selection_anchor = None;
        }

        let indexed_frns = snapshot.indexed_frns.clone();
        let has_local = snapshot.has_local;
        let rows_offset = self.rows_offset;
        Self::for_each_ranked(
            &self.rows,
            rows_offset,
            range,
            |row| {
                if row.frn != 0 {
                    indexed_frns.contains(&(row.source_id, row.frn))
                } else {
                    has_local
                }
            },
            |ix, _row, occ| {
                let matched_selected = if consume_matched {
                    snapshot.selected.remove(&occ)
                } else {
                    snapshot.selected.contains(&occ)
                };
                if matched_selected {
                    self.selected_indices.insert(ix);
                }
                if snapshot.focused.as_ref() == Some(&occ) {
                    self.focused_idx = Some(ix);
                    if consume_matched {
                        snapshot.focused = None;
                    }
                }
                if snapshot.anchor.as_ref() == Some(&occ) {
                    self.selection_anchor = Some(ix);
                    if consume_matched {
                        snapshot.anchor = None;
                    }
                }
            },
        );

        if !self.selected_indices.is_empty() {
            if self.focused_idx.is_none() {
                self.focused_idx = self
                    .selection_anchor
                    .or_else(|| self.selected_indices.iter().copied().min());
            }
            if self.selection_anchor.is_none() {
                self.selection_anchor = self.focused_idx;
            }
        }
    }

    pub fn refresh_rows(&mut self, mut rows: Vec<FileRowData>, total_rows: usize) -> bool {
        if rows.len() > MAX_LOADED_ROWS {
            rows.truncate(MAX_LOADED_ROWS);
        }
        let fresh_page_end = rows.len().min(total_rows);
        let adopting_top_page = self.rows_offset == 0 || self.rows_offset >= total_rows;
        let stale_loaded_end = if self.rows_offset == 0 {
            self.rows.len().min(total_rows)
        } else {
            0
        };
        let needs_revalidate = !adopting_top_page || stale_loaded_end > fresh_page_end;

        if !needs_revalidate
            && self.rows_offset == 0
            && self.total_rows == total_rows
            && self.rows.len() == rows.len()
            && self.rows.iter().eq(rows.iter())
        {
            self.empty_page_offsets.clear();
            self.empty_page_offsets.shrink_to_fit();
            self.fresh_page_end = fresh_page_end;
            self.revalidate = false;
            self.revalidate_offset = None;
            self.pending_selection = None;
            return false;
        }

        self.refresh_generation = self.refresh_generation.wrapping_add(1);
        let generation = self.refresh_generation;
        let snapshot = match self.pending_selection.take() {
            Some(mut previous) => {
                previous.generation = generation;
                Some(previous)
            }
            None => self.capture_selection(generation),
        };
        self.total_rows = total_rows;
        self.empty_page_offsets.clear();
        self.empty_page_offsets.shrink_to_fit();
        self.fresh_page_end = fresh_page_end;
        self.revalidate_offset = None;

        if self.rows_offset == 0 {
            if rows.len() >= self.rows.len() {
                self.rows = VecDeque::from(rows);
            } else {
                for (slot, fresh) in self.rows.iter_mut().zip(rows) {
                    *slot = fresh;
                }
            }
        } else if self.rows_offset >= total_rows {
            self.rows_offset = 0;
            rows.truncate(total_rows);
            self.rows = VecDeque::from(rows);
        }
        // See docs/engineering/performance.md#21-流式与虚拟化.
        let keep = total_rows
            .saturating_sub(self.rows_offset)
            .min(self.rows.len());
        self.rows.truncate(keep);
        if self.rows.is_empty() {
            self.rows_offset = 0;
        }
        if total_rows == 0 {
            self.scroll_top = 0.0;
        }
        self.selected_indices.clear();
        self.focused_idx = None;
        self.selection_anchor = None;
        self.revalidate = needs_revalidate;

        if let Some(mut snapshot) = snapshot {
            if self.rows_offset == 0 && self.fresh_page_end > 0 {
                self.restore_selection_in(&mut snapshot, 0..self.fresh_page_end, true, false);
            }
            if self.revalidate {
                self.pending_selection = Some(snapshot);
            }
        }
        true
    }

    pub fn apply_page(&mut self, offset: usize, page: Vec<FileRowData>) {
        if self.revalidate {
            if self.revalidate_offset != Some(offset) {
                return;
            }
            self.revalidate = false;
            self.revalidate_offset = None;
            let snapshot = self
                .pending_selection
                .take()
                .filter(|s| s.generation == self.refresh_generation)
                .or_else(|| self.capture_selection(self.refresh_generation));
            self.selected_indices.clear();
            self.focused_idx = None;
            self.selection_anchor = None;
            if page.is_empty() {
                self.rows.clear();
                self.rows_offset = 0;
                self.scroll_top = 0.0;
                self.empty_page_offsets.insert(offset);
                return;
            }
            let mut page = page;
            if page.len() > MAX_LOADED_ROWS {
                page.truncate(MAX_LOADED_ROWS);
            }
            self.empty_page_offsets
                .retain(|&off| off < offset || off >= offset + page.len());
            self.rows = VecDeque::from(page);
            self.rows_offset = offset;
            if let Some(mut snapshot) = snapshot {
                let range = offset..offset + self.rows.len();
                self.restore_selection_in(&mut snapshot, range, true, true);
                if !snapshot.is_empty() {
                    self.pending_selection = Some(snapshot);
                }
            }
            return;
        }

        if page.is_empty() {
            self.empty_page_offsets.insert(offset);
            return;
        }

        self.empty_page_offsets
            .retain(|&off| off < offset || off >= offset + page.len());

        let current_start = self.rows_offset;
        let current_end = self.rows_offset + self.rows.len();
        let page_len = page.len();

        if self.rows.is_empty() {
            let mut page = page;
            if page.len() > MAX_LOADED_ROWS {
                page.truncate(MAX_LOADED_ROWS);
            }
            self.rows = VecDeque::from(page);
            self.rows_offset = offset;
        } else if offset <= current_start && offset + page.len() >= current_start {
            let overlap = (offset + page.len()) - current_start;
            let take_len = page.len() - overlap.min(page.len());
            if take_len > 0 {
                for item in page.into_iter().take(take_len).rev() {
                    self.rows.push_front(item);
                }
                self.rows_offset = offset;
            }
            if self.rows.len() > MAX_LOADED_ROWS {
                self.rows.truncate(MAX_LOADED_ROWS);
                let max_offset = self.rows_offset + self.rows.len();
                self.empty_page_offsets.retain(|&off| off <= max_offset);
            }
        } else if offset <= current_end && offset + page.len() >= current_end {
            let overlap = current_end - offset;
            if overlap < page.len() {
                self.rows.extend(page.into_iter().skip(overlap));
            }
            if self.rows.len() > MAX_LOADED_ROWS {
                let excess = self.rows.len() - MAX_LOADED_ROWS;
                self.rows.drain(0..excess);
                self.rows_offset += excess;
                let min_offset = self.rows_offset;
                self.empty_page_offsets.retain(|&off| off >= min_offset);
            }
        } else if offset >= current_start && offset + page.len() <= current_end {
        } else {
            let mut page = page;
            if page.len() > MAX_LOADED_ROWS {
                page.truncate(MAX_LOADED_ROWS);
            }
            self.rows = VecDeque::from(page);
            self.rows_offset = offset;
            let min_keep = offset.saturating_sub(MAX_LOADED_ROWS);
            let max_keep = offset.saturating_add(MAX_LOADED_ROWS * 2);
            self.empty_page_offsets
                .retain(|&off| off >= min_keep && off <= max_keep);
        }

        if let Some(mut snapshot) = self
            .pending_selection
            .take()
            .filter(|s| s.generation == self.refresh_generation)
        {
            let loaded = self.loaded_range();
            let applied = offset.max(loaded.start)..offset.saturating_add(page_len).min(loaded.end);
            if !applied.is_empty() {
                self.restore_selection_in(&mut snapshot, applied, false, true);
            }
            if !snapshot.is_empty() {
                self.pending_selection = Some(snapshot);
            }
        }
    }

    pub fn row(&self, ix: usize) -> Option<&FileRowData> {
        let local = ix.checked_sub(self.rows_offset)?;
        self.rows.get(local)
    }

    pub fn loaded_range(&self) -> Range<usize> {
        self.rows_offset..self.rows_offset + self.rows.len()
    }

    pub fn is_loaded(&self, ix: usize) -> bool {
        self.loaded_range().contains(&ix)
    }

    pub fn total_rows(&self) -> usize {
        self.total_rows
    }

    pub fn visible_range(&self, row_height: f32) -> Range<usize> {
        visible_range(
            self.scroll_top,
            self.viewport_height,
            row_height,
            self.total_rows,
        )
    }

    pub fn page_request(&self, visible: Range<usize>, page_size: usize) -> Option<(usize, usize)> {
        if self.total_rows == 0 || page_size == 0 || visible.is_empty() {
            return None;
        }
        if self.revalidate && (self.rows_offset != 0 || visible.end > self.fresh_page_end) {
            let offset = (visible.start / page_size * page_size).min(self.total_rows);
            let limit = visible
                .end
                .saturating_sub(offset)
                .max(page_size)
                .min(self.total_rows.saturating_sub(offset));
            return (limit > 0).then_some((offset, limit));
        }
        let loaded = self.loaded_range();
        if loaded.start == 0 && loaded.end >= self.total_rows {
            return None;
        }
        if visible.start >= loaded.start && visible.end <= loaded.end {
            return None;
        }

        let outside = visible.start >= loaded.end || visible.end <= loaded.start;
        if outside {
            let offset = (visible.start / page_size * page_size).min(self.total_rows);
            let limit = (visible.end - offset)
                .max(page_size)
                .min(self.total_rows.saturating_sub(offset));
            return self.requestable_page(offset, limit);
        }

        if visible.end > loaded.end {
            let offset = loaded.end;
            if offset >= self.total_rows {
                return None;
            }
            let limit = (visible.end - offset)
                .max(page_size)
                .min(self.total_rows - offset);
            return self.requestable_page(offset, limit);
        }

        if visible.start < loaded.start {
            let target_start = visible.start / page_size * page_size;
            let limit = (loaded.start - target_start).max(page_size);
            return self.requestable_page(target_start, limit);
        }

        None
    }

    pub fn note_page_request(&mut self, offset: usize) {
        if self.revalidate {
            self.revalidate_offset = Some(offset);
        }
    }

    fn requestable_page(&self, offset: usize, limit: usize) -> Option<(usize, usize)> {
        if limit == 0 || self.empty_page_offsets.contains(&offset) {
            None
        } else {
            Some((offset, limit))
        }
    }

    pub fn rename_row(&mut self, old_path: &str, new_name: &str) -> bool {
        let old = std::path::Path::new(old_path);
        let (Some(parent), Some(name)) =
            (old.parent(), old.file_name().and_then(|name| name.to_str()))
        else {
            return false;
        };
        let Some(row) = self
            .rows
            .iter_mut()
            .find(|row| row.name == name && std::path::Path::new(&row.path) == parent)
        else {
            return false;
        };
        row.name.clear();
        row.name.push_str(new_name);
        row.name_highlights.clear();
        true
    }

    pub fn scroll_extent(&self, row_height: f32) -> f32 {
        self.total_rows as f32 * row_height
    }

    pub fn max_scroll_top(&self, row_height: f32) -> f32 {
        (self.scroll_extent(row_height) - self.viewport_height).max(0.0)
    }

    pub fn set_scroll_top(&mut self, scroll_top: f32, row_height: f32) {
        self.scroll_top = scroll_top.clamp(0.0, self.max_scroll_top(row_height));
    }

    pub fn ensure_row_visible(&mut self, ix: usize, row_height: f32) {
        if self.viewport_height <= 0.0 {
            return;
        }
        let row_top = ix as f32 * row_height;
        let row_bottom = row_top + row_height;
        if row_top < self.scroll_top {
            self.set_scroll_top(row_top, row_height);
        } else if row_bottom > self.scroll_top + self.viewport_height {
            self.set_scroll_top(row_bottom - self.viewport_height, row_height);
        }
    }

    pub fn select_row(&mut self, ix: usize, extend: bool) {
        self.pending_selection = None;
        if extend {
            let anchor = self.selection_anchor.or(self.focused_idx).unwrap_or(ix);
            self.select_range(anchor, ix, true);
            return;
        }
        self.selected_indices.clear();
        self.selected_indices.insert(ix);
        self.focused_idx = Some(ix);
        self.selection_anchor = Some(ix);
    }

    pub fn select_range(&mut self, anchor: usize, ix: usize, additive: bool) {
        self.pending_selection = None;
        if !additive {
            self.selected_indices.clear();
        }
        let (start, end) = if anchor <= ix {
            (anchor, ix)
        } else {
            (ix, anchor)
        };
        self.selected_indices.extend(start..=end);
        self.focused_idx = Some(ix);
        self.selection_anchor = Some(anchor);
    }

    pub fn toggle_row(&mut self, ix: usize) {
        self.pending_selection = None;
        if !self.selected_indices.remove(&ix) {
            self.selected_indices.insert(ix);
        }
        self.focused_idx = Some(ix);
        self.selection_anchor = Some(ix);
    }

    pub fn select_all_loaded(&mut self, limit: usize) -> usize {
        self.pending_selection = None;
        let loaded = self.loaded_range();
        let end = loaded.start.saturating_add(limit.min(loaded.len()));
        self.selected_indices.clear();
        self.selected_indices.extend(loaded.start..end);
        self.focused_idx = self.selected_indices.iter().copied().min();
        self.selection_anchor = self.focused_idx;
        self.selected_indices.len()
    }

    pub fn clear_selection(&mut self) {
        self.pending_selection = None;
        self.selected_indices.clear();
        self.focused_idx = None;
        self.selection_anchor = None;
    }

    pub fn move_selection_up(&mut self, extend: bool) {
        let loaded = self.loaded_range();
        if let Some(curr) = self.focused_idx {
            if !loaded.is_empty() && curr > loaded.start {
                self.select_row(curr - 1, extend);
            }
        } else if !loaded.is_empty() {
            self.select_row(loaded.start, false);
        }
    }

    pub fn move_selection_down(&mut self, extend: bool) {
        let loaded = self.loaded_range();
        let last = loaded.end.saturating_sub(1);
        if let Some(curr) = self.focused_idx {
            if curr < last {
                self.select_row(curr + 1, extend);
            }
        } else if !loaded.is_empty() {
            self.select_row(loaded.start, false);
        }
    }

    pub fn sole_selected_row(&self) -> Option<usize> {
        let mut selected = self.selected_indices.iter();
        let ix = *selected.next()?;
        if selected.next().is_some() || !self.is_loaded(ix) {
            return None;
        }
        Some(ix)
    }

    pub fn target_row(&self) -> Option<usize> {
        self.focused_idx
            .or_else(|| self.selected_indices.iter().copied().min())
    }

    pub fn primary_sort(&self) -> (SortColumn, bool) {
        let primary = self.sort_spec.primary();
        (
            primary.column,
            primary.direction == SortDirection::Ascending,
        )
    }

    pub fn toggle_sort(&mut self, col: SortColumn) {
        self.sort_spec
            .set_or_toggle_primary(col, SortDirection::Ascending);
    }

    pub fn set_primary_sort(&mut self, column: SortColumn, ascending: bool) {
        let direction = if ascending {
            SortDirection::Ascending
        } else {
            SortDirection::Descending
        };
        self.sort_spec = SortSpec::single(column, direction);
    }

    pub fn shift_toggle_sort(&mut self, col: SortColumn) {
        let already_present = self.sort_spec.keys.iter().any(|key| key.column == col);
        if !already_present && self.sort_spec.keys.len() >= MAX_SORT_KEYS {
            return;
        }
        self.sort_spec
            .shift_toggle_column(col, SortDirection::Ascending);
    }

    pub fn reverse_primary_sort(&mut self) {
        if let Some(primary) = self.sort_spec.keys.first_mut() {
            primary.direction = primary.direction.flipped();
        }
    }

    pub fn sort_rank(&self, col: SortColumn) -> Option<(usize, bool)> {
        self.sort_spec
            .keys
            .iter()
            .enumerate()
            .find(|(_, key)| key.column == col)
            .map(|(ix, key)| (ix + 1, key.direction == SortDirection::Ascending))
    }

    pub fn remove_sort_column(&mut self, col: SortColumn) -> bool {
        let before = self.sort_spec.keys.len();
        self.sort_spec.keys.retain(|key| key.column != col);
        if self.sort_spec.keys.len() == before {
            return false;
        }
        if self.sort_spec.keys.is_empty() {
            self.sort_spec = SortSpec::default();
        }
        true
    }
}

pub fn format_timestamp(ts: i64) -> String {
    crate::table::presentation::format_timestamp_cached(ts).to_string()
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;

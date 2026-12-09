// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Selection-driven file actions, table scrolling, and clipboard operations for the result list.

use crate::app::{CairnApp, join_row_path, layout};
use crate::search::ResultSetChange;
use crate::search::filters::FilterCategory;
use crate::shell::commands::*;
use crate::shell::location::ActiveLocation;
use crate::shell::os::{copy_lines, open_file, open_folder_and_select, show_properties_dialog};
use crate::shell::reveal::{MAX_REVEAL_TARGETS, reveal_targets};
use crate::table::model::SELECT_ALL_LIMIT;
use cairn_core::format::format_count;
use fluent_bundle::FluentArgs;
use gpui_kit::gpui::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableScroll {
    Left,
    Right,
    Start,
    End,
}

impl CairnApp {
    pub fn move_selection(
        &mut self,
        forwards: bool,
        extend: bool,
        row_height: Pixels,
        cx: &mut Context<'_, Self>,
    ) {
        cairn_ui::focus::set_keyboard_navigation(true, cx);
        self.results.snippet_preview = None;
        let before = self.results.table.focused_idx;
        if forwards {
            self.results.table.move_selection_down(extend);
        } else {
            self.results.table.move_selection_up(extend);
        }
        if self.results.table.focused_idx != before
            && let Some(ix) = self.results.table.focused_idx
        {
            let current = self.scrolled_pixels();
            self.results.table.scroll_top = current;
            self.results
                .table
                .ensure_row_visible(ix, f32::from(row_height));
            if self.results.table.scroll_top != current {
                self.results
                    .rows_scroll
                    .handle
                    .set_offset(point(px(0.0), -px(self.results.table.scroll_top)));
            }
            self.ensure_visible_rows_loaded(row_height, cx);
        }
        self.discard_rename_off_row(cx);
        cx.notify();
    }

    pub fn select_previous_row(
        &mut self,
        _: &SelectPreviousRow,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let extend = window.modifiers().shift;
        self.move_selection(false, extend, layout::row_height(window), cx);
        self.focus_table_after_arrow(window, cx);
    }

    pub fn select_next_row(
        &mut self,
        _: &SelectNextRow,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let extend = window.modifiers().shift;
        self.move_selection(true, extend, layout::row_height(window), cx);
        self.focus_table_after_arrow(window, cx);
    }

    pub(super) fn focus_table_after_arrow(&self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.results.table.focused_idx.is_some() {
            self.results.results_focus.focus(window, cx);
        }
    }

    pub fn scroll_table(&mut self, request: TableScroll, cx: &mut Context<'_, Self>) {
        cairn_ui::focus::set_keyboard_navigation(true, cx);
        self.results.snippet_preview = None;
        let offset = self.results.table_scroll.offset();
        let furthest = self.results.table_scroll.max_offset().x;
        let step = self.results.table_scroll.bounds().size.width * layout::TABLE_SCROLL_STEP_FACTOR;
        let target = match request {
            TableScroll::Left => (offset.x + step).min(px(0.)),
            TableScroll::Right => (offset.x - step).max(-furthest),
            TableScroll::Start => px(0.),
            TableScroll::End => -furthest,
        };
        self.results
            .table_scroll
            .set_offset(point(target, offset.y));
        cx.notify();
    }

    pub fn scroll_table_left(
        &mut self,
        _: &ScrollTableLeft,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.scroll_table(TableScroll::Left, cx);
    }

    pub fn scroll_table_right(
        &mut self,
        _: &ScrollTableRight,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.scroll_table(TableScroll::Right, cx);
    }

    pub fn scroll_table_start(
        &mut self,
        _: &ScrollTableStart,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.scroll_table(TableScroll::Start, cx);
    }

    pub fn scroll_table_end(
        &mut self,
        _: &ScrollTableEnd,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.scroll_table(TableScroll::End, cx);
    }

    pub fn focus_search_box(
        &mut self,
        _: &FocusSearchBox,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.dismiss_result_selection_on_chrome_press(cx);
        self.close_group(cx);
        self.query.search_input.select_all();
        self.query.search_focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn dismiss_result_selection(&mut self, cx: &mut Context<'_, Self>) {
        if self.results.table.selected_indices.is_empty()
            && self.results.table.focused_idx.is_none()
            && self.results.table.selection_anchor.is_none()
        {
            return;
        }
        self.results.table.clear_selection();
        self.results.snippet_preview = None;
        cairn_ui::focus::set_keyboard_navigation(false, cx);
        cx.notify();
    }

    pub(crate) fn dismiss_result_selection_on_chrome_press(&mut self, cx: &mut Context<'_, Self>) {
        if !self.location_profile().preserves_selection_on_chrome_press {
            self.dismiss_result_selection(cx);
        }
    }

    pub(crate) fn clear_query_and_scope(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.active_location().is_recycle_bin() {
            self.clear_bin_filter(window, cx);
            return;
        }
        self.update_current_nav_state_text();
        self.query.search_input.clear();
        self.query.active_filter = FilterCategory::All;
        self.query.source_scope = None;
        self.record_nav_state();
        self.request_result_set(ResultSetChange::Replace, cx);
        self.query.search_focus.focus(window, cx);
        cx.notify();
    }

    pub fn escape_query(
        &mut self,
        _: &EscapeQuery,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.rename.draft.is_some() {
            self.cancel_rename(window, cx);
            return;
        }
        if self.close_group(cx) {
            self.query.search_focus.focus(window, cx);
            cx.notify();
            return;
        }
        if !self.toast.is_hidden() {
            self.dismiss_toast(cx);
            return;
        }
        if self.dismiss_snippet_preview(window, cx) {
            return;
        }
        if self.close_settings_tab_if_active(window, cx) {
            return;
        }
        if self.active_location().is_recycle_bin() {
            if !self.query.search_input.text.trim().is_empty() {
                self.clear_bin_filter(window, cx);
                return;
            }
            self.return_from_recycle_bin(window, cx);
            return;
        }
        if self.query.is_searching() && self.has_query() {
            self.cancel_in_flight_query(cx);
            return;
        }
        if self.has_query() {
            self.clear_query_and_scope(window, cx);
            return;
        }
        self.hide_to_tray(cx);
    }
    pub fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<'_, Self>) {
        let results_active = !self.results.table.selected_indices.is_empty()
            || self.results.results_focus.contains_focused(window, cx);
        if self.query.search_focus.is_focused(window) && !results_active {
            self.query.search_input.select_all();
            cx.notify();
            return;
        }
        if self.results.table.total_rows() == 0 {
            return;
        }

        let loaded = self.results.table.loaded_range().len();
        let selected = self.results.table.select_all_loaded(SELECT_ALL_LIMIT);
        if selected == 0 {
            return;
        }
        if loaded > SELECT_ALL_LIMIT {
            let title = self.i18n.get_text("selection_limit_title");
            let mut args = FluentArgs::new();
            args.set("count", SELECT_ALL_LIMIT as i64);
            args.set("count_text", format_count(SELECT_ALL_LIMIT));
            let message = self
                .i18n
                .get_text_with_args("selection_limit_message", &args);
            self.show_info_toast(title, message, cx);
        }
        cx.notify();
    }

    pub(super) fn open_target_row(&self) {
        match self.active_location() {
            ActiveLocation::RecycleBin => {
                if let Some(item) = self.target_bin_item()
                    && let Err(error) = open_file(&item.fs_path)
                {
                    tracing::warn!("open recycle-bin item failed: {error}");
                }
            }
            ActiveLocation::Index => {
                if let Some(path) = self.target_full_path()
                    && let Err(error) = open_file(&path)
                {
                    tracing::warn!("open selected row failed: {error}");
                }
            }
        }
    }

    pub fn open_selected(
        &mut self,
        _: &OpenSelected,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.rename.draft.is_some() {
            if self
                .rename
                .input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            {
                return;
            }
            self.discard_rename(cx);
        }
        self.open_target_row();
        cx.notify();
    }

    pub fn reveal_selected_location(
        &mut self,
        _: &RevealSelectedLocation,
        _w: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.location_profile().supports_reveal {
            return;
        }
        let paths = self.collect_selected_paths();
        let targets = reveal_targets(&paths);
        if targets.len() > MAX_REVEAL_TARGETS {
            let title = self.i18n.get_text("reveal_limit_title");
            let mut args = FluentArgs::new();
            args.set("count", targets.len() as i64);
            args.set("count_text", format_count(targets.len()));
            args.set("limit", MAX_REVEAL_TARGETS as i64);
            args.set("limit_text", format_count(MAX_REVEAL_TARGETS));
            let message = self.i18n.get_text_with_args("reveal_limit_message", &args);
            self.show_info_toast(title, message, cx);
            cx.notify();
            return;
        }
        if targets.is_empty() {
            if let Some(path) = self.target_full_path()
                && let Err(error) = open_folder_and_select(&path)
            {
                tracing::warn!("reveal selected location failed: {error}");
            }
        } else {
            for path in targets {
                if let Err(error) = open_folder_and_select(&path) {
                    tracing::warn!("reveal selected location failed: {error}");
                }
            }
        }
        cx.notify();
    }

    pub fn copy_full_paths(
        &mut self,
        _: &CopyFullPaths,
        _w: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let paths = self.collect_selected_paths();
        copy_lines(&paths);
        cx.notify();
    }

    pub fn target_row_ix(&self) -> Option<usize> {
        let ix = self.results.table.target_row()?;
        self.results.table.is_loaded(ix).then_some(ix)
    }

    pub fn rename_target_ix(&self) -> Option<usize> {
        if !self.location_profile().supports_rename {
            return None;
        }
        self.results.table.sole_selected_row()
    }

    pub fn target_full_path(&self) -> Option<String> {
        let ix = self.target_row_ix()?;
        let row = self.results.table.row(ix)?;
        Some(join_row_path(&row.path, &row.name))
    }

    pub fn search_in_selected_directory(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.location_profile().supports_reveal {
            return;
        }
        let dir = {
            let Some(ix) = self.target_row_ix() else {
                return;
            };
            let Some(row) = self.results.table.row(ix) else {
                return;
            };
            if row.is_dir {
                join_row_path(&row.path, &row.name)
            } else {
                row.path.clone()
            }
        };
        self.search_in_directory(&dir, window, cx);
    }

    pub fn collect_selected_paths(&self) -> Vec<String> {
        self.selection_indices()
            .iter()
            .filter_map(|ix| self.results.table.row(*ix))
            .map(|row| join_row_path(&row.path, &row.name))
            .collect()
    }

    pub fn collect_selected_names(&self) -> Vec<String> {
        self.selection_indices()
            .iter()
            .filter_map(|ix| self.results.table.row(*ix))
            .map(|row| row.name.clone())
            .collect()
    }

    pub fn selection_indices(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = if self.results.table.selected_indices.is_empty() {
            self.target_row_ix().into_iter().collect()
        } else {
            self.results
                .table
                .selected_indices
                .iter()
                .copied()
                .filter(|ix| self.results.table.is_loaded(*ix))
                .collect()
        };
        indices.sort_unstable();
        indices
    }

    pub fn show_selected_properties(&mut self, cx: &mut Context<'_, Self>) {
        if !self.location_profile().supports_properties_dialog {
            return;
        }
        if let Some(path) = self.target_full_path()
            && let Err(error) = show_properties_dialog(&path)
        {
            tracing::warn!("show properties dialog failed: {error}");
        }
        cx.notify();
    }

    pub fn show_properties(
        &mut self,
        _: &ShowProperties,
        _w: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.show_selected_properties(cx);
    }

    pub(crate) fn restore_result_tooltips(&mut self, cx: &mut Context<'_, Self>) {
        if self.tooltip_suppression.restore() {
            cx.notify();
        }
    }

    pub fn focus_row_for_context(&mut self, ix: usize, cx: &mut Context<'_, Self>) {
        self.results.snippet_preview = None;
        if !self.results.table.selected_indices.contains(&ix) {
            self.results.table.select_row(ix, false);
        }
        self.discard_rename_off_row(cx);
    }

    pub fn select_row_by_pointer(
        &mut self,
        ix: usize,
        add_to_selection: bool,
        extend_selection: bool,
        is_double_click: bool,
        row_height: Pixels,
        cx: &mut Context<'_, Self>,
    ) {
        cairn_ui::focus::set_keyboard_navigation(false, cx);
        self.results.snippet_preview = None;
        if extend_selection {
            let anchor = self
                .results
                .table
                .selection_anchor
                .or(self.results.table.focused_idx)
                .unwrap_or(ix);
            self.results
                .table
                .select_range(anchor, ix, add_to_selection);
        } else if add_to_selection {
            self.results.table.toggle_row(ix);
        } else {
            self.results.table.select_row(ix, false);
        }
        self.discard_rename_off_row(cx);
        if is_double_click {
            self.open_target_row();
        }
        self.ensure_visible_rows_loaded(row_height, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use crate::app::CairnApp;
    use crate::app::test_support::with_test_app;
    use cairn_protocol::message::FileRowData;
    use gpui_kit::gpui::{AppContext as _, Context, Window, WindowOptions};

    fn with_app(case: impl FnOnce(&mut CairnApp, &mut Window, &mut Context<'_, CairnApp>)) {
        with_test_app(|cx| {
            gpui_kit::init(cx);
            let _ = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    ..Default::default()
                },
                cx,
                |window, cx| {
                    let app = cx.new(|cx| CairnApp::new(window, cx));
                    app.update(cx, |this, cx| case(this, window, cx));
                    cx.quit();
                    app
                },
            );
        });
    }

    fn row(name: &str, path: &str, is_dir: bool) -> FileRowData {
        FileRowData {
            name: name.to_string(),
            path: path.to_string(),
            is_dir,
            ..Default::default()
        }
    }

    #[test]
    fn search_in_selected_directory_uses_parent_for_files_and_own_path_for_folders() {
        with_app(|this, window, cx| {
            this.search_in_selected_directory(window, cx);
            assert!(
                this.query.search_input.text.is_empty(),
                "no selection must leave the query untouched"
            );

            this.results.table.set_rows(
                vec![
                    row("notes.txt", r"C:\Work\Docs", false),
                    row("Sub", r"C:\Work\Docs", true),
                ],
                2,
            );

            this.results.table.select_row(0, false);
            this.search_in_selected_directory(window, cx);
            assert_eq!(this.query.search_input.text, r#"parent:"C:\Work\Docs""#);
            assert_eq!(
                this.query.source_scope,
                cairn_protocol::message::SourceId::for_drive('C')
            );

            this.results.table.set_rows(
                vec![
                    row("notes.txt", r"C:\Work\Docs", false),
                    row("Sub", r"C:\Work\Docs", true),
                ],
                2,
            );
            this.results.table.select_row(1, false);
            this.search_in_selected_directory(window, cx);
            assert_eq!(this.query.search_input.text, r#"parent:"C:\Work\Docs\Sub""#);
        });
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Multi-tab state model: one live search state plus stored inactive tabs.
//!
//! The active search tab's domains live in `CairnApp`'s `query`, `results` and
//! `nav_history` fields so existing call sites keep reading the live tab.
//! Inactive search tabs keep their domains in this module; switching swaps the
//! live fields with the stored entry. The active search entry therefore holds
//! a stale copy until the next switch swaps the live state back into it.
//! A settings tab carries no search state: while it is active the live fields
//! still belong to its origin search tab.

use super::{COLUMN_WIDTH_STORAGE_UNIT, CairnApp, QueryDomain, ResultsDomain, layout};
use crate::search::filters::FilterCategory;
use crate::search::input::{QueryTextMetrics, SearchInputState};
use crate::shell::commands::{
    CloseCurrentTab, NewSearchTab, NextTab, OpenSettingsTab, PreviousTab,
};
use crate::shell::nav_history::{NavHistory, NavState};
use crate::shell::settings::AppSettings;
use crate::table::columns::{ColumnWidths, SortSpec};
use crate::table::model::TableState;
use crate::table::scroll::ScrollSync;
use gpui_kit::gpui::{Context, ScrollHandle, Window};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SettingsSection {
    #[default]
    General,
    Search,
    Sources,
    Indexing,
    Journal,
    About,
}

impl SettingsSection {
    pub(crate) const ALL: [SettingsSection; 6] = [
        SettingsSection::General,
        SettingsSection::Search,
        SettingsSection::Sources,
        SettingsSection::Indexing,
        SettingsSection::Journal,
        SettingsSection::About,
    ];

    pub(crate) fn tab_title_key(self) -> &'static str {
        match self {
            SettingsSection::General => "settings_section_general",
            SettingsSection::Search => "settings_section_search",
            SettingsSection::Sources => "settings_section_sources",
            SettingsSection::Indexing => "settings_section_indexing",
            SettingsSection::Journal => "settings_section_journal",
            SettingsSection::About => "settings_section_about",
        }
    }
}

pub(crate) struct SearchTabState {
    pub(crate) id: u64,
    pub(crate) query: QueryDomain,
    pub(crate) results: ResultsDomain,
    pub(crate) nav_history: NavHistory,
    pub(crate) recycle_bin: crate::shell::recycle_bin::RecycleBinView,
    pub(crate) dirty: bool,
}

impl SearchTabState {
    pub(crate) fn new(cx: &mut Context<'_, CairnApp>, settings: &AppSettings) -> Self {
        let mut table = TableState::default();
        table.sort_spec = SortSpec::parse_clause(&settings.columns.sort_spec).unwrap_or_default();
        let column_widths = ColumnWidths {
            name: (settings.columns.name_width / COLUMN_WIDTH_STORAGE_UNIT)
                .max(layout::NAME_MIN_COLUMN),
            path: (settings.columns.path_width / COLUMN_WIDTH_STORAGE_UNIT)
                .max(layout::PATH_MIN_COLUMN),
            size: (settings.columns.size_width / COLUMN_WIDTH_STORAGE_UNIT)
                .max(layout::SIZE_COLUMN),
            date: (settings.columns.modified_width / COLUMN_WIDTH_STORAGE_UNIT)
                .max(layout::DATE_COLUMN),
        };
        Self {
            id: 0,
            query: QueryDomain {
                search_input: SearchInputState::default(),
                query_text_metrics: Rc::new(RefCell::new(QueryTextMetrics::default())),
                search_focus: cx.focus_handle().tab_stop(true),
                case_sensitive: false,
                whole_word: false,
                match_path: false,
                match_mode: crate::search::QueryMatchMode::default(),
                active_filter: FilterCategory::All,
                source_scope: None,
                active_session_id: None,
                rejection: None,
                degraded: None,
                is_fetching_more: false,
                next_page_request_id: 0,
                in_flight_page_id: None,
                coordinator: crate::search::coordinator::SearchCoordinator::default(),
                text_selection_anchor: None,
            },
            results: ResultsDomain {
                results_focus: cx.focus_handle().tab_stop(true),
                rows_scroll: ScrollSync::new(ScrollHandle::new()),
                table_scroll: ScrollHandle::new(),
                table,
                summary: Default::default(),
                column_widths,
                column_drag: None,
                snippet_preview: None,
                has_presented_results: false,
            },
            nav_history: NavHistory::new(NavState {
                text: String::new(),
                filter: FilterCategory::All,
                source_scope: None,
            }),
            recycle_bin: crate::shell::recycle_bin::RecycleBinView::closed(),
            dirty: false,
        }
    }

    fn invalidate_in_flight(&mut self) {
        let had_pending_work = self.query.active_session_id.is_some()
            || !self.query.search_input.text.trim().is_empty()
            || self.query.coordinator.is_searching();
        self.query.coordinator.invalidate_in_flight();
        self.query.active_session_id = None;
        self.query.cancel_in_flight_page();
        if had_pending_work {
            self.dirty = true;
        }
    }
}

pub(crate) enum TabKind {
    Search(Box<SearchTabState>),
    Settings {
        section: SettingsSection,
        return_to: u64,
    },
}

pub(crate) struct TabManager {
    entries: Vec<TabKind>,
    active: usize,
    next_id: u64,
    live_search_id: u64,
}

impl TabManager {
    pub(crate) fn initial(stored: SearchTabState) -> Self {
        let mut stored = stored;
        stored.id = 1;
        Self {
            entries: vec![TabKind::Search(Box::new(stored))],
            active: 0,
            next_id: 2,
            live_search_id: 1,
        }
    }

    fn search_index_of(&self, id: u64) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| matches!(entry, TabKind::Search(state) if state.id == id))
    }

    fn first_search_index(&self) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| matches!(entry, TabKind::Search(_)))
    }

    fn search_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| matches!(entry, TabKind::Search(_)))
            .count()
    }
}

pub(crate) struct TabStripItem {
    pub(crate) index: usize,
    pub(crate) is_settings: bool,
    pub(crate) title: String,
    pub(crate) dirty: bool,
    pub(crate) is_active: bool,
}

pub(crate) fn leaf_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    match trimmed.rsplit(['\\', '/']).next() {
        Some(leaf) if !leaf.is_empty() => leaf.to_string(),
        _ => trimmed.to_string(),
    }
}

fn parent_term_range(text: &str) -> Option<(usize, usize, String)> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 7 <= bytes.len() {
        let at_token_start = i == 0 || bytes[i - 1].is_ascii_whitespace();
        if at_token_start && bytes[i..i + 7].eq_ignore_ascii_case(b"parent:") {
            let value_start = i + 7;
            if bytes.get(value_start) == Some(&b'"') {
                let mut j = value_start + 1;
                while j < bytes.len() && bytes[j] != b'"' {
                    j += 1;
                }
                if j >= bytes.len() {
                    return Some((i, bytes.len(), text[value_start + 1..].to_string()));
                }
                return Some((i, j + 1, text[value_start + 1..j].to_string()));
            }
            let mut j = value_start;
            while j < bytes.len() && !bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            return Some((i, j, text[value_start..j].to_string()));
        }
        i += 1;
    }
    None
}

pub(crate) fn parent_term_dir(text: &str) -> Option<String> {
    parent_term_range(text).map(|(_, _, dir)| dir)
}

pub(crate) fn strip_parent_term(text: &str) -> String {
    let Some((start, end, _)) = parent_term_range(text) else {
        return text.to_string();
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(text[..start].trim_end());
    let rest = text[end..].trim_start();
    if !out.is_empty() && !rest.is_empty() {
        out.push(' ');
    }
    out.push_str(rest);
    out
}

fn with_parent_term(text: &str, dir: &str) -> String {
    let cleaned = strip_parent_term(text);
    let term = format!("parent:\"{}\"", dir.replace('/', "\\"));
    if cleaned.trim().is_empty() {
        term
    } else {
        format!("{term} {cleaned}")
    }
}

impl CairnApp {
    fn effective_search_index(&self) -> Option<usize> {
        self.tabs
            .search_index_of(self.tabs.live_search_id)
            .or_else(|| self.tabs.first_search_index())
    }

    fn queue_in_flight_cancel(&self, query_id: Option<u64>) {
        if let Some(query_id) = query_id {
            self.spawn_queued_cancels(vec![query_id]);
        }
    }

    fn swap_live_with_entry(&mut self, index: usize) {
        if let TabKind::Search(state) = &mut self.tabs.entries[index] {
            std::mem::swap(&mut self.query, &mut state.query);
            std::mem::swap(&mut self.results, &mut state.results);
            std::mem::swap(&mut self.nav_history, &mut state.nav_history);
            std::mem::swap(&mut self.recycle_bin, &mut state.recycle_bin);
        }
    }

    fn on_search_tab_activated(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let was_dirty = match &mut self.tabs.entries[index] {
            TabKind::Search(state) => std::mem::take(&mut state.dirty),
            TabKind::Settings { .. } => false,
        };
        let cancelled_with_query = self.query.coordinator.is_cancelled() && self.has_query();
        if was_dirty || cancelled_with_query {
            self.request_result_set(crate::search::ResultSetChange::Replace, cx);
        }
        self.query.search_focus.focus(window, cx);
    }

    pub(crate) fn activate_tab(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if index == self.tabs.active || index >= self.tabs.entries.len() {
            return;
        }
        if matches!(self.tabs.entries[index], TabKind::Search(_))
            && let Some(current) = self.effective_search_index()
            && current != index
        {
            self.discard_rename(cx);
            self.close_group(cx);
            let outgoing_cancel = self.query.coordinator.in_flight_query_id();
            self.swap_live_with_entry(current);
            if let TabKind::Search(state) = &mut self.tabs.entries[current] {
                state.invalidate_in_flight();
            }
            self.queue_in_flight_cancel(outgoing_cancel);
            self.swap_live_with_entry(index);
            if let TabKind::Search(state) = &self.tabs.entries[index] {
                self.tabs.live_search_id = state.id;
            }
        }
        self.tabs.active = index;
        if matches!(self.tabs.entries[index], TabKind::Search(_)) {
            self.on_search_tab_activated(index, window, cx);
        }
        cx.notify();
    }

    pub(crate) fn new_search_tab(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> u64 {
        let id = self.tabs.next_id;
        self.tabs.next_id += 1;
        let mut state = SearchTabState::new(cx, &self.settings);
        state.id = id;
        self.tabs.entries.push(TabKind::Search(Box::new(state)));
        let index = self.tabs.entries.len() - 1;
        self.activate_tab(index, window, cx);
        id
    }

    pub(crate) fn open_or_focus_settings(
        &mut self,
        section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        debug_assert!(SettingsSection::ALL.contains(&section));
        tracing::debug!(section = section.tab_title_key(), "settings tab focused");
        if let Some(index) = self
            .tabs
            .entries
            .iter()
            .position(|entry| matches!(entry, TabKind::Settings { .. }))
        {
            if let TabKind::Settings {
                section: current,
                return_to,
            } = &mut self.tabs.entries[index]
            {
                *current = section;
                *return_to = self.tabs.live_search_id;
            }
            self.activate_tab(index, window, cx);
            return;
        }
        let return_to = self.tabs.live_search_id;
        self.tabs
            .entries
            .push(TabKind::Settings { section, return_to });
        let index = self.tabs.entries.len() - 1;
        self.activate_tab(index, window, cx);
    }

    pub(crate) fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        match &self.tabs.entries[self.tabs.active] {
            TabKind::Settings { .. } => {
                self.discard_rename(cx);
                self.tabs.entries.remove(self.tabs.active);
                let target = self
                    .tabs
                    .search_index_of(self.tabs.live_search_id)
                    .or_else(|| self.tabs.first_search_index())
                    .expect("a settings tab always has a search tab to return to");
                self.tabs.active = target;
                self.query.search_focus.focus(window, cx);
                cx.notify();
            }
            TabKind::Search(state) => {
                let id = state.id;
                self.discard_rename(cx);
                self.close_group(cx);
                let outgoing_cancel = self.query.coordinator.in_flight_query_id();
                if self.tabs.search_count() == 1 {
                    self.queue_in_flight_cancel(outgoing_cancel);
                    let mut fresh = SearchTabState::new(cx, &self.settings);
                    fresh.id = id;
                    std::mem::swap(&mut self.query, &mut fresh.query);
                    std::mem::swap(&mut self.results, &mut fresh.results);
                    std::mem::swap(&mut self.nav_history, &mut fresh.nav_history);
                    std::mem::swap(&mut self.recycle_bin, &mut fresh.recycle_bin);
                    self.query.search_focus.focus(window, cx);
                    cx.notify();
                    return;
                }
                self.queue_in_flight_cancel(outgoing_cancel);
                self.query.coordinator.invalidate_in_flight();
                self.query.active_session_id = None;
                self.query.cancel_in_flight_page();
                let closing = self.tabs.active;
                self.tabs.entries.remove(closing);
                let mut target = closing.min(self.tabs.entries.len() - 1);
                if !matches!(self.tabs.entries[target], TabKind::Search(_)) {
                    target = self
                        .tabs
                        .first_search_index()
                        .expect("closing one of several search tabs keeps another");
                }
                self.tabs.active = target;
                self.swap_live_with_entry(target);
                if let TabKind::Search(state) = &self.tabs.entries[target] {
                    self.tabs.live_search_id = state.id;
                }
                for entry in &mut self.tabs.entries {
                    if let TabKind::Settings { return_to, .. } = entry
                        && *return_to == id
                    {
                        *return_to = self.tabs.live_search_id;
                    }
                }
                self.on_search_tab_activated(target, window, cx);
                cx.notify();
            }
        }
    }

    pub(crate) fn close_settings_tab_if_active(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        if !matches!(
            self.tabs.entries[self.tabs.active],
            TabKind::Settings { .. }
        ) {
            return false;
        }
        self.close_active_tab(window, cx);
        true
    }

    pub(crate) fn activate_next_tab(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let count = self.tabs.entries.len();
        if count > 1 {
            let next = (self.tabs.active + 1) % count;
            self.activate_tab(next, window, cx);
        }
    }

    pub(crate) fn activate_previous_tab(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let count = self.tabs.entries.len();
        if count > 1 {
            let previous = (self.tabs.active + count - 1) % count;
            self.activate_tab(previous, window, cx);
        }
    }

    pub(crate) fn close_scope_popover(&mut self) {
        self.scope_popover_open = false;
    }

    pub(crate) fn mark_background_search_tabs_dirty(&mut self) {
        let effective = self.effective_search_index();
        for (index, entry) in self.tabs.entries.iter_mut().enumerate() {
            if Some(index) != effective
                && let TabKind::Search(state) = entry
            {
                state.dirty = true;
            }
        }
    }

    pub(crate) fn cancel_background_tabs_on_hide(&mut self) {
        let effective = self.effective_search_index();
        let mut cancels = Vec::new();
        for (index, entry) in self.tabs.entries.iter_mut().enumerate() {
            if Some(index) == effective {
                continue;
            }
            if let TabKind::Search(state) = entry {
                if let Some(query_id) = state.query.coordinator.in_flight_query_id() {
                    cancels.push(query_id);
                }
                state.invalidate_in_flight();
                state.results.clear_foreground();
            }
        }
        self.spawn_queued_cancels(cancels);
    }

    pub(crate) fn tab_strip_items(&self) -> Vec<TabStripItem> {
        let effective = self.effective_search_index();
        self.tabs
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let is_active = index == self.tabs.active;
                match entry {
                    TabKind::Settings { section, .. } => TabStripItem {
                        index,
                        is_settings: true,
                        title: self.cached_text(section.tab_title_key()).to_string(),
                        dirty: false,
                        is_active,
                    },
                    TabKind::Search(state) => {
                        let (text, filter, scope, recycle_open) = if Some(index) == effective {
                            (
                                self.query.search_input.text.clone(),
                                self.query.active_filter,
                                self.query.source_scope,
                                self.recycle_bin.is_open(),
                            )
                        } else {
                            (
                                state.query.search_input.text.clone(),
                                state.query.active_filter,
                                state.query.source_scope,
                                state.recycle_bin.is_open(),
                            )
                        };
                        let title = if recycle_open {
                            self.cached_text("sidebar_recycle_bin").to_string()
                        } else if strip_parent_term(&text).trim().is_empty()
                            && let Some(dir) = parent_term_dir(&text)
                        {
                            leaf_name(&dir)
                        } else if !text.trim().is_empty() {
                            text.trim().to_string()
                        } else if let Some(scope) = scope {
                            self.scope_leaf_label(scope)
                        } else {
                            self.cached_text(filter.label_key()).to_string()
                        };
                        TabStripItem {
                            index,
                            is_settings: false,
                            title,
                            dirty: state.dirty && !is_active,
                            is_active,
                        }
                    }
                }
            })
            .collect()
    }

    pub(crate) fn close_tab_at(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if index == self.tabs.active {
            self.close_active_tab(window, cx);
            return;
        }
        if index >= self.tabs.entries.len() {
            return;
        }
        if Some(index) == self.effective_search_index() {
            self.discard_rename(cx);
            self.close_group(cx);
            self.queue_in_flight_cancel(self.query.coordinator.in_flight_query_id());
            self.query.coordinator.invalidate_in_flight();
            self.query.active_session_id = None;
            self.query.cancel_in_flight_page();
            let settings_index = self.tabs.active;
            self.tabs.entries.remove(index);
            let settings_now = if settings_index > index {
                settings_index - 1
            } else {
                settings_index
            };
            let target = self
                .tabs
                .first_search_index()
                .expect("closing the live search tab keeps another search tab");
            self.tabs.active = settings_now;
            self.swap_live_with_entry(target);
            if let TabKind::Search(state) = &self.tabs.entries[target] {
                self.tabs.live_search_id = state.id;
            }
            if let TabKind::Settings { return_to, .. } = &mut self.tabs.entries[settings_now] {
                *return_to = self.tabs.live_search_id;
            }
            self.on_search_tab_activated(target, window, cx);
            cx.notify();
            return;
        }
        if let TabKind::Search(state) = &self.tabs.entries[index] {
            self.queue_in_flight_cancel(state.query.coordinator.in_flight_query_id());
        }
        self.tabs.entries.remove(index);
        if self.tabs.active > index {
            self.tabs.active -= 1;
        }
        cx.notify();
    }

    pub(crate) fn scope_leaf_label(&self, scope: cairn_protocol::message::SourceId) -> String {
        if let Some(source) = self.service.sources.iter().find(|source| {
            source.source_id == scope && source.kind == cairn_protocol::status::SourceKind::Folder
        }) {
            return leaf_name(&source.root_path);
        }
        if let Some(volume) = self.service.status.volumes.iter().find(|volume| {
            cairn_protocol::message::SourceId::for_drive(volume.drive_letter) == Some(scope)
        }) {
            return format!("{}:", volume.drive_letter.to_ascii_uppercase());
        }
        self.cached_text("scope_select").to_string()
    }

    pub(crate) fn enclosing_scope_for_directory(
        &self,
        dir: &str,
    ) -> Option<cairn_protocol::message::SourceId> {
        let normalized = dir.replace('/', "\\");
        let mut best: Option<(usize, cairn_protocol::message::SourceId)> = None;
        for source in &self.service.sources {
            if source.kind != cairn_protocol::status::SourceKind::Folder {
                continue;
            }
            let root = source.root_path.replace('/', "\\");
            let root_trimmed = root.trim_end_matches('\\');
            let inside = normalized.len() > root_trimmed.len()
                && normalized[..root_trimmed.len()].eq_ignore_ascii_case(root_trimmed)
                && normalized[root_trimmed.len()..].starts_with('\\');
            if inside
                && best
                    .as_ref()
                    .is_none_or(|(len, _)| root_trimmed.len() > *len)
            {
                best = Some((root_trimmed.len(), source.source_id));
            }
        }
        if let Some((_, scope)) = best {
            return Some(scope);
        }
        let drive = normalized
            .chars()
            .next()
            .filter(char::is_ascii_alphabetic)?;
        let known_volume = self.service.status.volumes.is_empty()
            || self
                .service
                .status
                .volumes
                .iter()
                .any(|volume| volume.drive_letter == drive);
        if known_volume {
            cairn_protocol::message::SourceId::for_drive(drive)
        } else {
            None
        }
    }

    pub(crate) fn apply_source_scope(
        &mut self,
        scope: Option<cairn_protocol::message::SourceId>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.query.source_scope == scope
            && crate::app::tabs::parent_term_dir(&self.query.search_input.text).is_none()
        {
            return;
        }
        let cleaned = strip_parent_term(&self.query.search_input.text);
        if cleaned != self.query.search_input.text {
            self.query.search_input.set_text(&cleaned);
        }
        self.query.source_scope = scope;
        self.record_nav_state();
        self.request_result_set(crate::search::ResultSetChange::Replace, cx);
        self.query.search_focus.focus(window, cx);
    }

    pub(crate) fn clear_source_scope(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.clear_source_scope_inner(cx);
        self.query.search_focus.focus(window, cx);
    }

    pub(crate) fn clear_source_scope_inner(&mut self, cx: &mut Context<'_, Self>) {
        let cleaned = strip_parent_term(&self.query.search_input.text);
        if cleaned != self.query.search_input.text {
            self.query.search_input.set_text(&cleaned);
        }
        self.query.source_scope = None;
        self.record_nav_state();
        self.request_result_set(crate::search::ResultSetChange::Replace, cx);
    }

    pub(crate) fn search_in_directory(
        &mut self,
        dir: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.recycle_bin.leave();
        self.query.source_scope = self.enclosing_scope_for_directory(dir);
        let text = with_parent_term(&self.query.search_input.text, dir);
        self.query.search_input.set_text(&text);
        self.record_nav_state();
        self.request_result_set(crate::search::ResultSetChange::Replace, cx);
        self.query.search_focus.focus(window, cx);
    }
    pub(crate) fn is_settings_active(&self) -> bool {
        matches!(
            self.tabs.entries[self.tabs.active],
            TabKind::Settings { .. }
        )
    }

    pub fn new_search_tab_action(
        &mut self,
        _: &NewSearchTab,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.new_search_tab(window, cx);
    }

    pub fn close_current_tab_action(
        &mut self,
        _: &CloseCurrentTab,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.close_active_tab(window, cx);
    }

    pub fn next_tab_action(
        &mut self,
        _: &NextTab,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.activate_next_tab(window, cx);
    }

    pub fn previous_tab_action(
        &mut self,
        _: &PreviousTab,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.activate_previous_tab(window, cx);
    }

    pub fn open_settings_tab_action(
        &mut self,
        _: &OpenSettingsTab,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.open_or_focus_settings(SettingsSection::General, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::with_test_app;
    use gpui_kit::gpui::{AppContext as _, WindowOptions};

    fn with_app(test: impl FnOnce(&mut CairnApp, &mut Window, &mut Context<'_, CairnApp>)) {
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
                    app.update(cx, |this, cx| test(this, window, cx));
                    cx.quit();
                    app
                },
            );
        });
    }

    fn settings_entry(app: &CairnApp) -> Option<(usize, SettingsSection)> {
        app.tabs
            .entries
            .iter()
            .position(|entry| matches!(entry, TabKind::Settings { .. }))
            .map(|index| match &app.tabs.entries[index] {
                TabKind::Settings { section, .. } => (index, *section),
                TabKind::Search(_) => unreachable!(),
            })
    }

    fn search_ids(app: &CairnApp) -> Vec<u64> {
        app.tabs
            .entries
            .iter()
            .filter_map(|entry| match entry {
                TabKind::Search(state) => Some(state.id),
                TabKind::Settings { .. } => None,
            })
            .collect()
    }

    #[test]
    fn settings_tab_is_singleton_and_section_jumps() {
        with_app(|this, window, cx| {
            this.open_or_focus_settings(SettingsSection::General, window, cx);
            assert_eq!(this.tabs.entries.len(), 2);
            assert!(matches!(
                this.tabs.entries[this.tabs.active],
                TabKind::Settings { .. }
            ));
            this.open_or_focus_settings(SettingsSection::Indexing, window, cx);
            assert_eq!(this.tabs.entries.len(), 2);
            assert_eq!(settings_entry(this), Some((1, SettingsSection::Indexing)));
            assert!(this.close_settings_tab_if_active(window, cx));
            assert!(matches!(
                this.tabs.entries[this.tabs.active],
                TabKind::Search(_)
            ));
        });
    }

    #[test]
    fn closing_last_search_tab_resets_it_in_place() {
        with_app(|this, window, cx| {
            this.query.search_input.set_text("leftover");
            this.close_active_tab(window, cx);
            assert_eq!(search_ids(this), vec![1]);
            assert!(this.query.search_input.text.is_empty());
            assert_eq!(this.tabs.active, 0);
        });
    }

    #[test]
    fn search_tabs_isolate_query_filter_toggles_and_history() {
        with_app(|this, window, cx| {
            this.query.search_input.set_text("alpha");
            this.query.case_sensitive = true;
            this.query.active_filter = FilterCategory::Document;
            this.nav_history.record(NavState {
                text: "alpha".to_string(),
                filter: FilterCategory::Document,
                source_scope: None,
            });
            this.new_search_tab(window, cx);
            assert!(this.query.search_input.text.is_empty());
            assert!(!this.query.case_sensitive);
            assert_eq!(this.query.active_filter, FilterCategory::All);
            this.query.search_input.set_text("beta");
            this.activate_tab(0, window, cx);
            assert_eq!(this.query.search_input.text, "alpha");
            assert!(this.query.case_sensitive);
            assert_eq!(this.query.active_filter, FilterCategory::Document);
            assert_eq!(this.nav_history.current().text, "alpha");
            assert_eq!(this.nav_history.current().filter, FilterCategory::Document);
        });
    }

    #[test]
    fn background_tab_dirty_marks_and_clears_on_return_with_refresh() {
        with_app(|this, window, cx| {
            this.new_search_tab(window, cx);
            this.query.search_input.set_text("beta");
            this.activate_tab(0, window, cx);
            this.mark_background_search_tabs_dirty();
            match &this.tabs.entries[1] {
                TabKind::Search(state) => assert!(state.dirty),
                TabKind::Settings { .. } => panic!("second entry must be a search tab"),
            }
            this.activate_tab(1, window, cx);
            match &this.tabs.entries[1] {
                TabKind::Search(state) => assert!(!state.dirty),
                TabKind::Settings { .. } => panic!("second entry must be a search tab"),
            }
            assert!(
                this.query.is_searching(),
                "returning to a dirty tab re-queries"
            );
        });
    }

    #[test]
    fn switching_away_invalidates_the_outgoing_tabs_in_flight_query() {
        with_app(|this, window, cx| {
            this.query.search_input.set_text("alpha");
            this.request_result_set(crate::search::ResultSetChange::Replace, cx);
            let outgoing_id = this.query.query_id();
            assert!(this.query.is_searching());
            this.new_search_tab(window, cx);
            match &this.tabs.entries[0] {
                TabKind::Search(state) => {
                    assert!(state.query.coordinator.is_cancelled());
                    assert_ne!(state.query.query_id(), outgoing_id);
                }
                TabKind::Settings { .. } => panic!("first entry must be a search tab"),
            }
        });
    }
    #[test]
    fn settings_reopen_from_other_tab_repoints_return_and_close_removes() {
        with_app(|this, window, cx| {
            this.open_or_focus_settings(SettingsSection::General, window, cx);
            this.new_search_tab(window, cx);
            this.open_or_focus_settings(SettingsSection::Indexing, window, cx);
            assert_eq!(this.tabs.entries.len(), 3);
            let (index, section) = settings_entry(this).expect("settings entry exists");
            assert_eq!(section, SettingsSection::Indexing);
            match &this.tabs.entries[index] {
                TabKind::Settings { return_to, .. } => assert_eq!(*return_to, 2),
                TabKind::Search(_) => panic!("settings entry must be settings"),
            }
            this.close_active_tab(window, cx);
            assert_eq!(this.tabs.entries.len(), 2);
            assert!(settings_entry(this).is_none());
            assert_eq!(this.tabs.live_search_id, 2);
        });
    }

    #[test]
    fn recycle_bin_state_is_isolated_per_tab() {
        with_app(|this, window, cx| {
            this.recycle_bin.begin_load();
            this.recycle_bin.install_listing(vec![]);
            assert!(this.recycle_bin.is_open());
            this.new_search_tab(window, cx);
            assert!(!this.recycle_bin.is_open());
            this.activate_tab(0, window, cx);
            assert!(this.recycle_bin.is_open());
        });
    }

    #[test]
    fn page_request_ids_are_unique_across_tabs() {
        with_app(|this, window, cx| {
            let first_tab_page = this.query.begin_page_request();
            this.new_search_tab(window, cx);
            let second_tab_page = this.query.begin_page_request();
            assert_ne!(first_tab_page, second_tab_page);
            assert!(!this.query.finish_page_request(first_tab_page));
            this.activate_tab(0, window, cx);
            assert!(!this.query.finish_page_request(first_tab_page));
            let resumed_page = this.query.begin_page_request();
            assert!(this.query.finish_page_request(resumed_page));
        });
    }

    #[test]
    fn switch_away_marks_dirty_and_return_requeries() {
        with_app(|this, window, cx| {
            this.query.search_input.set_text("alpha");
            this.request_result_set(crate::search::ResultSetChange::Replace, cx);
            assert!(this.query.is_searching());
            this.new_search_tab(window, cx);
            match &this.tabs.entries[0] {
                TabKind::Search(state) => assert!(state.dirty),
                TabKind::Settings { .. } => panic!("first entry must be a search tab"),
            }
            this.activate_tab(0, window, cx);
            assert!(
                this.query.is_searching(),
                "returning to an invalidated tab re-queries"
            );
        });
    }
}

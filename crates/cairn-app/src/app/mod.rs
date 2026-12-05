// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Cairn main window: the file-manager shell — title bar, locations sidebar, search band,
//! virtualized result table and status line.
//!
//! This module owns the window's *state and behaviour*. The layout itself lives in [`crate::view`],
//! which reads these fields and hands interactions back to the owner methods below. Keyboard commands
//! are Actions declared in `crate::shell::commands` and dispatched as Actions against this view's
//! `key_context`, which the window root tracks; they therefore reach the owner methods whichever
//! descendant holds focus.
//!
//! The table renders only the rows the viewport requires ([`crate::table::model::visible_range`]). Indices
//! beyond the fetched window render as loading placeholders and are pulled from the service through
//! the QRY-07 `(offset, limit)` contract, so rendered element count tracks the window height instead
//! of the result count.
//!
//! ## Design notes
//! - `layout::STEP` is 4 px expressed in the window's rem, so a 100% window lands on whole 4 px values while zoom keeps scaling spacing.
//! - `layout::ROW_HEIGHT` must stay fixed per frame because the virtualization math multiplies indices by it; sidebar rows reuse the same step.
//! - `layout::STATE_ACTION_OPTICAL_OFFSET` is the 1.5 px baseline correction that centers the 24 px inline action icon on the state sentence line box.
//! - `layout::CONTENT_INSET` is the shared leading edge of the content column (query band, table heading, row icon, status summary); the tighter leads are only its outer part because a Ghost Button or a sidebar row pads the rest with `INNER_SPACING`, and the menu trigger's Button padding completes the same inset so its hover surface shares the outer edge of the query box and result panel.
//! - `layout::CHROME_BANDS` lists the bands between the window top and the row band; hairlines are deliberately excluded because GPUI lays out border-box, so a band's 1 px edge already sits inside its pinned height and counting it would shrink the viewport by four pixels.
//! - `layout::chrome_height` keeps two sub-row approximations on purpose (per-box device-pixel rounding versus one rounding of the sum, and `Window::bounds` reporting the platform rect); the view over-fetches one row plus the overscan so neither can strand a visible row.
//! - `element_id` joins prefix and key into one string because `ElementId` only converts from a string or a string plus integer; the key keeps repeated family members distinct inside a stateful parent.
//! - `QueryDomain::query_text_metrics` holds the painted text area's geometry, not the query box's outer bounds (which include the search glyph and padding); pointer and IME hit testing read it.
//! - `QueryDomain::search_focus` receives focus when the window opens so the first frame is already typeable for keyboard-first users (UI-03).
//! - `QueryDomain::rejection` is cleared when a new query starts and when a result set arrives, so the rejection band never outlives its query.
//! - `ResultsDomain::results_focus` is the only region that answers Left/Right/Home/End; the bindings live in `RESULTS_CONTEXT` because those keys stay the query caret's while the query box holds focus. Tab hands it focus.
//! - `FirstRowsFrame` records the first painted result rows per window, so performance marks stay per-window and an empty frame does not consume the marker.
//! - `ResultsDomain::summary` describes the result set the table presents — a completed index query or a local listing such as the Recycle Bin — and the status band composes it with `ServiceDomain::status`; a replacement clears it so the band never shows stale counts.
//! - `ResultsDomain::table_scroll` carries the horizontal axis: its `x` is where the columns stand inside the frame, and it is the single value both the visible scrollbar and the keyboard path write.
//! - `ServiceDomain::session` is one persistent named-pipe session reused by status, query, page and config RPCs rather than a connection per call.
//! - `root_focus`: every dropdown menu dispatches its Actions here, so a menu item and its keystroke reach one owner method.
//! - `system_dark` is read once per run and re-read when `system` is picked in the theme menu; `theme = system` resolves through it.
//! - `_focus_lost` holds the window-level focus-lost subscriptions for the view's lifetime and is never read; dropping the field would cancel focus restoration.
//! - `query_byte_index_for_point` measures from the painted text origin with GPUI's real glyph advances, so CJK and emoji are hit where they were drawn; it returns a splittable UTF-8 boundary and callers convert to UTF-16 only at the platform boundary.

use crate::search::filters::FilterCategory;
use crate::search::input::{QueryTextMetrics, SearchInputState};
use crate::service::{ServiceConnection, SubsystemState};
use crate::shell::command_groups::MenuGroup;
use crate::shell::i18n::I18nManager;
use crate::shell::settings::AppSettings;
use crate::shell::status_bar::{StatusBarModel, format_count};
use crate::shell::window_resize::Observed;
use crate::table::columns::{ColumnBoundary, ColumnWidths};
use crate::table::model::TableState;
use crate::table::scroll::ScrollSync;
use cairn_core::format_size_bytes;
use cairn_protocol::status::{
    ContentIndexStatus, IndexJournalEntry, IndexJournalStatus, PropertyIndexStatus,
    SourceStatusSummary,
};
use fluent_bundle::FluentArgs;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::gpui::*;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use window_activation::{SharedWindowActivation, SystemWindowActivation};

#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod window_activation;
mod window_lifecycle;

/// Every repeated distance and size in the shell, as a multiple of the window's `rem` — which is
/// the theme's base font, so zoom moves spacing, type and control frames together. The title-bar
/// section is the exception: its value belongs to the platform geometry, so it stays in `Pixels`.
///
/// The view applies these through `rems(...)`, so the band a region renders at and the arithmetic
/// that measures it come from one definition instead of two numbers that can drift; the scale
/// helpers (`h_8`, `px_3`) are only used where a value is not a shell token. A band's own hairline
/// is not an extra boundary — GPUI lays a box out border-box, so it sits inside the height pinned
/// for that band.
///
/// Every band height is an expression over `ROW_HEIGHT`; `CONTROL_HEIGHT` is the shared control
/// step.
pub mod layout {
    use gpui_kit::component::TITLE_BAR_HEIGHT as KIT_TITLE_BAR_HEIGHT;
    use gpui_kit::gpui::{Pixels, Window};

    use crate::shell::theme;

    pub const STEP: f32 = 4.0 / theme::BASE_FONT_PX;
    pub const SPACE_4: f32 = 1.0 * STEP;
    pub const SPACE_8: f32 = 2.0 * STEP;
    pub const SPACE_12: f32 = 3.0 * STEP;
    pub const SPACE_24: f32 = 6.0 * STEP;
    pub const SPACE_32: f32 = 8.0 * STEP;
    pub const SPACE_48: f32 = 12.0 * STEP;

    pub const CONTROL_HEIGHT: f32 = SPACE_32;
    pub const ROW_HEIGHT: f32 = 7.0 * STEP;
    pub const INLINE_INPUT_LINE_HEIGHT: f32 = 1.25;

    pub const INNER_SPACING: f32 = SPACE_8;
    pub const SEARCH_BAND_HEIGHT: f32 = ROW_HEIGHT + 2.0 * TIGHT_LEAD;
    pub const HEADER_HEIGHT: f32 = ROW_HEIGHT;
    pub const STATUS_HEIGHT: f32 = ROW_HEIGHT;
    pub const NAME_MIN_COLUMN: f32 = 42.0 * STEP;
    pub const PATH_MIN_COLUMN: f32 = 28.0 * STEP;
    pub const SIZE_COLUMN: f32 = 21.0 * STEP;
    pub const DATE_COLUMN: f32 = 33.0 * STEP;
    pub const CREATED_COLUMN: f32 = DATE_COLUMN;
    pub const LENGTH_COLUMN: f32 = 22.0 * STEP;
    pub const AUTHOR_COLUMN: f32 = 32.0 * STEP;
    pub const TAGS_COLUMN: f32 = 34.0 * STEP;
    pub const DIMENSIONS_COLUMN: f32 = 26.0 * STEP;
    pub const FRAMERATE_COLUMN: f32 = 21.0 * STEP;
    pub const TABLE_SCROLL_STEP_FACTOR: f32 = 0.25;
    pub const MESSAGE_MAX_WIDTH: f32 = 154.0 * STEP;
    pub const STATE_ACTION_OPTICAL_OFFSET: f32 = 1.5 / theme::BASE_FONT_PX;
    pub const DIALOG_WIDTH: f32 = 96.0 * STEP;
    pub const DIALOG_FORM_WIDTH: f32 = 128.0 * STEP;
    pub const DIALOG_WIDE_WIDTH: f32 = 220.0 * STEP;
    pub const DIALOG_LIST_MAX_HEIGHT: f32 = 64.0 * STEP;
    pub const DIALOG_SEAT_HEIGHT: f32 = 32.0 * STEP;

    pub const SIDEBAR_WIDTH: f32 = 52.0 * STEP;
    pub const SIDEBAR_ICON: f32 = theme::UI_ICON_SIZE;

    pub const TITLE_BAR_HEIGHT: Pixels = KIT_TITLE_BAR_HEIGHT;
    pub const TITLE_BAR_ICON: Pixels = cairn_ui::brand::APP_ICON_SIZE;
    pub const CONTENT_INSET: f32 = SPACE_12;
    pub const TIGHT_LEAD: f32 = SPACE_4;
    pub const MENU_LEAD: f32 = TIGHT_LEAD;
    pub const SEARCH_BAND_LEAD: f32 = TIGHT_LEAD;
    pub const SEARCH_INPUT_LEAD: f32 = CONTENT_INSET - SEARCH_BAND_LEAD;
    pub const SIDEBAR_VIEWPORT_LEAD: f32 = TIGHT_LEAD;

    pub const CHROME_BANDS: [(&str, f32); 3] = [
        ("SEARCH_BAND_HEIGHT", SEARCH_BAND_HEIGHT),
        ("HEADER_HEIGHT", HEADER_HEIGHT),
        ("STATUS_HEIGHT", STATUS_HEIGHT),
    ];

    pub fn chrome_height(window: &Window) -> Pixels {
        let bands: f32 = CHROME_BANDS.iter().map(|(_, height)| height).sum();
        TITLE_BAR_HEIGHT + theme::rem(window) * bands
    }

    pub fn viewport_height(window: &Window) -> Pixels {
        (window.bounds().size.height - chrome_height(window)).max(Pixels::ZERO)
    }

    pub fn row_height(window: &Window) -> Pixels {
        theme::rem(window) * ROW_HEIGHT
    }

    pub const RESULT_PAGE_SIZE: usize = 200;
}

pub(crate) const COLUMN_WIDTH_STORAGE_UNIT: f32 = 16.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct ColumnDrag {
    pub boundary: ColumnBoundary,
    pub widths: ColumnWidths,
    pub start_x: Pixels,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HighlightSpan<'a> {
    pub text: &'a str,
    pub is_highlight: bool,
}

pub use crate::search::query_orchestration::split_name_highlights;
pub use crate::shell::nav_history::{NavHistory, NavState};

pub fn join_row_path(directory: &str, name: &str) -> String {
    if directory.ends_with('\\') || directory.ends_with('/') {
        format!("{directory}{name}")
    } else {
        format!("{directory}\\{name}")
    }
}

pub fn element_id(prefix: &'static str, key: &str) -> String {
    format!("{prefix}:{key}")
}

pub struct QueryDomain {
    pub search_input: SearchInputState,
    pub query_text_metrics: Rc<RefCell<QueryTextMetrics>>,
    pub search_focus: FocusHandle,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub match_path: bool,
    pub(crate) match_mode: crate::search::QueryMatchMode,
    pub active_filter: FilterCategory,
    pub source_scope: Option<cairn_protocol::message::SourceId>,
    pub active_session_id: Option<u64>,
    pub rejection: Option<crate::search::query_orchestration::QueryRejection>,
    pub degraded: Option<cairn_protocol::message::QueryDegradedReason>,
    pub is_fetching_more: bool,
    pub(crate) next_page_request_id: u64,
    pub(crate) in_flight_page_id: Option<u64>,
    pub(crate) coordinator: crate::search::coordinator::SearchCoordinator,
    pub text_selection_anchor: Option<usize>,
}

impl QueryDomain {
    pub(crate) fn query_id(&self) -> u64 {
        self.coordinator.current_query_id()
    }

    pub(crate) fn is_searching(&self) -> bool {
        self.coordinator.is_searching()
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.coordinator.is_cancelled()
    }

    pub(crate) fn begin_page_request(&mut self) -> u64 {
        self.next_page_request_id = self.next_page_request_id.wrapping_add(1);
        self.in_flight_page_id = Some(self.next_page_request_id);
        self.is_fetching_more = true;
        self.next_page_request_id
    }

    pub(crate) fn finish_page_request(&mut self, request_id: u64) -> bool {
        if self.in_flight_page_id == Some(request_id) {
            self.in_flight_page_id = None;
            self.is_fetching_more = false;
            true
        } else {
            false
        }
    }

    pub(crate) fn cancel_in_flight_page(&mut self) {
        self.in_flight_page_id = None;
        self.is_fetching_more = false;
    }

    pub(crate) fn toggle(&mut self, toggle: crate::search::QueryToggle) {
        use crate::search::QueryToggle;
        match toggle {
            QueryToggle::Case => self.case_sensitive = !self.case_sensitive,
            QueryToggle::WholeWord => self.whole_word = !self.whole_word,
            QueryToggle::MatchPath => self.match_path = !self.match_path,
            QueryToggle::Regex => self.match_mode.toggle_regex(),
            QueryToggle::Modifier(modifier) => self.match_mode.toggle_modifier(modifier),
        }
    }

    pub(crate) fn is_toggle_checked(&self, toggle: crate::search::QueryToggle) -> bool {
        use crate::search::QueryToggle;
        match toggle {
            QueryToggle::Case => self.case_sensitive,
            QueryToggle::WholeWord => self.whole_word,
            QueryToggle::MatchPath => self.match_path,
            QueryToggle::Regex => self.match_mode.is_regex(),
            QueryToggle::Modifier(modifier) => self.match_mode.modifier(modifier),
        }
    }

    pub(crate) fn to_query_defaults(
        &self,
        exclude_hidden: bool,
        exclude_system: bool,
    ) -> cairn_protocol::message::QueryDefaults {
        let modifiers = self.match_mode.text_modifiers();
        cairn_protocol::message::QueryDefaults {
            case_sensitive: self.case_sensitive,
            whole_words: self.whole_word,
            match_path: self.match_path,
            is_regex: self.match_mode.is_regex(),
            pinyin: modifiers.pinyin,
            ignore_punctuation: modifiers.ignore_punctuation,
            ignore_whitespace: modifiers.ignore_whitespace,
            ignore_diacritics: modifiers.ignore_diacritics,
            exclude_hidden,
            exclude_system,
            ..cairn_protocol::message::QueryDefaults::default()
        }
    }
}

#[derive(Default)]
pub(crate) struct TooltipSuppression {
    suppressed: bool,
}

impl TooltipSuppression {
    pub fn is_suppressed(&self) -> bool {
        self.suppressed
    }

    pub fn suppress(&mut self) {
        self.suppressed = true;
    }

    pub fn restore(&mut self) -> bool {
        std::mem::replace(&mut self.suppressed, false)
    }
}

#[derive(Default)]
pub(crate) struct FirstRowsFrame {
    recorded: bool,
}

impl FirstRowsFrame {
    pub(crate) fn record(&mut self, has_rows: bool) -> bool {
        if self.recorded || !has_rows {
            return false;
        }
        self.recorded = true;
        true
    }

    #[cfg(test)]
    pub(crate) fn is_recording(&self) -> bool {
        self.recorded
    }
}

pub struct ResultsDomain {
    pub results_focus: FocusHandle,
    pub rows_scroll: ScrollSync,
    pub table_scroll: ScrollHandle,
    pub table: TableState,
    pub summary: ResultSummary,
    pub column_widths: ColumnWidths,
    pub(crate) column_drag: Option<ColumnDrag>,
    pub(crate) snippet_preview: Option<crate::table::snippets::SnippetPreviewState>,
    pub(crate) has_presented_results: bool,
}

#[derive(Default)]
pub struct ResultSummary {
    count: usize,
    bytes: u64,
    known: bool,
}

impl ResultSummary {
    pub fn set(&mut self, count: usize, bytes: u64) {
        self.count = count;
        self.bytes = bytes;
        self.known = true;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn is_known(&self) -> bool {
        self.known
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.count
    }

    pub fn text(&self, i18n: &I18nManager) -> String {
        let mut args = FluentArgs::new();
        args.set("count", self.count);
        args.set("count_text", format_count(self.count));
        if self.count == 0 || self.bytes == 0 {
            i18n.get_text_with_args("status_objects_count", &args)
        } else {
            args.set("size", format_size_bytes(self.bytes));
            i18n.get_text_with_args("status_objects_summary", &args)
        }
    }
}

pub struct ServiceDomain {
    pub(crate) connection: ServiceConnection,
    pub(crate) probe_generation: u64,
    pub(crate) active_probe: Option<u64>,
    pub(crate) is_refreshing_status: bool,
    pub status: StatusBarModel,
    pub session: cairn_client::ServiceSession,
    pub content: SubsystemState<ContentIndexStatus>,
    pub property: SubsystemState<PropertyIndexStatus>,
    pub journal: SubsystemState<IndexJournalStatus>,
    pub journal_entries: SubsystemState<Vec<IndexJournalEntry>>,
    pub sources: Vec<SourceStatusSummary>,
    pub(crate) folder_source_action_pending: bool,
    pub(crate) in_flight_sources_refresh: Option<u64>,
    pub(crate) sources_generation: u64,
}

impl ServiceDomain {
    pub(crate) fn next_probe_generation(&mut self) -> u64 {
        self.probe_generation = self.probe_generation.wrapping_add(1);
        self.probe_generation
    }

    pub(crate) fn next_sources_generation(&mut self) -> u64 {
        self.sources_generation = self.sources_generation.wrapping_add(1);
        self.sources_generation
    }

    pub(crate) fn invalidate_probe(&mut self) {
        self.next_probe_generation();
        self.active_probe = None;
        self.connection.set_probing(false);
    }
}

pub(crate) struct OpenGroupMenu {
    pub group: MenuGroup,
    pub popup: Entity<PopupMenu>,
    pub _dismiss: Subscription,
    pub entered: bool,
}

pub(crate) struct RenameEditor {
    pub input: Entity<InputState>,
    pub draft: Option<crate::shell::rename::RenameDraft>,
    pub in_flight: bool,
    pub _subscription: Subscription,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TableRevealPhase {
    Initial,
    Waiting,
    Revealing,
    Settled,
}

pub struct TableRevealState {
    phase: TableRevealPhase,
    epoch: u64,
}

impl TableRevealState {
    pub fn new() -> Self {
        Self {
            phase: TableRevealPhase::Initial,
            epoch: 0,
        }
    }

    pub(crate) fn begin_session(&mut self) {
        self.phase = TableRevealPhase::Waiting;
    }

    pub(crate) fn start_reveal(&mut self, reduce_motion: bool) -> Option<u64> {
        if self.phase != TableRevealPhase::Waiting {
            return None;
        }
        self.epoch = self.epoch.wrapping_add(1);
        if reduce_motion {
            self.phase = TableRevealPhase::Settled;
            None
        } else {
            self.phase = TableRevealPhase::Revealing;
            Some(self.epoch)
        }
    }

    pub(crate) fn finish_reveal(&mut self, epoch: u64) -> bool {
        if self.phase == TableRevealPhase::Revealing && self.epoch == epoch {
            self.phase = TableRevealPhase::Settled;
            true
        } else {
            false
        }
    }

    pub(crate) fn is_initial(&self) -> bool {
        self.phase == TableRevealPhase::Initial
    }

    pub(crate) fn is_waiting(&self) -> bool {
        self.phase == TableRevealPhase::Waiting
    }

    pub(crate) fn is_revealing(&self) -> bool {
        self.phase == TableRevealPhase::Revealing
    }

    #[cfg(test)]
    pub(crate) fn is_settled(&self) -> bool {
        self.phase == TableRevealPhase::Settled
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowLifecycle {
    Visible,
    Hidden,
    Exiting,
}

pub struct CairnApp {
    pub i18n: Rc<I18nManager>,
    pub(crate) label_cache: crate::shell::i18n::StaticLabelCache,
    pub query: QueryDomain,
    pub results: ResultsDomain,
    pub service: ServiceDomain,
    pub root_focus: FocusHandle,
    pub zoom_level: f32,
    pub settings: AppSettings,
    pub system_dark: bool,
    pub(crate) open_group_menu: Option<OpenGroupMenu>,
    pub(crate) result_menu_dismiss: Option<Subscription>,
    pub _focus_lost: Vec<Subscription>,
    pub _keyboard_modality: Subscription,
    _window_activation: Subscription,
    pub sidebar_collapsed: bool,
    pub(crate) sidebar_focus: FocusHandle,
    pub nav_history: NavHistory,
    pub sidebar_scroll: ScrollHandle,
    pub(crate) rename: RenameEditor,
    #[cfg(windows)]
    pub(crate) _hotkey: Option<crate::shell::hotkey::GlobalHotkey>,
    pub(crate) recycle_bin: crate::shell::recycle_bin::RecycleBinView,
    pub(crate) delete_in_flight: bool,
    pub(crate) toast: crate::shell::toast::ToastState,
    pub(crate) tooltip_suppression: TooltipSuppression,
    pub(crate) first_rows_frame: FirstRowsFrame,
    pub(crate) next_toast_id: u64,
    pub table_reveal: TableRevealState,
    pub(crate) update_state: crate::shell::update::UpdateState,
    pub(crate) window_resize: crate::shell::window_resize::WindowResizeTracker,
    window_resize_subscription: Option<Subscription>,
    pub(crate) runtime_ports: Arc<dyn crate::startup::AppRuntimePorts>,
    pub(crate) window_activation: SharedWindowActivation,
    pub(crate) lifecycle: WindowLifecycle,
    tray_disconnect: Option<tokio::sync::oneshot::Receiver<()>>,
    pub(crate) tray_disconnect_generation: u64,
}

impl CairnApp {
    #[cfg(test)]
    pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let bundle =
            crate::startup::StartupCoordinator::prepare(&[], &crate::startup::TestBootstrapPorts);
        Self::new_with_activation(
            bundle,
            Rc::new(window_activation::TestWindowActivation::new()),
            window,
            cx,
        )
    }

    #[cfg(test)]
    pub fn new_with_test_activation(
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        activation: Rc<window_activation::TestWindowActivation>,
    ) -> Self {
        let bundle =
            crate::startup::StartupCoordinator::prepare(&[], &crate::startup::TestBootstrapPorts);
        Self::new_with_activation(bundle, activation, window, cx)
    }

    pub(crate) fn new_with_startup(
        startup: crate::startup::StartupBundle,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        Self::new_with_activation(
            startup,
            Rc::new(SystemWindowActivation::from_window(window)),
            window,
            cx,
        )
    }

    fn new_with_activation(
        startup: crate::startup::StartupBundle,
        window_activation: SharedWindowActivation,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        crate::shell::perf::mark("app new");
        let crate::startup::StartupBundle {
            plan,
            settings,
            system_dark,
            i18n,
            session,
            runtime_ports,
        } = startup;
        let start_hidden = plan.start_hidden;

        let mut table = TableState::default();
        table.sort_spec =
            crate::table::columns::SortSpec::parse_clause(&settings.columns.sort_spec)
                .unwrap_or_default();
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

        let search_focus = cx.focus_handle().tab_stop(true);
        let sidebar_focus = cx.focus_handle();
        let root_focus = cx.focus_handle();
        let results_focus = cx.focus_handle().tab_stop(true);

        let focus_lost = cx.on_focus_lost(window, |this, window, cx| {
            let target = window
                .focus_lost_restore_target(cx)
                .filter(|handle| this.query.search_focus.contains(handle, window))
                .unwrap_or_else(|| this.query.search_focus.clone());
            target.focus(window, cx);
        });
        let keyboard_modality = cairn_ui::focus::observe_keyboard(cx);
        let window_activation_subscription =
            cx.observe_window_activation(window, |this, window, cx| {
                if this.lifecycle == WindowLifecycle::Hidden && window.is_window_active() {
                    this.show_from_tray(window, cx);
                }
            });

        let rename_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(i18n.get_text("rename_label")));
        let rename_subscription = cx.subscribe_in(
            &rename_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.commit_rename(window, cx),
                InputEvent::Blur => {}
                InputEvent::Change => this.rename_text_changed(cx),
                InputEvent::Focus => {}
            },
        );

        #[cfg(windows)]
        let (hotkey, hotkey_unavailable) = match runtime_ports.register_hotkey() {
            Ok(hotkey) => (hotkey, false),
            Err(err) => {
                tracing::warn!("global hotkey unavailable: {err}");
                (None, true)
            }
        };
        #[cfg(not(windows))]
        let hotkey_unavailable = false;

        crate::shell::theme::ensure_shell_tokens(cx);
        cairn_ui::locale::init_layout_direction(cx);

        let rows_scroll = ScrollHandle::new();
        let table_scroll = ScrollHandle::new();
        let mut app = Self {
            i18n,
            label_cache: Default::default(),
            query: QueryDomain {
                search_input: SearchInputState::default(),
                query_text_metrics: Rc::new(RefCell::new(QueryTextMetrics::default())),
                search_focus,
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
                results_focus,
                rows_scroll: ScrollSync::new(rows_scroll),
                table_scroll,
                table,
                summary: ResultSummary::default(),
                column_widths,
                column_drag: None,
                snippet_preview: None,
                has_presented_results: false,
            },
            service: ServiceDomain {
                connection: ServiceConnection::initial(),
                probe_generation: 0,
                active_probe: None,
                is_refreshing_status: false,
                status: StatusBarModel::default(),
                session,
                content: SubsystemState::default(),
                property: SubsystemState::default(),
                journal: SubsystemState::default(),
                journal_entries: SubsystemState::default(),
                sources: Vec::new(),
                folder_source_action_pending: false,
                in_flight_sources_refresh: None,
                sources_generation: 0,
            },
            root_focus,
            zoom_level: settings.zoom_level,
            settings,
            system_dark,
            open_group_menu: None,
            result_menu_dismiss: None,
            _focus_lost: vec![focus_lost],
            _keyboard_modality: keyboard_modality,
            _window_activation: window_activation_subscription,
            sidebar_collapsed: false,
            sidebar_focus,
            nav_history: NavHistory::new(NavState {
                text: String::new(),
                filter: FilterCategory::All,
                source_scope: None,
            }),
            sidebar_scroll: ScrollHandle::default(),
            rename: RenameEditor {
                input: rename_input,
                draft: None,
                in_flight: false,
                _subscription: rename_subscription,
            },
            #[cfg(windows)]
            _hotkey: hotkey,
            recycle_bin: crate::shell::recycle_bin::RecycleBinView::closed(),
            delete_in_flight: false,
            toast: crate::shell::toast::ToastState::Hidden,
            tooltip_suppression: TooltipSuppression::default(),
            first_rows_frame: FirstRowsFrame::default(),
            next_toast_id: 0,
            table_reveal: TableRevealState::new(),
            update_state: crate::shell::update::UpdateState::Idle,
            window_resize: Default::default(),
            window_resize_subscription: None,
            runtime_ports,
            window_activation,
            lifecycle: if start_hidden {
                WindowLifecycle::Hidden
            } else {
                WindowLifecycle::Visible
            },
            tray_disconnect: None,
            tray_disconnect_generation: 0,
        };
        if !start_hidden {
            window.focus(&app.query.search_focus, cx);
        }
        // See docs/engineering/frontend.md#壳层布局与动效.
        app.window_resize_subscription =
            Some(cx.observe_window_bounds(window, |this, window, cx| {
                let size = (
                    f32::from(window.bounds().size.width),
                    f32::from(window.bounds().size.height),
                );
                if let Observed::Started(epoch) = this.window_resize.observe(size, Instant::now()) {
                    this.watch_window_resize(epoch, cx);
                    cx.notify();
                }
            }));
        app.schedule_startup_notices(hotkey_unavailable, cx);
        if start_hidden {
            app.release_background_state(cx);
        } else {
            app.check_service_connection(cx);
        }
        app
    }

    pub(crate) fn cached_text(&self, key: &'static str) -> SharedString {
        self.label_cache.get(&self.i18n, key)
    }

    pub(crate) fn service_polling_allowed(&self) -> bool {
        self.lifecycle == WindowLifecycle::Visible && self.service.connection.is_connected()
    }

    pub(crate) fn cached_control_name(
        &self,
        control: &crate::shell::accessibility::KeyControl,
    ) -> SharedString {
        self.label_cache.get(&self.i18n, control.message())
    }

    pub(crate) fn cached_control_name_at(
        &self,
        control: &crate::shell::accessibility::KeyControl,
        index: usize,
    ) -> SharedString {
        self.label_cache.get(&self.i18n, control.message_at(index))
    }

    pub(crate) fn begin_table_session(&mut self) {
        self.table_reveal.begin_session();
    }

    pub(crate) fn begin_table_replacement(&mut self) {
        self.begin_table_session();
        self.results.snippet_preview = None;
        self.query.cancel_in_flight_page();
        self.results.rows_scroll.handle.set_offset(Point::default());
        self.results.table.scroll_top = 0.0;
        self.results.table.set_rows(Vec::new(), 0);
        self.query.active_session_id = None;
        self.results.summary.clear();
    }

    pub(crate) fn bump_table_reveal(&mut self, cx: &mut Context<'_, Self>) {
        let reduce_motion = cx.reduce_motion();
        let Some(epoch) = self.table_reveal.start_reveal(reduce_motion) else {
            cx.notify();
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(crate::motion::MASK_DISSOLVE_CLEANUP)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.table_reveal.finish_reveal(epoch) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn note_table_content(&mut self, cx: &mut Context<'_, Self>) {
        if self.table_reveal.is_waiting() && self.results.table.total_rows() > 0 {
            self.bump_table_reveal(cx);
        }
    }

    pub(crate) fn note_table_empty(&mut self, cx: &mut Context<'_, Self>) {
        if self.table_reveal.is_waiting() {
            self.bump_table_reveal(cx);
        }
    }

    pub fn set_initial_query(&mut self, text: &str, cx: &mut Context<'_, Self>) {
        self.query.search_input.text = text.to_string();
        self.query.search_input.selection = text.len()..text.len();
        self.request_result_set(crate::search::ResultSetChange::Probe, cx);
    }

    fn query_text_style(&self, window: &Window) -> (Pixels, TextStyle) {
        let metrics = self.query.query_text_metrics.borrow();
        if metrics.font_size > px(0.0) {
            (metrics.font_size, metrics.style.clone())
        } else {
            let style = window.text_style();
            (style.font_size.to_pixels(window.rem_size()), style)
        }
    }

    pub(crate) fn query_text_layout(&self, window: &Window) -> Arc<LineLayout> {
        let text = &self.query.search_input.text;
        let (font_size, style) = self.query_text_style(window);
        window
            .text_system()
            .layout_line(text, font_size, &[style.to_run(text.len())], None)
    }

    pub fn query_byte_index_for_point(&self, point: Point<Pixels>, window: &Window) -> usize {
        let text = &self.query.search_input.text;
        if text.is_empty() {
            return 0;
        }
        let origin_x = self.query.query_text_metrics.borrow().bounds.origin.x;
        let x = (point.x - origin_x).max(px(0.0));
        let layout = self.query_text_layout(window);
        let mut byte = layout.closest_index_for_x(x).min(text.len());
        while byte > 0 && !text.is_char_boundary(byte) {
            byte -= 1;
        }
        byte
    }
}

#[cfg(windows)]
pub fn trim_working_set() {
    use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle to this process; `usize::MAX` asks Windows to empty the working set.
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

#[cfg(not(windows))]
pub fn trim_working_set() {}

impl EntityInputHandler for CairnApp {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<'_, Self>,
    ) -> Option<String> {
        let mapper = crate::search::input::Utf16Utf8Mapper::new(&self.query.search_input.text);
        let u8_range = mapper.utf16_to_utf8_range(range_utf16.clone());
        let start = u8_range.start.min(self.query.search_input.text.len());
        let end = u8_range.end.min(self.query.search_input.text.len());
        (start <= end).then(|| {
            *adjusted_range = Some(range_utf16);
            self.query.search_input.text[start..end].to_string()
        })
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<'_, Self>,
    ) -> Option<UTF16Selection> {
        let (start, end) = self.query.search_input.normalized_selection();
        let mapper = crate::search::input::Utf16Utf8Mapper::new(&self.query.search_input.text);
        let range = mapper.utf8_to_utf16_range(start..end);
        let reversed =
            self.query.search_input.selection.start > self.query.search_input.selection.end;
        Some(UTF16Selection { range, reversed })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<'_, Self>,
    ) -> Option<Range<usize>> {
        let marked = self.query.search_input.marked_range.as_ref()?;
        let mapper = crate::search::input::Utf16Utf8Mapper::new(&self.query.search_input.text);
        Some(mapper.utf8_to_utf16_range(marked.clone()))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) {
        self.query.search_input.marked_range = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        replacement_range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.query
            .search_input
            .handle_replace_text_in_range(replacement_range, text);
        self.schedule_text_search(cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.query
            .search_input
            .handle_replace_and_mark_text_in_range(range_utf16, new_text, new_selected_range);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _cx: &mut Context<'_, Self>,
    ) -> Option<Bounds<Pixels>> {
        self.query.query_text_metrics.borrow_mut().bounds = element_bounds;

        let mapper = crate::search::input::Utf16Utf8Mapper::new(&self.query.search_input.text);
        let byte_index = mapper
            .utf16_to_utf8_offset(range_utf16.end)
            .min(self.query.search_input.text.len());
        let caret_x = self.query_text_layout(window).x_for_index(byte_index);
        Some(crate::search::input::candidate_window_bounds(
            element_bounds,
            caret_x,
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        _cx: &mut Context<'_, Self>,
    ) -> Option<usize> {
        let byte_index = self.query_byte_index_for_point(point, window);
        let mapper = crate::search::input::Utf16Utf8Mapper::new(&self.query.search_input.text);
        Some(mapper.utf8_to_utf16_offset(byte_index))
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let mapper = crate::search::input::Utf16Utf8Mapper::new(&self.query.search_input.text);
        self.query.search_input.selection = mapper.utf16_to_utf8_range(range_utf16);
        cx.notify();
    }
}

#[cfg(test)]
pub(crate) use tests::test_row;

#[cfg(test)]
mod tests {
    use super::{CairnApp, FirstRowsFrame, ResultSummary, TableRevealState, join_row_path};
    use crate::search::ResultSetChange;
    use cairn_protocol::message::{FileRowData, SourceId};
    use cairn_protocol::status::{
        SourceKind, SourceStatusSummary, VolumeState, VolumeStatusSummary,
    };
    use gpui_kit::AppContext;
    use std::sync::Arc;
    pub(crate) fn test_row(name: &str) -> FileRowData {
        FileRowData {
            frn: 1,
            name: name.to_string(),
            path: r"C:\".to_string(),
            size: 1,
            modified_ts: 0,
            created_ts: 0,
            is_dir: false,
            flags: 0,
            name_highlights: Vec::new(),
            path_highlights: Vec::new(),
            snippets: Vec::new(),
            properties: None,
        }
    }

    fn with_app(
        test: impl FnOnce(&mut CairnApp, &mut gpui_kit::gpui::Context<'_, CairnApp>) + 'static,
    ) {
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(false);
            let _ = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..gpui_kit::gpui::WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let app = cx.new(|cx| CairnApp::new(window, cx));
                    app.update(cx, test);
                    app
                },
            );
            cx.quit();
        });
    }

    #[test]
    fn row_paths_join_without_doubling_the_separator() {
        assert_eq!(join_row_path("C:\\dir", "a.rs"), "C:\\dir\\a.rs");
        assert_eq!(join_row_path("C:\\dir\\", "a.rs"), "C:\\dir\\a.rs");
    }

    fn folder_source(id: u32, kind: SourceKind) -> SourceStatusSummary {
        SourceStatusSummary {
            source_id: SourceId(id),
            kind,
            root_path: r"D:\Work".to_string(),
            volume_guid: String::new(),
            status: VolumeState::Synced,
            indexed_count: 10,
            live_watch_enabled: true,
        }
    }

    #[test]
    fn a_folder_source_row_sets_and_clears_the_query_scope() {
        use crate::search::filters::FilterCategory;

        with_app(|this, cx| {
            this.service.sources = vec![
                folder_source(2, SourceKind::NtfsVolume),
                folder_source(1000, SourceKind::Folder),
            ];
            this.query.search_input.set_text("report");
            this.query.active_filter = FilterCategory::Document;

            this.select_folder_source(SourceId(1000), cx);
            assert_eq!(this.query.source_scope, Some(SourceId(1000)));
            assert_eq!(this.query.search_input.text, "report");
            assert_eq!(this.query.active_filter, FilterCategory::Document);
            assert!(
                this.query.is_searching(),
                "the place change re-asks the query"
            );
            assert_eq!(
                this.results.table.total_rows(),
                0,
                "the previous source's rows leave at once"
            );

            this.select_folder_source(SourceId(1000), cx);
            assert!(
                this.query.source_scope.is_none(),
                "a second press releases the scope"
            );
            assert!(this.query.is_searching());

            this.select_folder_source(SourceId(2), cx);
            assert!(
                this.query.source_scope.is_none(),
                "an NTFS volume is not a folder-source scope"
            );
        });
    }

    #[test]
    fn a_file_type_row_releases_the_query_scope() {
        use crate::search::filters::FilterCategory;

        with_app(|this, cx| {
            this.service.sources = vec![folder_source(1000, SourceKind::Folder)];
            this.select_folder_source(SourceId(1000), cx);
            assert!(this.query.source_scope.is_some());

            this.set_filter(FilterCategory::All, cx);
            assert!(this.query.source_scope.is_none());
            assert_eq!(this.query.active_filter, FilterCategory::All);
        });
    }

    #[test]
    fn a_removed_source_releases_its_query_scope() {
        with_app(|this, cx| {
            this.service.sources = vec![folder_source(1000, SourceKind::Folder)];
            this.select_folder_source(SourceId(1000), cx);
            assert!(this.query.source_scope.is_some());

            this.apply_sources_snapshot(Vec::new(), cx);

            assert!(this.query.source_scope.is_none());
            assert!(this.query.is_searching());
        });
    }

    #[test]
    fn a_category_switch_starts_a_replacement_entrance() {
        use crate::search::filters::FilterCategory;

        with_app(|this, cx| {
            this.results.table.set_rows(vec![test_row("old.txt")], 1);
            assert!(this.table_reveal.is_initial());
            let epoch = this.table_reveal.epoch();

            this.set_filter(FilterCategory::Document, cx);
            assert!(
                this.table_reveal.is_waiting(),
                "a new location opens a table session"
            );
            assert_eq!(
                this.results.table.total_rows(),
                0,
                "the previous location's rows leave at once"
            );
            assert_eq!(
                this.table_reveal.epoch(),
                epoch,
                "no fade runs before the new content exists"
            );

            this.results.table.set_rows(vec![test_row("new.docx")], 1);
            this.note_table_content(cx);
            assert!(this.table_reveal.is_revealing());
            assert_ne!(
                this.table_reveal.epoch(),
                epoch,
                "the new page receives a fresh fade epoch"
            );
        });
    }

    #[test]
    fn a_table_refresh_replaces_the_result_set_at_once() {
        with_app(|this, cx| {
            this.results.table.set_rows(vec![test_row("old.txt")], 1);
            assert!(this.table_reveal.is_initial());
            let epoch = this.table_reveal.epoch();

            this.refresh_current_view(cx);
            assert!(
                this.table_reveal.is_waiting(),
                "refresh opens a table session"
            );
            assert_eq!(
                this.results.table.total_rows(),
                0,
                "the stale rows leave before the new page exists"
            );
            assert_eq!(this.table_reveal.epoch(), epoch);

            this.results.table.set_rows(vec![test_row("old.txt")], 1);
            this.note_table_content(cx);
            assert!(this.table_reveal.is_revealing());
            assert_ne!(
                this.table_reveal.epoch(),
                epoch,
                "the refreshed page receives a fresh fade epoch"
            );
        });
    }

    #[test]
    fn a_sort_keeps_the_rows_without_a_table_entrance() {
        with_app(|this, cx| {
            this.results.table.set_rows(vec![test_row("old.txt")], 1);
            this.table_reveal.begin_session();
            let epoch = this.table_reveal.start_reveal(false).unwrap();
            assert!(this.table_reveal.finish_reveal(epoch));
            assert!(this.table_reveal.is_settled());

            this.request_result_set(ResultSetChange::InPlace, cx);
            assert!(!this.table_reveal.is_waiting(), "sorting opens no session");
            assert_eq!(this.results.table.total_rows(), 1, "the rows stay");
            assert!(this.table_reveal.is_settled(), "nothing fades");
        });
    }

    #[test]
    fn a_background_refresh_keeps_rows_without_a_table_entrance() {
        with_app(|this, cx| {
            this.results.table.set_rows(vec![test_row("a.txt")], 1);
            this.request_result_set(ResultSetChange::Background, cx);
            assert_eq!(this.results.table.total_rows(), 1, "the rows stay");
            assert!(!this.table_reveal.is_waiting());
            this.note_table_content(cx);
            assert!(this.table_reveal.is_initial(), "nothing fades");
        });
    }

    #[test]
    fn a_probe_refreshes_silently_with_or_without_rows() {
        with_app(|this, cx| {
            this.results.table.set_rows(vec![test_row("a.txt")], 1);
            assert!(this.table_reveal.is_initial());

            this.request_result_set(ResultSetChange::Probe, cx);
            assert!(
                !this.table_reveal.is_waiting(),
                "a probe over rows opens no session"
            );
            assert_eq!(this.results.table.total_rows(), 1, "the rows stay");
            assert!(this.table_reveal.is_initial(), "nothing fades");

            this.results.table.set_rows(Vec::new(), 0);
            this.request_result_set(ResultSetChange::Probe, cx);
            assert!(
                !this.table_reveal.is_waiting(),
                "an empty-table probe also opens no session"
            );
            this.note_table_empty(cx);
            assert!(this.table_reveal.is_initial(), "nothing fades");
        });
    }

    #[test]
    fn a_refresh_keeps_the_rows_while_a_place_change_does_not() {
        use crate::search::filters::FilterCategory;

        fn catching_up(this: &mut CairnApp) {
            this.service
                .status
                .update_volumes(vec![VolumeStatusSummary {
                    drive_letter: 'C',
                    volume_guid: r"\\?\Volume{test}\".to_string(),
                    status: VolumeState::CatchingUp(50),
                    indexed_count: 1,
                    usn_enabled: true,
                }]);
        }

        with_app(|this, cx| {
            this.results.table.set_rows(vec![test_row("old.txt")], 1);
            assert!(this.table_reveal.is_initial());
            catching_up(this);

            this.request_result_set(ResultSetChange::Refresh, cx);
            assert_eq!(
                this.results.table.total_rows(),
                1,
                "a refresh keeps rows that already describe this place"
            );
            assert!(
                !this.table_reveal.is_waiting(),
                "the poll answers the refresh without an entrance"
            );

            this.set_filter(FilterCategory::All, cx);
            assert_eq!(
                this.results.table.total_rows(),
                1,
                "re-selecting the active location is the same refresh"
            );

            this.request_result_set(ResultSetChange::Replace, cx);
            assert_eq!(
                this.results.table.total_rows(),
                0,
                "another place's rows never wait for the index"
            );
            assert!(
                this.table_reveal.is_waiting(),
                "the place change owes its own first page"
            );
        });
    }

    #[test]
    fn a_local_takeover_supersedes_an_in_flight_query_and_clears_the_session() {
        with_app(|this, cx| {
            this.request_result_set(ResultSetChange::InPlace, cx);
            let stale_id = this.query.query_id();
            this.query.active_session_id = Some(7);

            this.take_table_for_local_rows();

            assert_ne!(this.query.query_id(), stale_id, "the answer is superseded");
            assert!(
                this.query.active_session_id.is_none(),
                "the old session can no longer page the new rows"
            );
            assert!(
                !this.query.is_searching(),
                "the coordinator holds no stale in-flight query"
            );
        });
    }

    #[test]
    fn a_replacement_supersedes_the_answer_the_index_guard_leaves_behind() {
        with_app(|this, cx| {
            this.results.table.set_rows(Vec::new(), 0);
            this.request_result_set(ResultSetChange::InPlace, cx);
            let stale_id = this.query.query_id();
            assert!(this.query.is_searching(), "the first request is in flight");

            this.service
                .status
                .update_volumes(vec![VolumeStatusSummary {
                    drive_letter: 'C',
                    volume_guid: r"\\?\Volume{test}\".to_string(),
                    status: VolumeState::CatchingUp(50),
                    indexed_count: 1,
                    usn_enabled: true,
                }]);
            this.request_result_set(ResultSetChange::Replace, cx);

            assert_ne!(
                this.query.query_id(),
                stale_id,
                "the replacement supersedes the in-flight answer"
            );
            assert!(!this.query.is_searching(), "the stale request is stopped");
            assert!(
                this.table_reveal.is_waiting(),
                "the replacement waits for its own first page"
            );
        });
    }

    #[test]
    fn first_startup_content_starts_a_reveal() {
        with_app(|this, cx| {
            this.apply_query_payload(
                true,
                cairn_protocol::message::ResponsePayload::QueryResult {
                    query_id: 1,
                    session_id: 1,
                    total_matches: 1,
                    total_bytes: 1,
                    first_page: vec![test_row("report.txt")],
                    applied_sort: Default::default(),
                    degraded: None,
                },
                cx,
            );
            assert!(this.table_reveal.is_revealing());
        });
    }

    #[test]
    fn repeated_content_notifications_do_not_restart_the_same_reveal() {
        with_app(|this, cx| {
            this.begin_table_session();
            this.results.table.set_rows(vec![test_row("report.txt")], 1);
            this.note_table_content(cx);
            assert!(this.table_reveal.is_revealing());
            let epoch = this.table_reveal.epoch();

            this.note_table_content(cx);
            this.note_table_empty(cx);
            assert_eq!(this.table_reveal.epoch(), epoch);
        });
    }

    #[test]
    fn a_new_table_session_invalidates_the_previous_reveal_epoch() {
        let mut reveal = TableRevealState::new();
        reveal.begin_session();
        let first = reveal.start_reveal(false).expect("first session reveals");
        assert!(reveal.is_revealing());

        reveal.begin_session();
        assert!(reveal.is_waiting());
        assert!(!reveal.finish_reveal(first));

        let second = reveal.start_reveal(false).expect("second session reveals");
        assert_ne!(second, first);
        assert!(!reveal.finish_reveal(first));
        assert!(reveal.is_revealing());
        assert!(reveal.finish_reveal(second));
        assert!(reveal.is_settled());
    }

    #[test]
    fn reduced_motion_table_reveal_settles_without_an_animation_epoch() {
        let mut reveal = TableRevealState::new();
        reveal.begin_session();
        assert_eq!(reveal.start_reveal(true), None);
        assert!(reveal.is_settled());
    }

    #[test]
    fn reduced_motion_bump_leaves_no_pending_table_reveal() {
        with_app(|this, cx| {
            cx.set_reduce_motion(true);
            this.begin_table_session();
            this.bump_table_reveal(cx);
            assert!(this.table_reveal.is_settled());
        });
    }

    #[test]
    fn to_query_defaults_clears_text_modifiers_under_regex() {
        with_app(|this, _cx| {
            use crate::search::{QueryToggle, TextModifier};

            this.query
                .toggle(QueryToggle::Modifier(TextModifier::Pinyin));
            assert!(this.query.to_query_defaults(false, false).pinyin);

            this.query.toggle(QueryToggle::Regex);
            let defaults = this.query.to_query_defaults(true, true);
            assert!(defaults.is_regex);
            assert!(
                !defaults.pinyin
                    && !defaults.ignore_punctuation
                    && !defaults.ignore_whitespace
                    && !defaults.ignore_diacritics
            );
        });
    }

    fn bin_item(name: &str) -> crate::shell::os::RecycleBinItem {
        crate::shell::os::RecycleBinItem {
            name: name.to_string(),
            name_lower: name.to_lowercase(),
            extension_lower: String::new(),
            original_dir: r"C:\work".to_string(),
            original_dir_lower: r"c:\work".to_string(),
            fs_path: String::new(),
            deleted_ts: 1_760_000_000,
            size: 1,
            is_dir: false,
        }
    }

    fn query_result(
        total_matches: usize,
        total_bytes: u64,
    ) -> cairn_protocol::message::ResponsePayload {
        cairn_protocol::message::ResponsePayload::QueryResult {
            query_id: 1,
            session_id: 1,
            total_matches,
            total_bytes,
            first_page: Vec::new(),
            applied_sort: Default::default(),
            degraded: None,
        }
    }

    #[test]
    fn a_result_summary_is_unknown_until_a_result_set_completes() {
        let i18n = crate::shell::i18n::I18nManager::default();
        let mut summary = ResultSummary::default();
        assert!(!summary.is_known());

        summary.set(0, 0);
        assert!(summary.is_known());
        let zero = summary.text(&i18n);
        assert!(zero.contains('0'), "{zero}");

        summary.set(1_409_944, 1_500_000_000);
        assert_eq!(summary.count(), 1_409_944);
        assert_eq!(summary.bytes(), 1_500_000_000);
        let text = summary.text(&i18n);
        assert!(
            text.contains("1409944") || text.contains("1,409,944"),
            "{text}"
        );
        assert!(text.contains("GB"), "{text}");

        summary.clear();
        assert!(!summary.is_known());
        assert_eq!(summary.count(), 0);
        assert_eq!(summary.bytes(), 0);
    }

    #[test]
    fn zero_byte_results_omit_the_size_while_known() {
        let zh = crate::shell::i18n::I18nManager::new("zh-CN");
        let en = crate::shell::i18n::I18nManager::new("en-US");
        let mut summary = ResultSummary::default();
        summary.set(206_211, 0);

        let zh_text = summary.text(&zh);
        assert!(zh_text.contains("206,211"), "{zh_text}");
        assert!(zh_text.contains("项目"), "{zh_text}");
        assert!(
            !zh_text.contains("0 B") && !zh_text.contains("0B"),
            "{zh_text}"
        );

        let en_text = summary.text(&en);
        assert!(en_text.contains("206,211"), "{en_text}");
        assert!(en_text.contains("items"), "{en_text}");
        assert!(
            !en_text.contains("0 B") && !en_text.contains("0B"),
            "{en_text}"
        );
    }

    #[test]
    fn a_background_refresh_updates_the_summary_with_its_rows() {
        with_app(|this, cx| {
            this.apply_query_payload(true, query_result(3, 1_500_000_000), cx);
            assert!(this.results.summary.is_known());
            assert_eq!(this.results.summary.count(), 3);
            assert_eq!(this.results.summary.bytes(), 1_500_000_000);
            let text = this.results.summary.text(&this.i18n);
            assert!(text.contains("GB"), "{text}");

            this.apply_query_payload(false, query_result(5, 0), cx);
            assert_eq!(this.results.summary.count(), 5);
            assert_eq!(this.results.summary.bytes(), 0);
            assert!(
                this.results.table.total_rows() == 5,
                "the background answer keeps its row count with the summary"
            );
        });
    }

    #[test]
    fn starting_a_new_result_set_clears_the_previous_summary() {
        with_app(|this, cx| {
            this.apply_query_payload(true, query_result(3, 300), cx);
            assert!(this.results.summary.is_known());

            this.begin_table_replacement();
            assert!(
                !this.results.summary.is_known(),
                "the band must not show the previous result set while the new one loads"
            );
            assert!(this.results.table.total_rows() == 0);
        });
    }

    #[test]
    fn a_recycle_bin_listing_feeds_the_result_summary() {
        with_app(|this, cx| {
            this.apply_query_payload(true, query_result(3, 300), cx);

            this.recycle_bin.begin_load();
            this.recycle_bin.install_listing(vec![
                Arc::new(bin_item("alpha.txt")),
                Arc::new(bin_item("beta.txt")),
            ]);
            this.apply_recycle_bin_filter(true, cx);

            assert!(this.results.summary.is_known());
            assert_eq!(this.results.summary.count(), 2);
            assert_eq!(
                this.results.summary.bytes(),
                0,
                "a shell listing reports items, not file bytes"
            );
            let text = this.results.summary.text(&this.i18n);
            assert!(text.contains('2'), "{text}");

            this.recycle_bin.begin_load();
            this.recycle_bin.install_listing(Vec::new());
            this.apply_recycle_bin_filter(true, cx);
            assert!(this.results.summary.is_known());
            assert_eq!(
                this.results.summary.count(),
                0,
                "an empty bin is a known zero-item result"
            );
        });
    }

    #[test]
    fn first_rows_frame_is_recorded_once_per_instance() {
        let mut first = FirstRowsFrame::default();
        let mut second = FirstRowsFrame::default();

        assert!(first.record(true));
        assert!(
            !first.record(true),
            "one window reports its first row frame once"
        );
        assert!(
            second.record(true),
            "another window keeps its own first-frame marker"
        );
        assert!(first.is_recording() && second.is_recording());
    }

    #[test]
    fn empty_rows_do_not_consume_the_first_frame_marker() {
        let mut frame = FirstRowsFrame::default();

        assert!(!frame.record(false));
        assert!(!frame.is_recording());
        assert!(
            frame.record(true),
            "the first frame that actually paints rows still records"
        );
    }
}

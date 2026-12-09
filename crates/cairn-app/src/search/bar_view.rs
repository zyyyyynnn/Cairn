// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Search input band and matching options trigger view.

use crate::app::{CairnApp, element_id, layout};
use crate::search::QueryToggle;
use crate::search::modifiers::TextModifier;
use crate::shell::accessibility::{self, ControlElement};
use crate::shell::commands::{
    CopyTextOrPaths, CutQueryText, PasteQueryText, RedoQueryText, SelectAll, ToggleCaseSensitive,
    ToggleMatchPath, ToggleRegex, ToggleWholeWord, UndoQueryText, WINDOW_CONTEXT,
};
use crate::shell::theme::{self, ShellTokens};
use crate::view::announce_shortcut;
use gpui_kit::assets::IconName as AssetIconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Icon, IconName, Sizable as _, h_flex};
use gpui_kit::gpui::StatefulInteractiveElement as _;
use gpui_kit::gpui::prelude::FluentBuilder as _;
use gpui_kit::gpui::*;
use std::rc::Rc;

const HAIRLINE: Pixels = theme::HAIRLINE;

impl CairnApp {
    pub(crate) fn render_search_band(
        &self,
        tokens: &ShellTokens,
        is_focused: bool,
        focus_handle: FocusHandle,
        view: Entity<CairnApp>,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> Div {
        h_flex()
            .h(rems(layout::SEARCH_BAND_HEIGHT))
            .items_center()
            .pl(rems(layout::SEARCH_BAND_LEAD))
            .pr(rems(layout::SEARCH_BAND_LEAD))
            .bg(tokens.chrome)
            .child(self.render_query_box(tokens, is_focused, focus_handle, view, window, cx))
    }

    pub(crate) fn render_query_box(
        &self,
        tokens: &ShellTokens,
        is_focused: bool,
        focus_handle: FocusHandle,
        view: Entity<CairnApp>,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> ControlElement {
        let control = accessibility::control("search-input");
        let clear = accessibility::control("search-clear");
        let metrics = self.query.query_text_metrics.clone();
        let case_view = view.clone();
        let whole_view = view.clone();
        let matchpath_view = view.clone();
        let regex_view = view.clone();
        let accessible_name = match self.location_profile().search_aria_label_key {
            Some(key) => self.cached_text(key),
            None => self.cached_control_name(control),
        };

        let clear_label = self.cached_control_name(clear);
        let show_clear = !self.query.search_input.text.is_empty();
        announce_shortcut(accessibility::element(control), control)
            .aria_label(accessible_name)
            .aria_placeholder(self.placeholder_text())
            .track_focus(&focus_handle)
            .relative()
            .flex_1()
            .min_w_0()
            .h(rems(layout::ROW_HEIGHT))
            .pl(rems(layout::SEARCH_INPUT_LEAD))
            .pr(rems(layout::SEARCH_INPUT_LEAD))
            .gap(rems(layout::INNER_SPACING))
            .flex()
            .items_center()
            .rounded(tokens.radius)
            .bg(if is_focused {
                tokens.background
            } else {
                tokens.muted
            })
            .border_1()
            .border_color(if is_focused {
                tokens.ring
            } else {
                tokens.control_stroke
            })
            .text_color(tokens.foreground)
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.dismiss_result_selection_on_chrome_press(cx);
                    this.query.search_focus.focus(window, cx);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                this.handle_query_edit_key(event, cx);
            }))
            .child(self.render_scope_chip(tokens, &view, window, cx))
            .child(
                div()
                    .id("query-text-area")
                    .flex_1()
                    .min_w_0()
                    .relative()
                    .h_full()
                    .flex()
                    .items_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            this.dismiss_result_selection_on_chrome_press(cx);
                            this.query.search_focus.focus(window, cx);
                            let byte_idx = this.query_byte_index_for_point(event.position, window);
                            this.handle_search_bar_mouse_down(
                                byte_idx,
                                event.click_count,
                                event.modifiers.shift,
                            );
                            cx.notify();
                        }),
                    )
                    .context_menu({
                        let menu_view = view.clone();
                        let i18n = Rc::clone(&self.i18n);
                        move |menu, _window, _cx| {
                            let clear_view = menu_view.clone();
                            menu.min_w(_window.rem_size() * 12.0)
                                .menu(i18n.get_text("query_undo"), Box::new(UndoQueryText))
                                .menu(i18n.get_text("query_redo"), Box::new(RedoQueryText))
                                .separator()
                                .menu(i18n.get_text("query_cut"), Box::new(CutQueryText))
                                .menu(i18n.get_text("query_copy"), Box::new(CopyTextOrPaths))
                                .menu(i18n.get_text("query_paste"), Box::new(PasteQueryText))
                                .separator()
                                .menu(i18n.get_text("edit_select_all"), Box::new(SelectAll))
                                .item(PopupMenuItem::new(i18n.get_text("query_clear")).on_click(
                                    move |_, window, cx| {
                                        clear_view.update(cx, |this, cx| {
                                            this.clear_query_and_scope(window, cx);
                                        });
                                    },
                                ))
                        }
                    })
                    .child(
                        canvas(
                            |_bounds, _window, _cx| {},
                            move |bounds, _, window, cx| {
                                {
                                    let style = window.text_style();
                                    let mut metrics = metrics.borrow_mut();
                                    metrics.bounds = bounds;
                                    metrics.font_size =
                                        style.font_size.to_pixels(window.rem_size());
                                    metrics.style = style;
                                }
                                window.handle_input(
                                    &focus_handle,
                                    ElementInputHandler::new(bounds, view.clone()),
                                    cx,
                                );
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(self.render_query_text(tokens, is_focused, window)),
            )
            .when(show_clear, |this| {
                this.child(
                    Button::new(clear.element)
                        .ghost()
                        .small()
                        .min_w(rems(24.0 / theme::BASE_FONT_PX))
                        .min_h(rems(24.0 / theme::BASE_FONT_PX))
                        .flex_shrink_0()
                        .icon(AssetIconName::X)
                        .accessibility_label(clear_label)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss_result_selection_on_chrome_press(cx);
                            this.clear_query_and_scope(window, cx);
                        })),
                )
            })
            .when(!self.location_profile().is_local_listing, |this| {
                this.child(div().w(HAIRLINE).h_5().bg(tokens.border).flex_shrink_0())
                    .child(
                        h_flex()
                            .items_center()
                            .gap(rems(layout::SPACE_4))
                            .flex_shrink_0()
                            .child(
                                self.match_toggle_button(
                                    tokens,
                                    "toggle-case",
                                    "Aa",
                                    self.query.is_toggle_checked(QueryToggle::Case),
                                )
                                .tooltip_with_action(
                                    self.cached_control_name(accessibility::control("toggle-case")),
                                    &ToggleCaseSensitive,
                                    Some(WINDOW_CONTEXT),
                                )
                                .on_click(move |_, window, cx| {
                                    case_view.update(cx, |this, cx| {
                                        this.toggle_case_sensitive(
                                            &ToggleCaseSensitive,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                            )
                            .child(
                                self.match_toggle_button(
                                    tokens,
                                    "toggle-whole-word",
                                    "ab",
                                    self.query.is_toggle_checked(QueryToggle::WholeWord),
                                )
                                .tooltip_with_action(
                                    self.cached_control_name(accessibility::control(
                                        "toggle-whole-word",
                                    )),
                                    &ToggleWholeWord,
                                    Some(WINDOW_CONTEXT),
                                )
                                .on_click(move |_, window, cx| {
                                    whole_view.update(cx, |this, cx| {
                                        this.toggle_whole_word(&ToggleWholeWord, window, cx);
                                    });
                                }),
                            )
                            .child(
                                self.match_toggle_button(
                                    tokens,
                                    "toggle-match-path",
                                    "/",
                                    self.query.is_toggle_checked(QueryToggle::MatchPath),
                                )
                                .tooltip_with_action(
                                    self.cached_control_name(accessibility::control(
                                        "toggle-match-path",
                                    )),
                                    &ToggleMatchPath,
                                    Some(WINDOW_CONTEXT),
                                )
                                .on_click(move |_, window, cx| {
                                    matchpath_view.update(cx, |this, cx| {
                                        this.toggle_match_path(&ToggleMatchPath, window, cx);
                                    });
                                }),
                            )
                            .child(
                                self.match_toggle_button(
                                    tokens,
                                    "toggle-regex",
                                    ".*",
                                    self.query.is_toggle_checked(QueryToggle::Regex),
                                )
                                .tooltip_with_action(
                                    self.cached_control_name(accessibility::control(
                                        "toggle-regex",
                                    )),
                                    &ToggleRegex,
                                    Some(WINDOW_CONTEXT),
                                )
                                .on_click(move |_, window, cx| {
                                    regex_view.update(cx, |this, cx| {
                                        this.toggle_regex(&ToggleRegex, window, cx);
                                    });
                                }),
                            )
                            .child(
                                self.match_toggle_button(
                                    tokens,
                                    "toggle-pinyin",
                                    "拼",
                                    self.query.is_toggle_checked(QueryToggle::Modifier(
                                        TextModifier::Pinyin,
                                    )),
                                )
                                .tooltip(
                                    self.cached_control_name(accessibility::control(
                                        "toggle-pinyin",
                                    )),
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.query.search_focus.focus(window, cx);
                                        this.toggle_query_option(
                                            QueryToggle::Modifier(TextModifier::Pinyin),
                                            cx,
                                        );
                                    },
                                )),
                            ),
                    )
            })
    }

    pub(crate) fn render_query_text(
        &self,
        tokens: &ShellTokens,
        is_focused: bool,
        window: &Window,
    ) -> Div {
        if self.query.search_input.text.is_empty() {
            let placeholder = div()
                .text_color(tokens.muted_foreground)
                .child(self.placeholder_text());
            return div()
                .relative()
                .flex()
                .items_center()
                .min_w_0()
                .when(is_focused, |this| {
                    this.child(div().absolute().left_0().w(HAIRLINE).h_5().bg(tokens.caret))
                })
                .child(placeholder);
        }
        let text = &self.query.search_input.text;
        let (sel_start, sel_end) = self.query.search_input.normalized_selection();
        let has_selection = sel_start < sel_end;

        if !is_focused && !has_selection && self.query.search_input.marked_range.is_none() {
            return div()
                .flex()
                .items_center()
                .min_w_0()
                .overflow_hidden()
                .child(div().whitespace_nowrap().child(text.clone()));
        }

        let layout = self.query_text_layout(window);

        let mut container = div()
            .relative()
            .flex()
            .items_center()
            .min_w_0()
            .overflow_hidden();

        if has_selection {
            let sel_x1 = layout.x_for_index(sel_start);
            let sel_x2 = layout.x_for_index(sel_end);
            let (sel_left, sel_width) = if sel_x2 >= sel_x1 {
                (sel_x1, sel_x2 - sel_x1)
            } else {
                (sel_x2, sel_x1 - sel_x2)
            };
            container = container.child(
                div()
                    .absolute()
                    .left(sel_left)
                    .w(sel_width)
                    .h_5()
                    .bg(tokens.selection),
            );
        }

        if let Some(range) = &self.query.search_input.marked_range {
            let mark_start = range.start.min(range.end).min(text.len());
            let mark_end = range.start.max(range.end).min(text.len());
            if mark_start < mark_end {
                let mark_x1 = layout.x_for_index(mark_start);
                let mark_x2 = layout.x_for_index(mark_end);
                let (mark_left, mark_width) = if mark_x2 >= mark_x1 {
                    (mark_x1, mark_x2 - mark_x1)
                } else {
                    (mark_x2, mark_x1 - mark_x2)
                };
                container = container.child(
                    div()
                        .absolute()
                        .left(mark_left)
                        .w(mark_width)
                        .bottom_0()
                        .h(HAIRLINE)
                        .bg(tokens.ring),
                );
            }
        }

        container = container.child(div().whitespace_nowrap().child(text.clone()));

        if is_focused && !has_selection {
            let caret_x = layout.x_for_index(sel_start);
            container = container.child(
                div()
                    .absolute()
                    .left(caret_x)
                    .w(HAIRLINE)
                    .h_5()
                    .bg(tokens.caret),
            );
        }

        container
    }

    pub(crate) fn placeholder_text(&self) -> SharedString {
        self.cached_text(self.location_profile().search_placeholder_key)
    }

    pub(crate) fn handle_search_bar_mouse_down(
        &mut self,
        byte_idx: usize,
        click_count: usize,
        shift: bool,
    ) {
        if click_count == 1 {
            if shift {
                let anchor = self
                    .query
                    .text_selection_anchor
                    .unwrap_or(self.query.search_input.selection.start);
                self.query.text_selection_anchor = Some(anchor);
                self.query.search_input.selection = anchor..byte_idx;
            } else {
                self.query.text_selection_anchor = Some(byte_idx);
                self.query.search_input.selection = byte_idx..byte_idx;
            }
        } else if click_count == 2 {
            self.query.search_input.select_word_at(byte_idx);
            self.query.text_selection_anchor = None;
        } else if click_count >= 3 {
            self.query.search_input.select_all();
            self.query.text_selection_anchor = None;
        }
    }
    fn match_toggle_button(
        &self,
        tokens: &ShellTokens,
        control_key: &'static str,
        glyph: &'static str,
        checked: bool,
    ) -> Button {
        let control = accessibility::control(control_key);
        let button = Button::new(control.element)
            .ghost()
            .small()
            .min_w(rems(24.0 / theme::BASE_FONT_PX))
            .min_h(rems(24.0 / theme::BASE_FONT_PX))
            .flex_shrink_0()
            .label(glyph)
            .toggled(checked)
            .accessibility_label(self.cached_control_name(control));
        if checked {
            button.bg(tokens.foreground).text_color(tokens.background)
        } else {
            button.text_color(tokens.muted_foreground)
        }
    }

    fn render_scope_chip(
        &self,
        tokens: &ShellTokens,
        view: &Entity<CairnApp>,
        window: &Window,
        _cx: &mut Context<'_, Self>,
    ) -> Div {
        let scope_label = crate::app::tabs::parent_term_dir(&self.query.search_input.text)
            .map(|dir| crate::app::tabs::leaf_name(&dir))
            .or_else(|| {
                self.query
                    .source_scope
                    .map(|scope| self.scope_leaf_label(scope))
            });
        let toggle_view = view.clone();
        let chip: AnyElement = match scope_label {
            None => div()
                .child(
                    Button::new("scope-chip")
                        .ghost()
                        .small()
                        .min_w(rems(24.0 / theme::BASE_FONT_PX))
                        .min_h(rems(24.0 / theme::BASE_FONT_PX))
                        .flex_shrink_0()
                        .icon(Icon::new(IconName::Folder).size(rems(theme::UI_ICON_SIZE)))
                        .text_color(tokens.muted_foreground)
                        .accessibility_label(
                            self.cached_control_name(accessibility::control("scope-chip")),
                        )
                        .tooltip(self.cached_control_name(accessibility::control("scope-chip")))
                        .on_click(move |_, _, cx| {
                            toggle_view.update(cx, |this, cx| {
                                this.scope_popover_open = !this.scope_popover_open;
                                cx.notify();
                            });
                        }),
                )
                .into_any_element(),
            Some(label) => {
                let clear_view = view.clone();
                div()
                    .id("scope-chip")
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .flex()
                    .items_center()
                    .gap(rems(layout::SPACE_8))
                    .h(rems(22.0 / theme::BASE_FONT_PX))
                    .pl(rems(layout::SPACE_12))
                    .rounded_full()
                    .bg(tokens.muted)
                    .border_1()
                    .border_color(tokens.control_stroke)
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        toggle_view.update(cx, |this, cx| {
                            this.scope_popover_open = !this.scope_popover_open;
                            cx.notify();
                        });
                    })
                    .child(div().text_size(rems(theme::SMALL_TEXT_SIZE)).child(label))
                    .child(
                        Button::new("scope-clear")
                            .ghost()
                            .small()
                            .min_w(rems(18.0 / theme::BASE_FONT_PX))
                            .min_h(rems(18.0 / theme::BASE_FONT_PX))
                            .flex_shrink_0()
                            .icon(AssetIconName::X)
                            .accessibility_label(
                                self.cached_control_name(accessibility::control("scope-clear")),
                            )
                            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_click(move |_, window, cx| {
                                clear_view.update(cx, |this, cx| {
                                    this.clear_source_scope(window, cx);
                                });
                            }),
                    )
                    .into_any_element()
            }
        };
        div()
            .relative()
            .flex()
            .items_center()
            .flex_shrink_0()
            .child(chip)
            .when(self.scope_popover_open, |this| {
                this.child(self.render_scope_popover(tokens, view, window))
            })
    }
    fn render_scope_popover(
        &self,
        tokens: &ShellTokens,
        view: &Entity<CairnApp>,
        window: &Window,
    ) -> impl IntoElement + use<> {
        let rem_size = window.rem_size();
        let current_scope = self.query.source_scope;
        let folder_rows: Vec<(cairn_protocol::message::SourceId, String, String)> = self
            .service
            .sources
            .iter()
            .filter(|source| source.kind == cairn_protocol::status::SourceKind::Folder)
            .map(|source| {
                (
                    source.source_id,
                    crate::app::tabs::leaf_name(&source.root_path),
                    source.root_path.clone(),
                )
            })
            .collect();
        let volume_rows: Vec<(char, String, bool)> = self
            .service
            .status
            .volumes
            .iter()
            .map(|volume| {
                (
                    volume.drive_letter,
                    format!("{}:", volume.drive_letter.to_ascii_uppercase()),
                    current_scope
                        == cairn_protocol::message::SourceId::for_drive(volume.drive_letter),
                )
            })
            .collect();
        let select_view = view.clone();
        let all_view = view.clone();
        let manage_view = view.clone();
        let all_active = current_scope.is_none()
            && crate::app::tabs::parent_term_dir(&self.query.search_input.text).is_none();
        let all_label = self.cached_text("scope_all");
        let mut panel = div()
            .id("scope-popover-panel")
            .w(rems(300.0 / theme::BASE_FONT_PX))
            .flex()
            .flex_col()
            .gap(rems(layout::SPACE_4))
            .p(rems(layout::SPACE_8))
            .rounded(tokens.radius)
            .bg(tokens.background)
            .border_1()
            .border_color(tokens.control_stroke)
            .shadow_md()
            .child(
                div()
                    .id("scope-all")
                    .flex()
                    .items_center()
                    .gap(rems(layout::SPACE_8))
                    .h(rems(layout::CONTROL_HEIGHT))
                    .px(rems(layout::SPACE_12))
                    .rounded(tokens.radius)
                    .cursor_pointer()
                    .on_click(move |_, window, cx| {
                        all_view.update(cx, |this, cx| {
                            this.close_scope_popover();
                            this.apply_source_scope(None, window, cx);
                        });
                    })
                    .child(
                        Icon::new(IconName::LayoutDashboard)
                            .size(rems(theme::UI_ICON_SIZE))
                            .text_color(tokens.muted_foreground),
                    )
                    .role(Role::Button)
                    .aria_label(all_label.clone())
                    .when(all_active, |this| this.bg(tokens.row_hover))
                    .child(div().child(all_label)),
            );
        for (source_id, leaf, root_path) in folder_rows {
            let active = current_scope == Some(source_id);
            let row_view = select_view.clone();
            panel = panel.child(
                div()
                    .id(element_id("scope-folder", &source_id.0.to_string()))
                    .flex()
                    .items_center()
                    .gap(rems(layout::SPACE_8))
                    .h(rems(layout::CONTROL_HEIGHT))
                    .px(rems(layout::SPACE_12))
                    .rounded(tokens.radius)
                    .cursor_pointer()
                    .when(active, |this| this.bg(tokens.row_hover))
                    .on_click(move |_, _window, cx| {
                        row_view.update(cx, |this, cx| {
                            this.close_scope_popover();
                            this.select_folder_source(source_id, cx);
                        });
                    })
                    .child(
                        Icon::new(IconName::Folder)
                            .size(rems(theme::UI_ICON_SIZE))
                            .text_color(tokens.muted_foreground),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().child(leaf))
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(rems(theme::SMALL_TEXT_SIZE))
                                    .text_color(tokens.muted_foreground)
                                    .child(root_path),
                            ),
                    ),
            );
        }
        panel = panel.child(div().h(HAIRLINE).bg(tokens.border)).child(
            div()
                .px(rems(layout::SPACE_12))
                .pt(rems(layout::SPACE_8))
                .text_size(rems(theme::SMALL_TEXT_SIZE))
                .text_color(tokens.muted_foreground)
                .child(self.cached_text("scope_volumes")),
        );
        for (drive, label, active) in volume_rows {
            let row_view = select_view.clone();
            panel = panel.child(
                div()
                    .id(element_id("scope-volume", &drive.to_string()))
                    .flex()
                    .items_center()
                    .gap(rems(layout::SPACE_8))
                    .h(rems(layout::CONTROL_HEIGHT))
                    .px(rems(layout::SPACE_12))
                    .rounded(tokens.radius)
                    .cursor_pointer()
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .when(active, |this| this.bg(tokens.row_hover))
                    .on_click(move |_, window, cx| {
                        row_view.update(cx, |this, cx| {
                            this.close_scope_popover();
                            this.apply_source_scope(
                                cairn_protocol::message::SourceId::for_drive(drive),
                                window,
                                cx,
                            );
                        });
                    })
                    .child(
                        Icon::new(IconName::HardDrive)
                            .size(rems(theme::UI_ICON_SIZE))
                            .text_color(tokens.muted_foreground),
                    )
                    .child(div().child(label)),
            );
        }
        panel = panel.child(
            div()
                .id("scope-manage")
                .flex()
                .items_center()
                .gap(rems(layout::SPACE_8))
                .h(rems(layout::CONTROL_HEIGHT))
                .px(rems(layout::SPACE_12))
                .rounded(tokens.radius)
                .cursor_pointer()
                .role(Role::Button)
                .aria_label(self.cached_text("scope_manage").to_string())
                .on_click(move |_, window, cx| {
                    manage_view.update(cx, |this, cx| {
                        this.close_scope_popover();
                        this.open_or_focus_settings(
                            crate::app::tabs::SettingsSection::Sources,
                            window,
                            cx,
                        );
                    });
                })
                .child(
                    Icon::new(AssetIconName::FolderCog)
                        .size(rems(theme::UI_ICON_SIZE))
                        .text_color(tokens.muted_foreground),
                )
                .child(div().child(self.cached_text("scope_manage"))),
        );
        deferred(
            anchored()
                .anchor(Anchor::TopLeft)
                .snap_to_window_with_margin(rem_size * layout::SPACE_8)
                .child(
                    div()
                        .id("scope-popover-anchor")
                        .occlude()
                        .mt(rems(layout::SPACE_8))
                        .child(panel),
                ),
        )
    }
}

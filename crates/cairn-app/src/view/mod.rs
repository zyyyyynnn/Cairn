// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! The main window's shell: title bar, locations sidebar, search band,
//! result table and status line.
//!
//! This module owns *layout and presentation* only. Every interaction hands the request to an owner
//! method on [`CairnApp`] (in [`crate::app`]), which is the same method the keymap reaches, so a
//! dropdown item, a table heading, a sidebar row and a keystroke cannot drift apart.
//!
//! Controls (`Button`, `PopupMenu`, `Spinner`) come from GPUI Component where the component fits
//! the task, owning their interaction states and keyboard model. The query box lives in
//! [`crate::search::bar_view`] because the platform IME drives it through
//! `impl EntityInputHandler for CairnApp`; the result band is drawn in
//! [`crate::table`].
//!
//! ## Design notes
//! - `MenuEntry` is resolved before the menu is built, so the builder closure never borrows the view it renders for and a menu cannot show a checkmark for a flag that changed after it opened.
//! - `MenuEntry.hint` names the Action whose key binding draws the row's hint while `command` owns the click: `ClearQuery` advertises Escape, but clicking must clear immediately instead of running the dismissal cascade.
//! - `build_menu` dispatches Action rows into `action_context`, the query box's focus region inside the window context: the command reaches the same handlers as a keystroke, and dismissing the menu returns focus to the box.

use crate::app::{CairnApp, element_id, layout};
use crate::search::query_orchestration::ViewportMetrics;
use crate::shell::accessibility;
use crate::shell::commands::{self, NewSearchTab, OpenSettingsTab, ToggleSidebar, WINDOW_CONTEXT};
use crate::shell::theme::{self, ShellTokens};
use gpui_kit::assets::IconName as AssetIconName;
use gpui_kit::base::Disableable;
use gpui_kit::base::motion::transition_with_status;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{
    Icon, IconName, InteractiveElementExt as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::gpui::prelude::FluentBuilder as _;
use gpui_kit::gpui::*;
use std::ops::Range;
use std::time::Instant;

pub(crate) mod menu;
mod window_controls;

pub(crate) use menu::announce_shortcut;

use window_controls::{WindowControl, render_window_control};

fn content_panel(tokens: &ShellTokens, child: impl IntoElement, cover: Option<AnyElement>) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .relative()
        .mx(rems(layout::SPACE_4))
        .mb(rems(layout::SPACE_4))
        .bg(tokens.muted)
        .rounded(tokens.radius)
        .overflow_hidden()
        .child(child)
        .when_some(cover, ParentElement::child)
        .child(rounded_panel_corners(tokens.radius, tokens.chrome))
}

fn rounded_panel_corners(radius: Pixels, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let r = f32::from(radius);
            if r <= 0.0 {
                return;
            }
            let k = r * 0.552_284_8;
            let left = f32::from(bounds.origin.x);
            let top = f32::from(bounds.origin.y);
            let right = left + f32::from(bounds.size.width);
            let bottom = top + f32::from(bounds.size.height);
            let at = |x: f32, y: f32| point(px(x), px(y));

            let mut path = PathBuilder::fill();
            path.move_to(at(left + r, top));
            path.cubic_bezier_to(
                at(left, top + r),
                at(left + r - k, top),
                at(left, top + r - k),
            );
            path.line_to(at(left, top));
            path.close();

            path.move_to(at(right - r, top));
            path.cubic_bezier_to(
                at(right, top + r),
                at(right - r + k, top),
                at(right, top + r - k),
            );
            path.line_to(at(right, top));
            path.close();

            path.move_to(at(right, bottom - r));
            path.cubic_bezier_to(
                at(right - r, bottom),
                at(right, bottom - r + k),
                at(right - r + k, bottom),
            );
            path.line_to(at(right, bottom));
            path.close();

            path.move_to(at(left, bottom - r));
            path.cubic_bezier_to(
                at(left + r, bottom),
                at(left, bottom - r + k),
                at(left + r - k, bottom),
            );
            path.line_to(at(left, bottom));
            path.close();

            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .absolute()
    .inset_0()
}

struct QueryBand {
    is_query_focused: bool,
    search_focus: FocusHandle,
    view: Entity<CairnApp>,
}

struct TableBand {
    visible: Range<usize>,
    row_height: Pixels,
    results_hold_focus: bool,
}

impl Render for CairnApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let _perf = crate::shell::perf::scope("render");
        let modal_open = window.has_active_dialog(cx) || window.has_active_sheet(cx);
        let modal_just_closed = self.modal_overlay_open && !modal_open;
        self.modal_overlay_open = modal_open;
        if modal_just_closed {
            cx.defer_in(window, |this, _window, cx| {
                this.maybe_schedule_live_refresh(cx);
            });
        }
        let tokens = ShellTokens::current(cx);
        let row_height = layout::row_height(window);
        let toast = self
            .toast
            .content()
            .cloned()
            .map(|toast| self.render_toast(toast, &tokens, window, cx));
        let root_focus = self.root_focus.clone();
        let search_focus = self.query.search_focus.clone();
        let is_query_focused = search_focus.is_focused(window);
        self.query.search_input.is_focused = is_query_focused;
        let results_hold_focus = self.results.results_focus.contains_focused(window, cx)
            && cairn_ui::focus::keyboard_navigation(cx);
        let view = cx.entity();

        let drag_paint_view = view.clone();

        let visible = self.measure_vertical_viewport(ViewportMetrics::for_window(window));
        let has_rows = self.results.table.total_rows() > 0;
        if crate::shell::perf::enabled() && self.first_rows_frame.record(has_rows) {
            crate::shell::perf::mark("rows first frame");
        }
        if self.needs_visible_rows_page(visible.clone()) {
            cx.defer_in(window, |this, window, cx| {
                this.ensure_visible_rows_loaded(layout::row_height(window), cx);
            });
        }

        let target_sidebar_width = if self.sidebar_collapsed {
            0.0
        } else {
            f32::from(window.rem_size() * layout::SIDEBAR_WIDTH)
        };
        let sidebar_motion = transition_with_status(
            "cairn-sidebar-width",
            target_sidebar_width,
            cairn_ui::motion::flow_enter(cairn_ui::motion::SIDEBAR),
            window,
            cx,
        );

        let title_bar = self.render_title_bar(view.clone(), window, &tokens, cx);
        let sidebar = self.render_sidebar(&tokens, sidebar_motion.value, window, cx);
        let content = self.render_content_column(
            &tokens,
            QueryBand {
                is_query_focused,
                search_focus,
                view,
            },
            TableBand {
                visible,
                row_height,
                results_hold_focus,
            },
            window,
            cx,
        );
        let status_line = self.render_status_line(&tokens, window, cx);

        accessibility::surface("cairn-window")
            .key_context(WINDOW_CONTEXT)
            .track_focus(&root_focus)
            .on_action(cx.listener(Self::select_previous_row))
            .on_action(cx.listener(Self::select_next_row))
            .on_action(cx.listener(Self::open_selected))
            .on_action(cx.listener(Self::reveal_selected_location))
            .on_action(cx.listener(Self::copy_full_paths))
            .on_action(cx.listener(Self::copy_file_names))
            .on_action(cx.listener(Self::copy_text_or_paths))
            .on_action(cx.listener(Self::paste_query_text))
            .on_action(cx.listener(Self::undo_query_text))
            .on_action(cx.listener(Self::redo_query_text))
            .on_action(cx.listener(Self::cut_query_text))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::escape_query))
            .on_action(cx.listener(Self::new_search_tab_action))
            .on_action(cx.listener(Self::close_current_tab_action))
            .on_action(cx.listener(Self::next_tab_action))
            .on_action(cx.listener(Self::previous_tab_action))
            .on_action(cx.listener(Self::open_settings_tab_action))
            .on_action(cx.listener(Self::focus_search_box))
            .on_action(cx.listener(Self::toggle_case_sensitive))
            .on_action(cx.listener(Self::toggle_whole_word))
            .on_action(cx.listener(Self::toggle_match_path))
            .on_action(cx.listener(Self::toggle_regex))
            .on_action(cx.listener(Self::cycle_filter))
            .on_action(cx.listener(Self::show_properties))
            .on_action(cx.listener(Self::restore_all_action))
            .on_action(cx.listener(|this, _: &commands::NavigateBack, window, cx| {
                this.go_back(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &commands::NavigateForward, window, cx| {
                    this.go_forward(window, cx);
                }),
            )
            .on_action(cx.listener(Self::delete_selected))
            .on_action(cx.listener(Self::rename_selected))
            .on_action(cx.listener(Self::restore_selected))
            .on_action(cx.listener(Self::toggle_sidebar_action))
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .on_action(cx.listener(Self::reset_zoom))
            .on_action(cx.listener(Self::sort_by_action::<commands::SortByName>))
            .on_action(cx.listener(Self::sort_by_action::<commands::SortByLocation>))
            .on_action(cx.listener(Self::sort_by_action::<commands::SortBySize>))
            .on_action(cx.listener(Self::sort_by_action::<commands::SortByDateModified>))
            .on_action(cx.listener(Self::sort_by_action::<commands::SortByDateCreated>))
            .on_action(cx.listener(Self::sort_by_action::<commands::SortByExtension>))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.restore_result_tooltips(cx);
                    if cairn_ui::focus::keyboard_navigation(cx) {
                        cairn_ui::focus::set_keyboard_navigation(false, cx);
                        cx.notify();
                    }
                }),
            )
            .flex()
            .flex_col()
            .relative()
            .size_full()
            .bg(tokens.background)
            .text_color(tokens.foreground)
            .child(title_bar)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(sidebar)
                    .child(content),
            )
            .child(status_line)
            .when_some(toast, ParentElement::child)
            .when(self.results.column_drag.is_some(), |this| {
                let view = drag_paint_view.clone();
                this.child(
                    canvas(
                        |_, _, _| {},
                        move |_bounds, _, window, _cx| {
                            let move_view = view.clone();
                            window.on_mouse_event(
                                move |event: &MouseMoveEvent, phase, _window, cx| {
                                    if phase == DispatchPhase::Capture {
                                        return;
                                    }
                                    move_view.update(cx, |this, cx| {
                                        let Some(drag) = this.results.column_drag else {
                                            return;
                                        };
                                        let table_width = f32::from(
                                            this.results.table_scroll.bounds().size.width,
                                        );
                                        if table_width <= 0.0 {
                                            return;
                                        }
                                        let delta_px = f32::from(event.position.x - drag.start_x);
                                        let delta = delta_px * drag.widths.total() / table_width;
                                        this.resize_columns_to(
                                            drag.boundary,
                                            drag.widths,
                                            delta,
                                            cx,
                                        );
                                    });
                                },
                            );

                            let up_view = view.clone();
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, _window, cx| {
                                if phase == DispatchPhase::Capture {
                                    return;
                                }
                                up_view.update(cx, |this, cx| {
                                    if this.results.column_drag.take().is_some() {
                                        this.finish_column_resize(cx);
                                        this.maybe_schedule_live_refresh(cx);
                                        cx.notify();
                                    }
                                });
                            });
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .when(self.query.text_selection_anchor.is_some(), |this| {
                let view = drag_paint_view;
                this.child(
                    canvas(
                        |_, _, _| {},
                        move |_bounds, _, window, _cx| {
                            let move_view = view.clone();
                            window.on_mouse_event(
                                move |event: &MouseMoveEvent, phase, window, cx| {
                                    if phase == DispatchPhase::Capture {
                                        return;
                                    }
                                    move_view.update(cx, |this, cx| {
                                        let Some(anchor) = this.query.text_selection_anchor else {
                                            return;
                                        };
                                        let current_idx =
                                            this.query_byte_index_for_point(event.position, window);
                                        let sel = anchor..current_idx;
                                        if this.query.search_input.selection != sel {
                                            this.query.search_input.selection = sel;
                                            cx.notify();
                                        }
                                    });
                                },
                            );

                            let up_view = view.clone();
                            window.on_mouse_event(
                                move |event: &MouseUpEvent, phase, _window, cx| {
                                    if phase == DispatchPhase::Capture {
                                        return;
                                    }
                                    if event.button == MouseButton::Left {
                                        up_view.update(cx, |this, cx| {
                                            if this.query.text_selection_anchor.take().is_some() {
                                                cx.notify();
                                            }
                                        });
                                    }
                                },
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
    }
}

impl CairnApp {
    fn render_tab_strip(
        &self,
        view: &Entity<CairnApp>,
        tokens: &ShellTokens,
    ) -> impl IntoElement + use<> {
        let add_view = view.clone();
        let add_label = self.cached_control_name(accessibility::control("tab-add"));
        h_flex()
            .items_center()
            .h_full()
            .gap(rems(layout::SPACE_4))
            .pl(rems(layout::MENU_LEAD))
            .children(
                self.tab_strip_items()
                    .into_iter()
                    .map(|item| self.render_tab_item(&item, view, tokens)),
            )
            .child(
                Button::new("tab-add")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::Plus).size(rems(theme::UI_ICON_SIZE)))
                    .accessibility_label(add_label.clone())
                    .tooltip_with_action(add_label, &NewSearchTab, Some(WINDOW_CONTEXT))
                    .on_click(move |_, window, cx| {
                        add_view.update(cx, |this, cx| {
                            this.new_search_tab(window, cx);
                        });
                    }),
            )
    }

    fn render_tab_item(
        &self,
        item: &crate::app::tabs::TabStripItem,
        view: &Entity<CairnApp>,
        tokens: &ShellTokens,
    ) -> impl IntoElement + use<> {
        let activate_view = view.clone();
        let close_view = view.clone();
        let hover_view = view.clone();
        let middle_view = view.clone();
        let index = item.index;
        let show_close = item.is_active || self.tab_hover == Some(index);
        let ink = if item.is_active {
            tokens.foreground
        } else {
            tokens.muted_foreground
        };
        div()
            .id(element_id("tab", &index.to_string()))
            .role(Role::Button)
            .aria_label(item.title.clone())
            .relative()
            .flex()
            .items_center()
            .gap(rems(layout::SPACE_4))
            .h(rems(layout::CONTROL_HEIGHT))
            .px(rems(layout::SPACE_4))
            .max_w(rems(180.0 / theme::BASE_FONT_PX))
            .rounded(tokens.radius)
            .text_color(ink)
            .cursor_pointer()
            .when(item.is_active, |this| this.bg(tokens.background))
            .on_hover(move |hovered, _window, cx| {
                let hover_view = hover_view.clone();
                hover_view.update(cx, |this, cx| {
                    this.tab_hover = if *hovered {
                        Some(index)
                    } else if this.tab_hover == Some(index) {
                        None
                    } else {
                        this.tab_hover
                    };
                    cx.notify();
                });
            })
            .on_mouse_down(MouseButton::Middle, move |_, window, cx| {
                middle_view.update(cx, |this, cx| {
                    this.close_tab_at(index, window, cx);
                });
            })
            .on_click(move |_, window, cx| {
                activate_view.update(cx, |this, cx| {
                    this.activate_tab(index, window, cx);
                });
            })
            .child(
                Icon::new(if item.is_settings {
                    IconName::Settings
                } else {
                    IconName::Search
                })
                .size(rems(12.0 / theme::BASE_FONT_PX))
                .flex_shrink_0(),
            )
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(item.title.clone()),
            )
            .when(item.dirty, |this| {
                this.child(
                    div()
                        .size(rems(6.0 / theme::BASE_FONT_PX))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(tokens.muted_foreground),
                )
            })
            .when(show_close, |this| {
                this.child(
                    Button::new(element_id("tab-close", &index.to_string()))
                        .ghost()
                        .small()
                        .min_w(rems(20.0 / theme::BASE_FONT_PX))
                        .min_h(rems(20.0 / theme::BASE_FONT_PX))
                        .flex_shrink_0()
                        .icon(AssetIconName::X)
                        .accessibility_label(self.cached_text("tab_close"))
                        .text_color(tokens.muted_foreground)
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(move |_, window, cx| {
                            close_view.update(cx, |this, cx| {
                                this.close_tab_at(index, window, cx);
                            });
                        }),
                )
            })
    }
    fn render_title_bar(
        &self,
        view: Entity<CairnApp>,
        window: &mut Window,
        tokens: &ShellTokens,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let toggle_view = view.clone();
        let back_view = view.clone();
        let forward_view = view.clone();
        let close_view = view.clone();
        let gear_view = view.clone();
        let can_back = self.can_go_back();
        let can_forward = self.can_go_forward();
        let is_collapsed = self.sidebar_collapsed;
        let is_maximized = window.is_maximized();
        let minimize_focus = window
            .use_keyed_state("window-minimize-focus", cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let maximize_focus = window
            .use_keyed_state("window-maximize-focus", cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let close_focus = window
            .use_keyed_state("window-close-focus", cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let minimize_control = accessibility::control("window-minimize");
        let minimize_label = self.cached_control_name(minimize_control);
        let maximize_control = accessibility::control("window-maximize");
        let maximize_label =
            self.cached_control_name_at(maximize_control, usize::from(is_maximized));
        let close_control = accessibility::control("window-close");
        let close_label = self.cached_control_name(close_control);

        div()
            .id("cairn-title-bar")
            .flex()
            .flex_row()
            .items_center()
            .h(layout::TITLE_BAR_HEIGHT)
            .border_b_1()
            .border_color(tokens.border)
            .bg(tokens.chrome)
            .child(
                h_flex()
                    .items_center()
                    .h_full()
                    .gap(rems(layout::SPACE_12))
                    .pl(rems(layout::CONTENT_INSET))
                    .pr(rems(layout::INNER_SPACING))
                    .w(rems(layout::SIDEBAR_WIDTH))
                    .flex_shrink_0()
                    .justify_between()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(rems(layout::INNER_SPACING))
                            .child(cairn_ui::brand::title_bar_mark(tokens.foreground))
                            .child(
                                div()
                                    .text_size(rems(theme::BRAND_TITLE_SIZE))
                                    .line_height(relative(theme::SERIF_LINE_HEIGHT))
                                    .font(theme::serif_font(FontWeight::SEMIBOLD))
                                    .text_color(tokens.foreground)
                                    .child(self.cached_text("app_title")),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(rems(layout::SPACE_4))
                            .child(
                                Button::new("nav-back")
                                    .ghost()
                                    .small()
                                    .icon(
                                        Icon::new(IconName::ArrowLeft)
                                            .size(rems(theme::UI_ICON_SIZE)),
                                    )
                                    .disabled(!can_back)
                                    .accessibility_label(
                                        self.cached_control_name(accessibility::control(
                                            "nav-back",
                                        )),
                                    )
                                    .on_click(move |_, window, cx| {
                                        back_view.update(cx, |this, cx| this.go_back(window, cx));
                                    }),
                            )
                            .child(
                                Button::new("nav-forward")
                                    .ghost()
                                    .small()
                                    .icon(
                                        Icon::new(IconName::ArrowRight)
                                            .size(rems(theme::UI_ICON_SIZE)),
                                    )
                                    .disabled(!can_forward)
                                    .accessibility_label(
                                        self.cached_control_name(accessibility::control(
                                            "nav-forward",
                                        )),
                                    )
                                    .on_click(move |_, window, cx| {
                                        forward_view
                                            .update(cx, |this, cx| this.go_forward(window, cx));
                                    }),
                            )
                            .child(
                                Button::new("sidebar-toggle")
                                    .ghost()
                                    .small()
                                    .icon(
                                        Icon::new(if is_collapsed {
                                            IconName::PanelLeftOpen
                                        } else {
                                            IconName::PanelLeftClose
                                        })
                                        .size(rems(theme::UI_ICON_SIZE)),
                                    )
                                    .accessibility_label(self.cached_control_name(
                                        accessibility::control("sidebar-toggle"),
                                    ))
                                    .tooltip_with_action(
                                        self.cached_control_name(accessibility::control(
                                            "sidebar-toggle",
                                        )),
                                        &ToggleSidebar,
                                        Some(WINDOW_CONTEXT),
                                    )
                                    .on_click(move |_, window, cx| {
                                        toggle_view
                                            .update(cx, |this, cx| this.toggle_sidebar(window, cx));
                                    }),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .child(self.render_tab_strip(&view, tokens))
                    .child(
                        div()
                            .id("title-bar-drag")
                            .flex_1()
                            .h_full()
                            .window_control_area(WindowControlArea::Drag)
                            .on_double_click(|_, window, _| window.zoom_window()),
                    ),
            )
            .child(
                h_flex()
                    .id("window-controls")
                    .items_center()
                    .flex_shrink_0()
                    .h_full()
                    .child(
                        Button::new("settings-gear")
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::Settings).size(rems(theme::UI_ICON_SIZE)))
                            .accessibility_label(
                                self.cached_control_name(accessibility::control("settings-gear")),
                            )
                            .tooltip_with_action(
                                self.cached_control_name(accessibility::control("settings-gear")),
                                &OpenSettingsTab,
                                Some(WINDOW_CONTEXT),
                            )
                            .text_color(if self.is_settings_active() {
                                tokens.foreground
                            } else {
                                tokens.muted_foreground
                            })
                            .when(self.is_settings_active(), |this| this.bg(tokens.row_hover))
                            .on_click(move |_, window, cx| {
                                gear_view.update(cx, |this, cx| {
                                    this.open_or_focus_settings(
                                        crate::app::tabs::SettingsSection::General,
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    )
                    .child(render_window_control(
                        WindowControl {
                            control: minimize_control,
                            label: minimize_label,
                            icon: IconName::WindowMinimize,
                            area: WindowControlArea::Min,
                            focus: &minimize_focus,
                        },
                        window,
                        cx,
                        tokens,
                        |window, _| window.minimize_window(),
                    ))
                    .child(render_window_control(
                        WindowControl {
                            control: maximize_control,
                            label: maximize_label,
                            icon: if is_maximized {
                                IconName::WindowRestore
                            } else {
                                IconName::WindowMaximize
                            },
                            area: WindowControlArea::Max,
                            focus: &maximize_focus,
                        },
                        window,
                        cx,
                        tokens,
                        |window, _| window.zoom_window(),
                    ))
                    .child(render_window_control(
                        WindowControl {
                            control: close_control,
                            label: close_label,
                            icon: IconName::WindowClose,
                            area: WindowControlArea::Close,
                            focus: &close_focus,
                        },
                        window,
                        cx,
                        tokens,
                        move |_, cx| {
                            close_view.update(cx, |this, cx| {
                                this.request_window_close(cx);
                            });
                        },
                    )),
            )
    }

    pub(crate) fn schedule_resize_settle(&mut self, epoch: u64, cx: &mut Context<'_, Self>) {
        self.resize_settle_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let wait = this
                    .update(cx, |this, cx| {
                        if this.window_resize.active_epoch() != Some(epoch) {
                            return None;
                        }
                        let now = Instant::now();
                        if this.window_resize.is_quiet(now) || this.window_resize.past_max_wait(now)
                        {
                            if this.window_resize.settle(epoch, cx.reduce_motion()) {
                                cx.notify();
                                if this.window_resize.fading_epoch() == Some(epoch) {
                                    this.schedule_dissolve_cleanup(cx, epoch, |this, epoch| {
                                        this.window_resize.clear_fade(epoch)
                                    });
                                }
                            }
                            return None;
                        }
                        this.window_resize.settle_remaining(now)
                    })
                    .ok()
                    .flatten();
                let Some(wait) = wait else {
                    break;
                };
                cx.background_executor().timer(wait).await;
            }
        }));
    }
    fn render_window_resize_cover(&self, tokens: &ShellTokens) -> Option<AnyElement> {
        let epoch = self.window_resize.fading_epoch();
        if self.window_resize.is_covered() {
            return Some(
                div()
                    .id("panel-resize-overlay")
                    .absolute()
                    .inset_0()
                    .bg(tokens.muted)
                    .into_any_element(),
            );
        }
        let epoch = epoch?;
        Some(
            div()
                .id("panel-resize-overlay")
                .absolute()
                .inset_0()
                .bg(tokens.muted)
                .with_animation(
                    format!("panel-resize-{epoch}"),
                    cairn_ui::motion::mask_dissolve_animation(),
                    |element, delta| element.opacity(1.0 - delta),
                )
                .into_any_element(),
        )
    }

    fn render_content_column(
        &mut self,
        tokens: &ShellTokens,
        band: QueryBand,
        table_band: TableBand,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let resize_cover = self.render_window_resize_cover(tokens);
        let QueryBand {
            is_query_focused,
            search_focus,
            view,
        } = band;
        let query = self.render_search_band(
            tokens,
            is_query_focused,
            search_focus,
            view.clone(),
            window,
            cx,
        );
        let results = self.render_results(
            tokens,
            table_band.visible,
            table_band.row_height,
            table_band.results_hold_focus,
            window,
            cx,
        );
        let results_surface = content_panel(tokens, results, resize_cover);
        let column = v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(tokens.chrome)
            .child(query)
            .child(results_surface);

        column.into_any_element()
    }
}

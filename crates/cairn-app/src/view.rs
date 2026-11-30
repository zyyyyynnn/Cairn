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
//! `impl EntityInputHandler for CairnApp` (SPEC SM-3); the result band is drawn in
//! [`crate::table`].

use crate::app::{CairnApp, element_id, layout};
use crate::shell::accessibility::{self, ControlElement, KeyControl};
use crate::shell::assets::RADIO_DOT_ICON_PATH;
use crate::shell::command_groups::{GroupCommand, MenuGroup, menu_groups};
use crate::shell::commands::{self, ToggleSidebar, WINDOW_CONTEXT, WINDOW_CONTROL_CONTEXT};
use crate::shell::theme::{self, ShellTokens};
use crate::shell::window_resize::{SETTLE_POLL, WindowResizeTracker};
use gpui_kit::assets::IconName as AssetIconName;
use gpui_kit::base::Disableable;
use gpui_kit::base::motion::transition_with_status;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    Icon, IconName, InteractiveElementExt as _, Side, Sizable as _, h_flex, v_flex,
};
use gpui_kit::gpui::prelude::FluentBuilder as _;
use gpui_kit::gpui::*;
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

struct WindowControl<'a> {
    control: &'static KeyControl,
    label: SharedString,
    icon: IconName,
    area: WindowControlArea,
    focus: &'a FocusHandle,
}

fn render_window_control(
    control: WindowControl<'_>,
    window: &Window,
    cx: &App,
    tokens: &ShellTokens,
    on_click: impl Fn(&mut Window) + 'static,
) -> ControlElement {
    let WindowControl {
        control,
        label,
        icon,
        area,
        focus,
    } = control;
    let is_close = matches!(area, WindowControlArea::Close);
    // The caption is a div with a window-control hit target, so Enter/Space run the action here;
    // `WINDOW_CONTROL_CONTEXT` binds those keys to `NoAction` to keep the window's open-result
    // command from also firing.
    let action: std::rc::Rc<dyn Fn(&mut Window)> = std::rc::Rc::new(on_click);
    let click_action = action.clone();
    let key_action = action;
    accessibility::element(control)
        .aria_label(label)
        .tab_stop(true)
        .track_focus(focus)
        .key_context(WINDOW_CONTROL_CONTEXT)
        .window_control_area(area)
        .flex()
        .w(cairn_ui::focus::CAPTION_WIDTH)
        .h_full()
        .justify_center()
        .content_center()
        .items_center()
        .text_color(tokens.foreground)
        .when(is_close, |this| {
            this.hover(|style| style.bg(tokens.danger).text_color(tokens.danger_foreground))
                .active(|style| style.bg(tokens.danger))
        })
        .when(!is_close, |this| {
            this.hover(|style| style.bg(tokens.row_hover))
                .active(|style| style.bg(tokens.row_hover))
        })
        .on_click(move |_, window, _| click_action(window))
        .on_key_down(move |event, window, _| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                key_action(window);
            }
        })
        .child(cairn_ui::focus::caption_glyph(
            icon,
            theme::UI_ICON_SIZE,
            focus,
            tokens.foreground,
            cairn_ui::focus::keyboard_navigation(cx),
            window,
            cx,
        ))
}

static FIRST_ROWS_FRAME: AtomicBool = AtomicBool::new(false);

pub type MenuSelectHandler = Rc<dyn Fn(&mut CairnApp, &mut Window, &mut Context<'_, CairnApp>)>;

/// One row of a command-group menu, already resolved to what this frame shows.
///
/// Labels, checkmarks and availability are read out of the window *before* the menu is built, so the
/// builder closure never borrows the view it renders for, and a menu cannot show a checkmark for a
/// flag that changed after it opened.
pub struct MenuEntry {
    pub label: SharedString,
    pub checked: bool,
    /// `true` when the active state represents a mutually exclusive 1-of-N choice, so the gutter
    /// renders a radio dot instead of a checkmark.
    pub radio: bool,
    pub disabled: bool,
    /// The Action this row dispatches, when the keymap already owns the row's click behaviour.
    pub action: Option<Box<dyn Action>>,
    /// The command to run when there is no Action of its own, i.e. every choice in a family.
    pub command: Option<GroupCommand>,
    /// Runtime click handler for dynamically generated submenu rows (for example indexed sources).
    pub on_select: Option<MenuSelectHandler>,
    /// The Action whose key binding draws this row's hint while `command` owns the click.
    ///
    /// A menu row whose key is a broader gesture than the command names it here instead of
    /// dispatching it: `ClearQuery` advertises Escape, but clicking must clear now rather than run
    /// the dismissal cascade and stop at an open menu or toast.
    pub hint: Option<Box<dyn Action>>,
    /// The nested menu a submenu row opens. The entity is built with the bar's menu.
    pub submenu: Option<Entity<PopupMenu>>,
    /// Trailing status or action icon on the row (`Loading` while busy, `Download` when ready).
    pub trailing: MenuTrailing,
    /// `true` on the first row of a section after the first, where one separator belongs.
    pub separates: bool,
}

/// Trailing indicator shown on the right edge of a menu row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuTrailing {
    #[default]
    None,
    Loading,
    Download,
}

/// Builds one group's menu. Rows that carry an Action dispatch it into `action_context`, the query
/// box's focus region: it sits inside the window key context, so the command reaches the same
/// handlers as a keystroke, and dismissing the menu returns focus to the box the user types in.
pub fn build_menu(
    menu: PopupMenu,
    entries: &[MenuEntry],
    action_context: FocusHandle,
    view: Entity<CairnApp>,
) -> PopupMenu {
    let mut menu = menu.action_context(action_context).check_side(Side::Left);
    for (ix, entry) in entries.iter().enumerate() {
        if entry.separates && ix > 0 {
            menu = menu.separator();
        }
        let label = entry.label.clone();
        menu = if entry.trailing != MenuTrailing::None {
            let row_label = label.clone();
            let entity = view.clone();
            let trailing = entry.trailing;
            let command = entry.command.expect("a trailing row owns a command");
            menu.item(
                PopupMenuItem::element(move |_, _| {
                    let indicator = match trailing {
                        MenuTrailing::Loading => Spinner::new()
                            .icon(IconName::LoaderCircle)
                            .xsmall()
                            .into_any_element(),
                        MenuTrailing::Download => Icon::new(AssetIconName::Download)
                            .xsmall()
                            .into_any_element(),
                        MenuTrailing::None => unreachable!(),
                    };
                    h_flex()
                        .w_full()
                        .flex_1()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(row_label.clone())
                        .child(indicator)
                })
                .disabled(entry.disabled)
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| this.run_group_command(command, window, cx));
                }),
            )
        } else if let Some(submenu) = entry.submenu.clone() {
            menu.item(PopupMenuItem::submenu(label, submenu).disabled(entry.disabled))
        } else if let Some(on_select) = entry.on_select.clone() {
            let entity = view.clone();
            let mut item = PopupMenuItem::new(label)
                .checked(entry.checked)
                .disabled(entry.disabled);
            if entry.radio && entry.checked {
                item = item.icon(Icon::default().path(RADIO_DOT_ICON_PATH));
            }
            menu.item(item.on_click(move |_, window, cx| {
                entity.update(cx, |this, cx| on_select(this, window, cx));
            }))
        } else {
            match (&entry.action, entry.command) {
                (Some(action), _) => {
                    if entry.radio && entry.checked {
                        menu.item(
                            PopupMenuItem::new(label)
                                .checked(true)
                                .icon(Icon::default().path(RADIO_DOT_ICON_PATH))
                                .action(action.boxed_clone()),
                        )
                    } else {
                        menu.menu_with_check(label, entry.checked, action.boxed_clone())
                    }
                }
                (None, Some(command)) => {
                    let entity = view.clone();
                    let mut item = PopupMenuItem::new(label)
                        .checked(entry.checked)
                        .disabled(entry.disabled);
                    if entry.radio && entry.checked {
                        item = item.icon(Icon::default().path(RADIO_DOT_ICON_PATH));
                    }
                    if let Some(hint) = entry.hint.as_ref() {
                        // `PopupMenuItem` runs the click handler instead of the action, so the
                        // action only contributes the binding that draws the hint.
                        item = item.action(hint.boxed_clone());
                    }
                    menu.item(item.on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| this.run_group_command(command, window, cx));
                    }))
                }
                (None, None) => menu.label(label),
            }
        };
    }
    menu
}

pub(crate) fn announce_shortcut(element: ControlElement, control: &KeyControl) -> ControlElement {
    let shortcuts = accessibility::shortcuts_for(control.element);
    if shortcuts.is_empty() {
        return element;
    }
    element.aria_keyshortcuts(shortcuts.join(", "))
}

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
        .when_some(cover, gpui_kit::ParentElement::child)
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
            // Control offset that turns a cubic segment into a quarter circle.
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

        let measured_viewport = f32::from(self.results.rows_scroll.bounds().size.height);
        self.results.table.viewport_height = if measured_viewport > 0.0 {
            measured_viewport
        } else {
            f32::from(layout::viewport_height(window))
        };
        let row_height_f = f32::from(row_height);
        let max_scroll = self.results.table.max_scroll_top(row_height_f);
        let current_scroll = self.scrolled_pixels();
        let clamped = current_scroll.clamp(0.0, max_scroll);
        if (current_scroll - clamped).abs() > f32::EPSILON {
            let cur_x = self.results.rows_scroll.offset().x;
            self.results
                .rows_scroll
                .set_offset(Point::new(cur_x, px(-clamped)));
        }
        if (self.results.table.scroll_top - clamped).abs() > 0.5 {
            self.results.snippet_preview = None;
        }
        self.results.table.scroll_top = clamped;
        let visible = self.visible_rows(row_height);
        if crate::shell::perf::enabled()
            && self.results.table.total_rows() > 0
            && !FIRST_ROWS_FRAME.swap(true, Ordering::Relaxed)
        {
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
            f32::from(theme::rem(window) * layout::SIDEBAR_WIDTH)
        };
        let sidebar_motion = transition_with_status(
            "cairn-sidebar-width",
            target_sidebar_width,
            crate::motion::sidebar(),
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
            .on_action(cx.listener(Self::focus_search_box))
            .on_action(cx.listener(Self::toggle_case_sensitive))
            .on_action(cx.listener(Self::toggle_whole_word))
            .on_action(cx.listener(Self::toggle_match_path))
            .on_action(cx.listener(Self::toggle_regex))
            .on_action(cx.listener(Self::cycle_filter))
            .on_action(cx.listener(Self::show_properties))
            .on_action(cx.listener(Self::restore_all_action))
            .on_action(cx.listener(Self::open_file_menu))
            .on_action(cx.listener(Self::open_edit_menu))
            .on_action(cx.listener(Self::open_view_menu))
            .on_action(cx.listener(Self::open_search_menu))
            .on_action(cx.listener(Self::open_index_menu))
            .on_action(cx.listener(Self::open_settings_menu))
            .on_action(cx.listener(Self::open_help_menu))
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
            .on_action(cx.listener(Self::sort_by_name_action))
            .on_action(cx.listener(Self::sort_by_location_action))
            .on_action(cx.listener(Self::sort_by_size_action))
            .on_action(cx.listener(Self::sort_by_date_modified_action))
            .on_action(cx.listener(Self::sort_by_date_created_action))
            .on_action(cx.listener(Self::sort_by_extension_action))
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
            .when_some(toast, gpui_kit::ParentElement::child)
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
    fn render_menu_bar(
        &self,
        view: &Entity<CairnApp>,
        tokens: &ShellTokens,
        rem_size: Pixels,
    ) -> impl IntoElement + use<> {
        h_flex().items_center().gap(rems(layout::SPACE_4)).children(
            menu_groups()
                .iter()
                .map(|spec| self.render_menu_bar_trigger(view, spec.group, tokens, rem_size)),
        )
    }

    fn render_menu_bar_trigger(
        &self,
        view: &Entity<CairnApp>,
        group: MenuGroup,
        tokens: &ShellTokens,
        rem_size: Pixels,
    ) -> impl IntoElement + use<> {
        let control = accessibility::control_at(&element_id("toolbar-menu", group.key()));
        let name = self.cached_control_name(control);
        let is_open = self
            .open_group_menu
            .as_ref()
            .is_some_and(|menu| menu.group == group);
        let menu = self
            .open_group_menu
            .as_ref()
            .filter(|menu| menu.group == group)
            .map(|menu| menu.popup.clone());
        let mouse_view = view.clone();
        let click_view = view.clone();
        let hover_view = view.clone();
        let pop_view = view.clone();

        let trigger = Button::new(element_id("toolbar-menu", group.key()))
            .font_weight(FontWeight::MEDIUM)
            .accessibility_label(name)
            .ghost()
            .small()
            // The trigger takes the control step so hover/active fill the menu item, but never
            // exceeds the platform bar: at 110% the control step is taller than the 34px bar.
            .h(rems(layout::CONTROL_HEIGHT))
            .max_h(layout::TITLE_BAR_HEIGHT)
            .label(self.cached_text(group.label_key()))
            .text_color(if is_open {
                tokens.foreground
            } else {
                tokens.muted_foreground
            })
            .when(is_open, |this| this.bg(tokens.row_hover))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                let view = mouse_view.clone();
                view.update(cx, |this, cx| this.toggle_group(group, window, cx));
            })
            .on_click(move |event: &ClickEvent, window, cx| {
                if matches!(event, ClickEvent::Mouse(_)) {
                    return;
                }
                let view = click_view.clone();
                view.update(cx, |this, cx| this.toggle_group(group, window, cx));
            })
            // The trigger sits outside the PopupMenu element, so the popup's own hover-out never
            // sees the pointer land here. While a group is open, arriving on a trigger is the
            // menu-bar navigation step: the same trigger drops the popup's item selection (closing
            // any submenu), a different one switches the open group.
            .on_hover(move |hovered, window, cx| {
                if !*hovered {
                    return;
                }
                let view = hover_view.clone();
                view.update(cx, |this, cx| this.hover_group(group, window, cx));
            });

        div()
            .relative()
            .flex()
            .items_center()
            .child(trigger)
            .when_some(menu.filter(|_| is_open), |this, menu| {
                // `PopupMenu` paints and dismisses itself with `deferred`; a `Popover` wrapper
                // would take its focus and leave its Up/Down/Enter handling unreachable. Anchor
                // the menu below the trigger and focus it in `build_group_menu`.
                this.child(deferred(
                    anchored()
                        .anchor(Anchor::TopLeft)
                        .snap_to_window_with_margin(rem_size * layout::SPACE_8)
                        .child(
                            div()
                                .id(element_id("toolbar-menu-pop", group.key()))
                                .occlude()
                                .top(rems(layout::CONTROL_HEIGHT))
                                .on_hover(move |hovered, _window, cx| {
                                    if *hovered {
                                        pop_view.update(cx, |this, _cx| {
                                            this.mark_group_menu_entered();
                                        });
                                    }
                                })
                                .child(menu),
                        ),
                ))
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
                            .child(
                                img(cairn_ui::brand::app_icon())
                                    .w(layout::TITLE_BAR_ICON)
                                    .h(layout::TITLE_BAR_ICON)
                                    .flex_shrink_0(),
                            )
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
                    .child(
                        h_flex()
                            .items_center()
                            .h_full()
                            .pl(rems(layout::MENU_LEAD))
                            .child(self.render_menu_bar(&view, tokens, window.rem_size())),
                    )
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
                        |window| window.minimize_window(),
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
                        |window| window.zoom_window(),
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
                        gpui_kit::Window::remove_window,
                    )),
            )
    }

    /// Drops a resize cover once the window's size has stopped changing.
    ///
    /// See docs/engineering/frontend.md#壳层布局与动效.
    pub(crate) fn watch_window_resize(&mut self, epoch: u64, cx: &mut Context<'_, Self>) {
        cx.spawn(async move |this, cx| {
            for _ in 0..WindowResizeTracker::max_polls() {
                cx.background_executor().timer(SETTLE_POLL).await;
                let quiet = this.update(cx, |this, _| {
                    this.window_resize.active_epoch() == Some(epoch)
                        && this.window_resize.is_quiet(Instant::now())
                });
                if matches!(quiet, Ok(true)) {
                    break;
                }
            }
            let settled = this.update(cx, |this, cx| {
                if !this.window_resize.settle(epoch, cx.reduce_motion()) {
                    return false;
                }
                cx.notify();
                this.window_resize.fading_epoch().is_some()
            });
            if !matches!(settled, Ok(true)) {
                return;
            }
            cx.background_executor()
                .timer(crate::motion::MASK_DISSOLVE_CLEANUP)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.window_resize.clear_fade(epoch) {
                    cx.notify();
                }
            });
        })
        .detach();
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
                    crate::motion::mask_dissolve_animation(),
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

        // Wrapping this column alters its GlobalElementId path, which forces nested rows to flicker.
        column.into_any_element()
    }
}

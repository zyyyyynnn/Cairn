// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Results table region: viewport scrolling containers, virtual row band, and state overlays.

use crate::app::{CairnApp, layout};
use crate::search::query_orchestration::ViewportMetrics;
use crate::shell::accessibility::{self, ControlElement};
use crate::shell::command_groups::GroupCommand;
use crate::shell::commands::RESULTS_CONTEXT;
use crate::shell::theme::{ShellTokens, overlay_scrollbar};
use crate::table::rows::{RowBand, rows_to_paint};
use crate::table::scroll::ScrollbarSyncHandle;
use crate::table::surface::{ResultSurface, ResultSurfaceInputs, result_surface};
use crate::view::announce_shortcut;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{InteractiveElementExt as _, h_flex, v_flex};
use gpui_kit::gpui::prelude::FluentBuilder as _;
use gpui_kit::gpui::*;
use std::ops::Range;
use std::rc::Rc;

const CONTEXT_MENU_MIN_WIDTH: f32 = 12.0;

fn schedule_scroll_commit(
    handle: &ScrollbarSyncHandle,
    view: &Entity<CairnApp>,
    window: &Window,
    cx: &mut App,
) {
    let handle = handle.clone();
    let view = view.clone();
    let metrics = ViewportMetrics::for_window(window);
    cx.defer(move |cx| {
        let events = handle.take_events();
        if events.offset_changed || events.drag_ended {
            view.update(cx, |this, cx| this.commit_vertical_scroll(metrics, cx));
        }
        if !events.dragging {
            view.update(cx, CairnApp::maybe_schedule_live_refresh);
        }
    });
}

fn scrollbar_sync_listeners(
    handle: ScrollbarSyncHandle,
    view: Entity<CairnApp>,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let down_handle = handle.clone();
            let down_view = view.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    schedule_scroll_commit(&down_handle, &down_view, window, cx);
                }
            });

            let move_handle = handle.clone();
            let move_view = view.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && move_handle.is_dragging() {
                    if event.dragging() {
                        schedule_scroll_commit(&move_handle, &move_view, window, cx);
                    } else {
                        move_handle.reset_drag();
                        schedule_scroll_commit(&move_handle, &move_view, window, cx);
                    }
                }
            });

            let up_handle = handle.clone();
            let up_view = view.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && event.button == MouseButton::Left
                    && up_handle.is_dragging()
                {
                    schedule_scroll_commit(&up_handle, &up_view, window, cx);
                }
            });

            let touch_handle = handle.clone();
            let touch_view = view.clone();
            window.on_mouse_event(move |_: &TouchDragEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && touch_handle.is_dragging() {
                    schedule_scroll_commit(&touch_handle, &touch_view, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

impl CairnApp {
    pub(crate) fn render_results(
        &mut self,
        tokens: &ShellTokens,
        visible: Range<usize>,
        row_height: Pixels,
        results_hold_focus: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let search_focused = self.query.search_focus.is_focused(window);
        let header = self.render_table_header(tokens, cx);
        let surface = result_surface(ResultSurfaceInputs {
            total_rows: self.results.table.total_rows(),
            location: self.recycle_bin.surface_location(),
            query_in_flight: self.query.is_searching(),
            index_catching_up: self.service.status.is_any_loading(),
            service_connected: self.service.connection.is_connected(),
            service_issue: self.service.connection.issue().is_some(),
            probing_service: self.service.connection.is_probing(),
            has_query: self.has_query(),
        });
        let rows = (surface == ResultSurface::Rows)
            .then(|| self.render_rows_band(tokens, visible, row_height, search_focused, cx));
        let state = match surface {
            ResultSurface::Empty => Some(self.render_empty_state(tokens, cx)),
            ResultSurface::Offline => Some(self.render_service_offline_state(tokens, cx)),
            ResultSurface::Rows | ResultSurface::Loading => None,
        };

        let has_content = rows.is_some();
        let rows = rows.map(IntoElement::into_any_element);
        let state = state.map(IntoElement::into_any_element);
        let overflows_sideways = self.results.table_scroll.max_offset().x > px(0.0);
        let revealing = self.table_reveal.is_revealing();
        let reveal_epoch = self.table_reveal.epoch();
        let app_view = cx.entity();

        let viewport = div()
            .id("result-table-viewport")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_x_scroll()
            .track_scroll(&self.results.table_scroll)
            .lock_scroll_axis()
            .child(
                v_flex()
                    .w_full()
                    .min_w(rems(self.table_min_width()))
                    .flex_1()
                    .min_h_0()
                    .child(header)
                    .when_some(rows, ParentElement::child),
            );

        let control = accessibility::control("result-table");
        announce_shortcut(accessibility::element(control), control)
            .aria_label(accessibility::name(control, &self.i18n))
            .key_context(RESULTS_CONTEXT)
            .track_focus(&self.results.results_focus)
            .on_action(cx.listener(Self::scroll_table_left))
            .on_action(cx.listener(Self::scroll_table_right))
            .on_action(cx.listener(Self::scroll_table_start))
            .on_action(cx.listener(Self::scroll_table_end))
            .on_action(cx.listener(Self::preview_snippet))
            .flex_1()
            .min_w_0()
            .min_h_0()
            .relative()
            .flex()
            .flex_col()
            .child(
                h_flex()
                    .when(has_content, Styled::flex_1)
                    .min_w_0()
                    .min_h_0()
                    .items_stretch()
                    .relative()
                    .child(viewport)
                    .child(
                        v_flex()
                            .flex_shrink_0()
                            .h_full()
                            .w(Scrollbar::width())
                            .when(has_content, |this| this.bg(tokens.background))
                            .when(!has_content, |this| this.bg(tokens.muted))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .h(rems(layout::HEADER_HEIGHT))
                                    .bg(tokens.table_head)
                                    .border_b_1()
                                    .border_color(tokens.border),
                            )
                            .child(div().flex_1().min_h_0().relative().when(
                                has_content && self.results.table.total_rows() > 0,
                                |this| {
                                    this.child(scrollbar_sync_listeners(
                                        self.results.rows_scroll.sync.clone(),
                                        app_view.clone(),
                                    ))
                                    .child(overlay_scrollbar(
                                        Scrollbar::vertical(&self.results.rows_scroll.sync)
                                            .id("result-table-vscroll")
                                            .viewport_from_layout(),
                                    ))
                                },
                            )),
                    ),
            )
            .when(overflows_sideways, |this| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .w_full()
                        .h(Scrollbar::width())
                        .child(overlay_scrollbar(
                            Scrollbar::horizontal(&self.results.table_scroll)
                                .id("result-table-hscroll")
                                .viewport_from_layout(),
                        )),
                )
            })
            .when_some(state, ParentElement::child)
            .when(surface == ResultSurface::Loading, |this| {
                this.child(
                    div()
                        .id("table-loading-overlay")
                        .absolute()
                        .inset_0()
                        .when(overflows_sideways, |this| this.bottom(Scrollbar::width()))
                        .bg(tokens.muted),
                )
            })
            .when(revealing && has_content, |this| {
                this.child(
                    div()
                        .id("table-reveal-fade-overlay")
                        .absolute()
                        .inset_0()
                        .when(overflows_sideways, |this| this.bottom(Scrollbar::width()))
                        .bg(tokens.muted)
                        .with_animation(
                            format!("table-reveal-{reveal_epoch}"),
                            cairn_ui::motion::mask_dissolve_animation(),
                            |element, delta| element.opacity(1.0 - delta),
                        ),
                )
            })
            .when(results_hold_focus, |this| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(tokens.radius)
                        .border_1()
                        .border_color(tokens.ring),
                )
            })
    }

    fn render_rows_band(
        &mut self,
        tokens: &ShellTokens,
        visible: Range<usize>,
        row_height: Pixels,
        search_focused: bool,
        cx: &mut Context<'_, Self>,
    ) -> ControlElement {
        let extent = px(self.results.table.scroll_extent(f32::from(row_height)));
        let painted = rows_to_paint(
            visible.clone(),
            self.results.table.loaded_range(),
            self.results.table.scroll_top,
            self.results.table.viewport_height,
            f32::from(row_height),
        );
        let rows = self.collect_visible_rows(
            painted.range.clone(),
            tokens,
            row_height,
            !painted.pinned,
            search_focused,
            cx,
        );
        let band_top = painted.top;
        let pinned = painted.pinned;
        let first = visible.start;

        let control = accessibility::control("result-band");
        accessibility::element(control)
            .aria_label(accessibility::name(control, &self.i18n))
            .aria_orientation(Orientation::Vertical)
            .when(!pinned, |band| band.aria_numeric_value(first as f64))
            .flex_1()
            .min_h_0()
            .relative()
            .bg(tokens.background)
            .child(
                div()
                    .id("result-rows-scroll")
                    .absolute()
                    .inset_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.results.rows_scroll.handle)
                    .lock_scroll_axis()
                    .child(div().absolute().left_0().right_0().top_0().h(extent)),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .overflow_hidden()
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                        let metrics = ViewportMetrics::for_window(window);
                        let delta = event.delta.pixel_delta(window.line_height());
                        if delta.y.is_zero() {
                            return;
                        }
                        let current = this.scrolled_pixels();
                        let max = this
                            .results
                            .table
                            .max_scroll_top(f32::from(metrics.row_height));
                        let next = (current - f32::from(delta.y)).clamp(0.0, max);
                        if next != current {
                            this.results
                                .rows_scroll
                                .handle
                                .set_offset(point(px(0.0), -px(next)));
                            this.commit_vertical_scroll(metrics, cx);
                        }
                        cx.stop_propagation();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.dismiss_result_selection(cx)),
                    )
                    .child(self.render_rows_stack(band_top, !pinned, rows, cx)),
            )
    }

    fn render_rows_stack(
        &self,
        band_top: f32,
        interactive: bool,
        rows: Vec<AnyElement>,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let has_rows = !rows.is_empty();
        let stack = div()
            .id("result-rows-stack")
            .absolute()
            .left_0()
            .right_0()
            .top(px(band_top))
            .flex()
            .flex_col()
            .children(rows);
        if !interactive || !has_rows {
            return stack.into_any_element();
        }
        let profile = self.location_profile();
        let commands = profile.result_context_commands();
        let i18n = Rc::clone(&self.i18n);
        let app = cx.entity();
        stack
            .context_menu(move |menu, window, cx| {
                let menu_entity = cx.entity();
                app.update(cx, |this, cx| {
                    this.tooltip_suppression.suppress();
                    let subscription = cx.subscribe_in(
                        &menu_entity,
                        window,
                        move |this, _menu, _: &DismissEvent, _window, cx| {
                            this.result_menu_dismiss = None;
                            this.maybe_schedule_live_refresh(cx);
                            if this.tooltip_suppression.restore() {
                                cx.notify();
                            }
                        },
                    );
                    this.result_menu_dismiss = Some(subscription);
                    cx.notify();
                });
                let mut menu = menu.min_w(window.rem_size() * CONTEXT_MENU_MIN_WIDTH);
                let rename_available = app.read(cx).rename_target_ix().is_some();
                for (ix, command) in commands.iter().enumerate() {
                    if ix > 0
                        && matches!(
                            command,
                            GroupCommand::DeleteSelected | GroupCommand::ShowProperties
                        )
                    {
                        menu = menu.separator();
                    }
                    let label = i18n.get_text(profile.command_label_key(*command));
                    let action = command
                        .action()
                        .expect("a result command is an Action the root already handles");
                    menu = if *command == GroupCommand::RenameSelected {
                        menu.menu_with_disabled(label, action, !rename_available)
                    } else {
                        menu.menu(label, action)
                    };
                    if *command == GroupCommand::RestoreSelected {
                        let restore_all_app = app.clone();
                        menu = menu.item(
                            PopupMenuItem::new(i18n.get_text("ctx_restore_all")).on_click(
                                move |_, window, cx| {
                                    restore_all_app.update(cx, |this, cx| {
                                        this.restore_all_action(
                                            &crate::shell::commands::RestoreAll,
                                            window,
                                            cx,
                                        );
                                    });
                                },
                            ),
                        );
                    }
                    if *command == GroupCommand::RevealLocation {
                        let search_app = app.clone();
                        menu = menu.item(
                            PopupMenuItem::new(i18n.get_text("ctx_search_in_dir")).on_click(
                                move |_, window, cx| {
                                    search_app.update(cx, |this, cx| {
                                        this.search_in_selected_directory(window, cx);
                                    });
                                },
                            ),
                        );
                    }
                }
                if profile.kind == crate::shell::location::ActiveLocation::RecycleBin {
                    let empty_app = app.clone();
                    let bin_empty = app.read(cx).recycle_bin.all().is_empty();
                    menu = menu.separator().item(
                        PopupMenuItem::new(i18n.get_text("ctx_empty_recycle_bin"))
                            .disabled(bin_empty)
                            .on_click(move |_, window, cx| {
                                empty_app.update(cx, |this, cx| {
                                    this.empty_bin(window, cx);
                                });
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    fn collect_visible_rows(
        &self,
        visible: Range<usize>,
        tokens: &ShellTokens,
        row_height: Pixels,
        interactive: bool,
        search_focused: bool,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let band = RowBand {
            total: self.results.table.total_rows(),
            tokens,
            row_height,
            interactive,
            search_focused,
        };
        let is_fetching = self.query.is_fetching_more;
        visible
            .map(|ix| match self.results.table.row(ix) {
                Some(row) => self
                    .render_result_row(ix, row, &band, cx)
                    .into_any_element(),
                None => self.render_placeholder_row(ix, is_fetching, tokens, row_height),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::app::{CairnApp, test_row};
    use crate::table::model::OVERSCAN_ROWS;
    use crate::table::rows::{rows_band_local_top, rows_to_paint};
    use gpui_kit::gpui::{AnyWindowHandle, App, Entity};
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn rows_are_positioned_from_a_local_residual_at_any_depth() {
        let row_height = 28.0;
        assert_eq!(rows_band_local_top(0, 0.0, row_height), 0.0);
        assert_eq!(rows_band_local_top(100, 2810.0, row_height), -10.0);
        assert_eq!(rows_band_local_top(97, 2810.0, row_height), -94.0);

        let scroll_top = 1_300_000.0f32 * row_height - 10.0;
        let start_row = (scroll_top / row_height).floor() as usize;
        let first = start_row.saturating_sub(3);
        let local = rows_band_local_top(first, scroll_top, row_height);
        assert!((-4.0 * row_height..=0.0).contains(&local));
        let later = rows_band_local_top(first + 3, scroll_top, row_height);
        assert_eq!(later - local, 3.0 * row_height);
    }

    #[test]
    fn a_viewport_inside_the_window_paints_at_its_scroll_residual() {
        let painted = rows_to_paint(100..120, 0..200, 2810.0, 440.0, 28.0);
        assert_eq!(painted.range, 100..120);
        assert_eq!(painted.top, -10.0);
        assert!(!painted.pinned);
    }

    #[test]
    fn an_unloaded_jump_keeps_the_nearest_loaded_rows_on_screen() {
        let row_height = 28.0;
        let viewport = 440.0;

        let visible = 1000..1016;
        let loaded = 0..200;
        let painted = rows_to_paint(visible.clone(), loaded, 28_000.0, viewport, row_height);
        assert_eq!(painted.range.end, 200);
        assert_eq!(painted.range.len(), visible.len());
        assert!(painted.pinned);
        assert_eq!(
            painted.top + painted.range.len() as f32 * row_height,
            viewport
        );

        let painted = rows_to_paint(0..16, 200..400, 0.0, viewport, row_height);
        assert_eq!(painted.range, 200..216);
        assert_eq!(painted.top, 0.0);
        assert!(painted.pinned);
    }

    #[test]
    fn a_fully_loaded_result_set_is_never_pinned() {
        let painted = rows_to_paint(84..101, 0..101, 2_380.0, 440.0, 28.0);
        assert_eq!(painted.range, 84..101);
        assert_eq!(painted.top, 84.0 * 28.0 - 2_380.0);
        assert!(!painted.pinned);
    }

    fn open_scrollbar_test_window(
        width: f32,
        height: f32,
        total_rows: usize,
        loaded_rows: usize,
        session_id: Option<u64>,
        run_case: impl FnOnce(AnyWindowHandle, Entity<CairnApp>, Rc<Cell<usize>>, &mut App) + 'static,
    ) {
        use gpui_kit::gpui::{
            AppContext as _, Bounds, Size, WindowBounds, WindowOptions, point, px,
        };

        crate::app::test_support::with_test_app(move |cx: &mut App| {
            gpui_kit::init(cx);
            cairn_ui::locale::init_layout_direction(cx);
            cairn_ui::brand::init_fonts(cx);
            cairn_ui::brand::init_text_rendering(cx);
            cairn_ui::theme::apply_appearance(false, 1.0, cx);
            cx.set_reduce_motion(false);

            let (handle, app) = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.0), px(0.0)),
                        Size {
                            width: px(width),
                            height: px(height),
                        },
                    ))),
                    ..WindowOptions::default()
                },
                cx,
                |window, cx| cx.new(|cx| CairnApp::new(window, cx)),
            )
            .expect("test window opens");
            let notify_count = Rc::new(Cell::new(0usize));
            let notify_count_obs = notify_count.clone();
            cx.observe(&app, move |_, _| {
                notify_count_obs.set(notify_count_obs.get() + 1);
            })
            .detach();

            handle
                .update(cx, |_, window, cx| {
                    app.update(cx, |this, cx| {
                        this.service.connection.mark_connected();
                        this.query.active_session_id = session_id;
                        let rows = (0..loaded_rows)
                            .map(|ix| test_row(&format!("file_{ix:06}.txt")))
                            .collect();
                        this.results.table.set_rows(rows, total_rows);
                        cx.notify();
                    });
                    window.draw(cx).clear(cx);
                    window.draw(cx).clear(cx);
                })
                .expect("initial draw succeeds");

            run_case(handle, app, notify_count, cx);
            cx.quit();
        });
    }

    #[test]
    fn rapid_vertical_scrollbar_drag_notifies_and_syncs_every_step() {
        use crate::app::layout;
        use gpui_kit::component::scroll::Scrollbar;
        use gpui_kit::gpui::{
            Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
            point, px,
        };

        open_scrollbar_test_window(
            1280.0,
            800.0,
            500,
            500,
            None,
            |handle, app, notify_count, cx| {
                let (start, track_click, vp_h, row_h_px) = handle
                    .update(cx, |_, window, cx| {
                        let app_ref = app.read(cx);
                        let rows_bounds = app_ref.results.rows_scroll.handle.bounds();
                        let table_bounds = app_ref.results.table_scroll.bounds();
                        assert!(rows_bounds.size.height > px(0.0));
                        assert!(app_ref.results.rows_scroll.handle.max_offset().y > px(0.0));
                        assert!(rows_bounds.size.height > px(350.0));
                        let x = table_bounds.right() + Scrollbar::width() * 0.5;
                        (
                            point(x, rows_bounds.top() + px(20.0)),
                            point(x, rows_bounds.top() + px(350.0)),
                            f32::from(rows_bounds.size.height),
                            f32::from(layout::row_height(window)),
                        )
                    })
                    .expect("read vertical scrollbar bounds");

                handle
                    .update(cx, |_, window, cx| {
                        window.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                button: MouseButton::Left,
                                position: start,
                                modifiers: Modifiers::default(),
                                click_count: 1,
                                first_mouse: false,
                            }),
                            cx,
                        );
                        window.draw(cx).clear(cx);
                    })
                    .expect("mouse down on vertical thumb");

                let mut prev_offset_y = 0.0f32;
                for dy in [10.0f32, 20.0, 30.0, 40.0, 50.0] {
                    let prev_n = notify_count.get();
                    handle
                        .update(cx, |_, window, cx| {
                            window.dispatch_event(
                                PlatformInput::MouseMove(MouseMoveEvent {
                                    position: start + point(px(0.0), px(dy)),
                                    pressed_button: Some(MouseButton::Left),
                                    modifiers: Modifiers::default(),
                                }),
                                cx,
                            );
                        })
                        .expect("drag move on vertical scrollbar");

                    let delta_n = notify_count.get() - prev_n;
                    let app_ref = app.read(cx);
                    let offset_y = f32::from(-app_ref.results.rows_scroll.handle.offset().y);
                    let scroll_top = app_ref.results.table.scroll_top;
                    let vis = app_ref.results.table.visible_range(row_h_px);
                    let painted = rows_to_paint(
                        vis.clone(),
                        app_ref.results.table.loaded_range(),
                        scroll_top,
                        vp_h,
                        row_h_px,
                    );
                    assert!(
                        offset_y > prev_offset_y,
                        "step dy={dy}: scroll offset must advance ({offset_y} vs {prev_offset_y})"
                    );
                    assert!(
                        delta_n > 0,
                        "step dy={dy}: scrollbar drag move must notify CairnApp immediately"
                    );
                    assert!(
                        (scroll_top - offset_y).abs() < 0.5,
                        "step dy={dy}: table.scroll_top ({scroll_top}) must track offset_y ({offset_y})"
                    );
                    assert!(!painted.pinned);
                    let first_visible = (offset_y / row_h_px).floor() as usize;
                    let expected_start = first_visible.saturating_sub(OVERSCAN_ROWS);
                    assert_eq!(
                        vis.start, expected_start,
                        "step dy={dy}: painted rows must start at the offset-derived overscan boundary"
                    );
                    let expected_top = expected_start as f32 * row_h_px - offset_y;
                    assert!(
                        (painted.top - expected_top).abs() < 0.5,
                        "step dy={dy}: band top {} must match the offset-derived {expected_top}",
                        painted.top
                    );
                    prev_offset_y = offset_y;
                }

                handle
                    .update(cx, |_, window, cx| {
                        window.dispatch_event(
                            PlatformInput::MouseUp(MouseUpEvent {
                                button: MouseButton::Left,
                                position: start + point(px(0.0), px(50.0)),
                                modifiers: Modifiers::default(),
                                click_count: 1,
                            }),
                            cx,
                        );
                        window.draw(cx).clear(cx);
                    })
                    .expect("mouse up after vertical drag");

                let before_track_n = notify_count.get();
                let before_track_y = f32::from(-app.read(cx).results.rows_scroll.handle.offset().y);
                handle
                    .update(cx, |_, window, cx| {
                        window.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                button: MouseButton::Left,
                                position: track_click,
                                modifiers: Modifiers::default(),
                                click_count: 1,
                                first_mouse: false,
                            }),
                            cx,
                        );
                    })
                    .expect("track click on vertical scrollbar");

                let app_ref = app.read(cx);
                let track_y = f32::from(-app_ref.results.rows_scroll.handle.offset().y);
                assert!(track_y > before_track_y);
                assert!(notify_count.get() > before_track_n);
                assert!((app_ref.results.table.scroll_top - track_y).abs() < 0.5);
            },
        );
    }

    #[test]
    fn vertical_scrollbar_drag_schedules_unloaded_page_before_next_render() {
        use crate::app::layout;
        use gpui_kit::component::scroll::Scrollbar;
        use gpui_kit::gpui::{
            Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
            point, px,
        };

        open_scrollbar_test_window(
            1280.0,
            800.0,
            1_000_000,
            200,
            Some(1),
            |handle, app, notify_count, cx| {
                let (start, row_h_px, vp_h) = handle
                    .update(cx, |_, window, cx| {
                        let app_ref = app.read(cx);
                        let rows_bounds = app_ref.results.rows_scroll.handle.bounds();
                        let table_bounds = app_ref.results.table_scroll.bounds();
                        assert!(rows_bounds.size.height > px(0.0));
                        (
                            point(
                                table_bounds.right() + Scrollbar::width() * 0.5,
                                rows_bounds.top() + px(20.0),
                            ),
                            f32::from(layout::row_height(window)),
                            f32::from(rows_bounds.size.height),
                        )
                    })
                    .expect("read bounds for unloaded drag");

                handle
                    .update(cx, |_, window, cx| {
                        window.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                button: MouseButton::Left,
                                position: start,
                                modifiers: Modifiers::default(),
                                click_count: 1,
                                first_mouse: false,
                            }),
                            cx,
                        );
                        window.draw(cx).clear(cx);
                    })
                    .expect("mouse down on unloaded thumb");

                assert!(!app.read(cx).query.is_fetching_more);

                handle
                    .update(cx, |_, window, cx| {
                        window.dispatch_event(
                            PlatformInput::MouseMove(MouseMoveEvent {
                                position: start + point(px(0.0), px(25.0)),
                                pressed_button: Some(MouseButton::Left),
                                modifiers: Modifiers::default(),
                            }),
                            cx,
                        );
                    })
                    .expect("mouse move into unloaded rows");

                let app_ref = app.read(cx);
                let offset_y = f32::from(-app_ref.results.rows_scroll.handle.offset().y);
                assert!(offset_y > 0.0);
                assert!(
                    (app_ref.results.table.scroll_top - offset_y).abs() < 0.5,
                    "table.scroll_top ({}) must sync immediately with offset_y ({offset_y})",
                    app_ref.results.table.scroll_top
                );
                assert!(app_ref.results.table.visible_range(row_h_px).start >= 200);
                assert!(
                    app_ref.query.is_fetching_more,
                    "page fetch must start immediately after scrollbar input before next render"
                );

                handle
                    .update(cx, |_, window, cx| {
                        window.dispatch_event(
                            PlatformInput::MouseUp(MouseUpEvent {
                                button: MouseButton::Left,
                                position: start + point(px(0.0), px(25.0)),
                                modifiers: Modifiers::default(),
                                click_count: 1,
                            }),
                            cx,
                        );
                    })
                    .expect("mouse up after drag into unloaded rows");

                let (offset, limit, request_id) = {
                    let app_ref = app.read(cx);
                    let (offset, limit) = app_ref
                        .results
                        .table
                        .page_request(app_ref.visible_rows(px(row_h_px)), layout::RESULT_PAGE_SIZE)
                        .expect("drag must request the page covering the viewport");
                    let request_id = app_ref
                        .query
                        .in_flight_page_id
                        .expect("page request must be in flight");
                    (offset, limit, request_id)
                };
                let rows: Vec<_> = (offset..offset + limit)
                    .map(|ix| test_row(&format!("page_{ix:06}.txt")))
                    .collect();
                let before_page_n = notify_count.get();
                app.update(cx, |this, cx| {
                    assert!(this.query.finish_page_request(request_id));
                    this.apply_rows_page(offset, rows, px(row_h_px), cx);
                });
                assert!(
                    notify_count.get() > before_page_n,
                    "page arrival must notify so the pinned placeholder rows are replaced"
                );

                let app_ref = app.read(cx);
                assert!(!app_ref.query.is_fetching_more);
                let loaded = app_ref.results.table.loaded_range();
                assert_eq!(loaded, offset..offset + limit);
                let vis = app_ref.results.table.visible_range(row_h_px);
                assert!(vis.start >= offset && vis.end <= offset + limit);
                for ix in vis.clone() {
                    let row = app_ref
                        .results
                        .table
                        .row(ix)
                        .expect("every visible row must be loaded after the page arrives");
                    assert_eq!(row.name, format!("page_{ix:06}.txt"));
                }
                let painted = rows_to_paint(
                    vis.clone(),
                    loaded,
                    app_ref.results.table.scroll_top,
                    vp_h,
                    row_h_px,
                );
                assert!(!painted.pinned);
                let first_visible = (offset_y / row_h_px).floor() as usize;
                let expected_start = first_visible.saturating_sub(OVERSCAN_ROWS);
                assert_eq!(vis.start, expected_start);
                assert!(
                    (painted.top - (expected_start as f32 * row_h_px - offset_y)).abs() < 0.5,
                    "arrived page must paint at the drag offset, not the previous window"
                );
            },
        );
    }

    #[test]
    fn horizontal_scrollbar_drag_advances_the_tracked_table_offset() {
        use gpui_kit::component::scroll::Scrollbar;
        use gpui_kit::gpui::{
            Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
            point, px,
        };

        open_scrollbar_test_window(
            500.0,
            600.0,
            20,
            20,
            None,
            |handle, app, _notify_count, cx| {
                let start = handle
                    .update(cx, |_, _, cx| {
                        let app_ref = app.read(cx);
                        let table_bounds = app_ref.results.table_scroll.bounds();
                        let rows_bounds = app_ref.results.rows_scroll.handle.bounds();
                        assert!(
                            app_ref.results.table_scroll.max_offset().x > px(0.0),
                            "narrow window must overflow horizontally: table={table_bounds:?}, rows={rows_bounds:?}, max_offset={:?}",
                            app_ref.results.table_scroll.max_offset()
                        );
                        let scroll_extent =
                            f32::from(table_bounds.size.width + app_ref.results.table_scroll.max_offset().x);
                        assert!(
                            (scroll_extent - f32::from(rows_bounds.size.width)).abs() < 1.0,
                            "horizontal extent must match the rows content width so header and rows translate together"
                        );
                        assert!(
                            table_bounds.size.height > rows_bounds.size.height,
                            "the tracked horizontal viewport must include the header above the rows"
                        );
                        point(
                            table_bounds.left() + px(20.0),
                            table_bounds.bottom() + Scrollbar::width() * 0.5,
                        )
                    })
                    .expect("read horizontal scrollbar bounds");

                handle
                    .update(cx, |_, window, cx| {
                        window.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                button: MouseButton::Left,
                                position: start,
                                modifiers: Modifiers::default(),
                                click_count: 1,
                                first_mouse: false,
                            }),
                            cx,
                        );
                        window.draw(cx).clear(cx);
                    })
                    .expect("mouse down on horizontal thumb");

                let mut prev_offset_x = 0.0f32;
                for dx in [15.0f32, 30.0, 45.0, 60.0] {
                    handle
                        .update(cx, |_, window, cx| {
                            window.dispatch_event(
                                PlatformInput::MouseMove(MouseMoveEvent {
                                    position: start + point(px(dx), px(0.0)),
                                    pressed_button: Some(MouseButton::Left),
                                    modifiers: Modifiers::default(),
                                }),
                                cx,
                            );
                        })
                        .expect("drag move on horizontal scrollbar");

                    let offset_x = f32::from(-app.read(cx).results.table_scroll.offset().x);
                    assert!(
                        offset_x > prev_offset_x,
                        "step dx={dx}: horizontal offset must advance ({offset_x} vs {prev_offset_x})"
                    );
                    prev_offset_x = offset_x;
                }

                handle
                    .update(cx, |_, window, cx| {
                        window.dispatch_event(
                            PlatformInput::MouseUp(MouseUpEvent {
                                button: MouseButton::Left,
                                position: start + point(px(60.0), px(0.0)),
                                modifiers: Modifiers::default(),
                                click_count: 1,
                            }),
                            cx,
                        );
                    })
                    .expect("mouse up after horizontal drag");
            },
        );
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! The installer's read-only log viewer dialog.

use std::cell::Cell;
use std::rc::Rc;

use cairn_ui::brand::{BODY_LINE_HEIGHT, RADIUS, heading_text};
use cairn_ui::theme::{dialog_surface, overlay_scrollbar};
use cairn_ui::tooltip;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::gpui::{
    Context, FontWeight, InteractiveElement as _, MouseButton, ParentElement as _, Pixels, Point,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, Window, div, px, relative,
};

use crate::app::SetupApp;

pub(crate) fn log_scroll_offset(
    offset: Point<Pixels>,
    max_offset: Point<Pixels>,
    key: &str,
    line_step: Pixels,
    page_step: Pixels,
) -> Point<Pixels> {
    let min_y = -max_offset.y.max(px(0.0));
    let y = match key {
        "up" => (offset.y + line_step).clamp(min_y, px(0.0)),
        "down" => (offset.y - line_step).clamp(min_y, px(0.0)),
        "pageup" => (offset.y + page_step).clamp(min_y, px(0.0)),
        "pagedown" => (offset.y - page_step).clamp(min_y, px(0.0)),
        "home" => px(0.0),
        "end" => min_y,
        _ => offset.y,
    };
    Point::new(offset.x, y)
}

pub(crate) fn show_log_dialog(
    window: &mut Window,
    cx: &mut Context<'_, SetupApp>,
    title: String,
    text: String,
    close_label: String,
) -> ScrollHandle {
    let surface = dialog_surface(cx.theme());
    let scroll_handle = ScrollHandle::new();
    let returned_scroll = scroll_handle.clone();
    let focus_handle = cx.focus_handle().tab_stop(true);
    let focus_body = Rc::new(Cell::new(true));
    window.open_dialog(cx, move |dialog, window, cx| {
        if focus_body.replace(false) {
            focus_handle.focus(window, cx);
        }
        let rem = window.rem_size();
        let body_height = (window.viewport_size().height * 0.55).clamp(rem * 8.0, rem * 18.0);
        let body = v_flex()
            .w_full()
            .text_sm()
            .line_height(relative(BODY_LINE_HEIGHT))
            .font_family("Consolas");
        let body = text.lines().enumerate().fold(body, |body, (index, line)| {
            let display = if line.is_empty() {
                " ".to_string()
            } else {
                line.to_string()
            };
            let row = div()
                .id(("setup-log-line", index))
                .w_full()
                .min_w_0()
                .truncate();
            if line.is_empty() {
                return body.child(row.child(display));
            }
            let full_text = line.to_string();
            body.child(
                row.aria_label(full_text.clone())
                    .tooltip(tooltip::element(move |window, _| {
                        div()
                            .id("setup-log-tooltip-content")
                            .max_w(window.rem_size() * 28.0)
                            .whitespace_normal()
                            .line_height(relative(BODY_LINE_HEIGHT))
                            .child(full_text.clone())
                    }))
                    .child(display),
            )
        });
        let keyboard_scroll = scroll_handle.clone();
        let click_focus = focus_handle.clone();
        let scroll_body = div()
            .id("setup-log-body")
            .w_full()
            .h(body_height)
            .overflow_y_scroll()
            .track_scroll(&scroll_handle)
            .track_focus(&focus_handle)
            .aria_label(title.clone())
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cairn_ui::focus::set_keyboard_navigation(false, cx);
                click_focus.focus(window, cx);
            })
            .on_key_down(move |event, _, cx| {
                let key = event.keystroke.key.as_str();
                if !matches!(key, "up" | "down" | "pageup" | "pagedown" | "home" | "end") {
                    return;
                }
                let offset = keyboard_scroll.offset();
                let next = log_scroll_offset(
                    offset,
                    keyboard_scroll.max_offset(),
                    key,
                    rem * BODY_LINE_HEIGHT,
                    (body_height - rem).max(rem),
                );
                if next != offset {
                    keyboard_scroll.set_offset(next);
                    cx.refresh_windows();
                }
                cx.stop_propagation();
            })
            .child(body);
        let focus_edge = cairn_ui::focus::edge(
            &focus_handle,
            cx.theme().ring,
            RADIUS,
            cairn_ui::focus::keyboard_navigation(cx),
            window,
            cx,
        );
        let scroller = h_flex()
            .w_full()
            .items_stretch()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(scroll_body)
                    .children(focus_edge),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .w(Scrollbar::width())
                    .h(body_height)
                    .child(overlay_scrollbar(
                        Scrollbar::vertical(&scroll_handle)
                            .id("setup-log-scrollbar")
                            .viewport_from_layout(),
                    )),
            );
        let title_row = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(heading_text(title.clone(), FontWeight::SEMIBOLD))
            .child(
                div().w(Scrollbar::width()).flex_shrink_0().child(
                    Button::new("setup-log-close")
                        .small()
                        .ghost()
                        .icon(IconName::Close)
                        .accessibility_label(close_label.clone())
                        .w_full()
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            );
        dialog
            .width(window.rem_size() * 36.0)
            .bg(surface)
            .entrance(DialogEntrance::FadeSlide)
            .close_button(false)
            .title(title_row)
            .child(scroller)
    });
    returned_scroll
}

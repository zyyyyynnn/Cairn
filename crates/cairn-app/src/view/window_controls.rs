// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Native caption buttons: minimize, maximize and close, drawn in the title bar.

use crate::shell::accessibility::{self, ControlElement, KeyControl};
use crate::shell::commands::WINDOW_CONTROL_CONTEXT;
use crate::shell::theme::{self, ShellTokens};
use gpui_kit::component::IconName;
use gpui_kit::gpui::prelude::FluentBuilder as _;
use gpui_kit::gpui::*;

pub(super) struct WindowControl<'a> {
    pub control: &'static KeyControl,
    pub label: SharedString,
    pub icon: IconName,
    pub area: WindowControlArea,
    pub focus: &'a FocusHandle,
}

pub(super) type WindowControlAction = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

pub(super) fn render_window_control(
    control: WindowControl<'_>,
    window: &Window,
    cx: &App,
    tokens: &ShellTokens,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> ControlElement {
    let WindowControl {
        control,
        label,
        icon,
        area,
        focus,
    } = control;
    let is_close = matches!(area, WindowControlArea::Close);
    let action: WindowControlAction = std::rc::Rc::new(on_click);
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
        .on_click(move |_, window, cx| click_action(window, cx))
        .on_key_down(move |event, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                key_action(window, cx);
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

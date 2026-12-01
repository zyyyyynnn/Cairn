// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! The one centred band every empty, warning and error state shares.

use crate::app::layout;
use crate::shell::accessibility::{self, ControlElement, KeyControl};
use crate::shell::theme::ShellTokens;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::gpui::*;

pub(crate) fn icon_action(
    control: &'static KeyControl,
    icon: IconName,
    label: impl Into<SharedString>,
) -> Button {
    let label = label.into();
    Button::new(control.element)
        .ghost()
        .small()
        .flex_shrink_0()
        .min_w(rems(layout::SPACE_24))
        .min_h(rems(layout::SPACE_24))
        .icon(icon)
        .loading_icon(IconName::LoaderCircle)
        .tooltip(label.clone())
        .accessibility_label(label)
}

pub(crate) fn render_state_band(
    tokens: &ShellTokens,
    control: &'static KeyControl,
    message: String,
    icon: AnyElement,
    action: Option<AnyElement>,
) -> ControlElement {
    let aria_message = message.clone();
    let message = div()
        .max_w(rems(layout::MESSAGE_MAX_WIDTH))
        .min_w_0()
        .text_center()
        .text_base()
        .line_height(relative(1.4))
        .text_color(tokens.foreground)
        .child(message);
    let sentence = match action {
        Some(action) => h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .child(div().flex_1())
            .child(message.flex_shrink(1.0))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .pl(rems(layout::SPACE_4))
                    .child(
                        div()
                            .relative()
                            .top(rems(layout::STATE_ACTION_OPTICAL_OFFSET))
                            .child(action),
                    ),
            )
            .into_any_element(),
        None => h_flex()
            .w_full()
            .items_center()
            .justify_center()
            .child(message)
            .into_any_element(),
    };
    accessibility::element(control)
        .aria_label(aria_message)
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .gap(rems(layout::SPACE_12))
        .py(rems(layout::SPACE_48))
        .bg(tokens.background)
        .child(icon)
        .child(sentence)
}

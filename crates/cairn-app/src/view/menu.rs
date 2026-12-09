// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Shortcut announcement for registered controls.

use crate::shell::accessibility::{self, ControlElement, KeyControl};
use gpui_kit::gpui::StatefulInteractiveElement as _;

pub(crate) fn announce_shortcut(element: ControlElement, control: &KeyControl) -> ControlElement {
    let shortcuts = accessibility::shortcuts_for(control.element);
    if shortcuts.is_empty() {
        return element;
    }
    element.aria_keyshortcuts(shortcuts.join(", "))
}

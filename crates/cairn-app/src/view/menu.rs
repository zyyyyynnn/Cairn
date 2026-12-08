// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Popup menu construction from resolved entries.

use crate::app::{CairnApp, layout};
use crate::shell::accessibility::{self, ControlElement, KeyControl};
use crate::shell::assets::RADIO_DOT_ICON_PATH;
use crate::shell::command_groups::GroupCommand;
use crate::shell::theme::ShellTokens;
use gpui_kit::assets::IconName as AssetIconName;
use gpui_kit::base::motion::Presence;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, IconName, Side, Sizable as _, h_flex};
use gpui_kit::gpui::*;
use std::rc::Rc;

pub type MenuSelectHandler = Rc<dyn Fn(&mut CairnApp, &mut Window, &mut Context<'_, CairnApp>)>;

pub struct MenuEntry {
    pub label: SharedString,
    pub checked: bool,
    pub radio: bool,
    pub disabled: bool,
    pub action: Option<Box<dyn Action>>,
    pub command: Option<GroupCommand>,
    pub on_select: Option<MenuSelectHandler>,
    pub hint: Option<Box<dyn Action>>,
    pub submenu: Option<Entity<PopupMenu>>,
    pub trailing: MenuTrailing,
    pub separates: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuTrailing {
    #[default]
    None,
    Loading,
    Download,
    Restart,
}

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
            let a11y_label = label.clone();
            let entity = view.clone();
            let trailing = entry.trailing;
            let disabled = entry.disabled;
            let command = entry.command.expect("a trailing row owns a command");
            menu.item(
                PopupMenuItem::element(move |window, cx| {
                    let tokens = ShellTokens::current(cx);
                    let (badge_bg, badge_fg) = if disabled {
                        (tokens.muted, tokens.muted_foreground)
                    } else {
                        (tokens.badge, tokens.badge_foreground)
                    };
                    let (badge_id, indicator): (SharedString, AnyElement) = match trailing {
                        MenuTrailing::Loading => (
                            SharedString::new_static("help-update-badge-loading"),
                            Spinner::new()
                                .icon(IconName::LoaderCircle)
                                .xsmall()
                                .color(badge_fg)
                                .into_any_element(),
                        ),
                        MenuTrailing::Download => (
                            SharedString::new_static("help-update-badge-download"),
                            Icon::new(AssetIconName::Download)
                                .xsmall()
                                .text_color(badge_fg)
                                .into_any_element(),
                        ),
                        MenuTrailing::Restart => (
                            SharedString::new_static("help-update-badge-restart"),
                            Icon::new(AssetIconName::RotateCcw)
                                .xsmall()
                                .text_color(badge_fg)
                                .into_any_element(),
                        ),
                        MenuTrailing::None => unreachable!(),
                    };
                    let presence = Presence::new(ElementId::Name(badge_id), true)
                        .transition(cairn_ui::motion::enter(cairn_ui::motion::TOAST, cx))
                        .sample(window, cx);
                    let badge = div()
                        .size(rems(layout::MENU_BADGE_SIZE))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .bg(badge_bg)
                        .opacity(presence.progress)
                        .child(indicator);
                    h_flex()
                        .flex_1()
                        .min_w(px(0.))
                        .gap_3()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(row_label.clone()),
                        )
                        .child(badge)
                })
                .accessibility_label(a11y_label)
                .disabled(disabled)
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| this.run_group_command(command, window, cx));
                }),
            )
        } else if let Some(submenu) = entry.submenu.clone() {
            menu.item(PopupMenuItem::submenu(label, submenu).disabled(entry.disabled))
        } else if let Some(on_select) = entry.on_select.clone() {
            let entity = view.clone();
            let item = entry_item(entry, label);
            menu.item(item.on_click(move |_, window, cx| {
                entity.update(cx, |this, cx| on_select(this, window, cx));
            }))
        } else {
            match (&entry.action, entry.command) {
                (Some(action), _) => {
                    if entry.radio && entry.checked {
                        menu.item(entry_item(entry, label).action(action.boxed_clone()))
                    } else {
                        menu.menu_with_check_and_disabled(
                            label,
                            entry.checked,
                            action.boxed_clone(),
                            entry.disabled,
                        )
                    }
                }
                (None, Some(command)) => {
                    let entity = view.clone();
                    let mut item = entry_item(entry, label);
                    if let Some(hint) = entry.hint.as_ref() {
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

pub(crate) fn entry_item(entry: &MenuEntry, label: SharedString) -> PopupMenuItem {
    let mut item = PopupMenuItem::new(label)
        .checked(entry.checked)
        .disabled(entry.disabled);
    if entry.radio && entry.checked {
        item = item.icon(Icon::default().path(RADIO_DOT_ICON_PATH));
    }
    item
}

pub(crate) fn announce_shortcut(element: ControlElement, control: &KeyControl) -> ControlElement {
    let shortcuts = accessibility::shortcuts_for(control.element);
    if shortcuts.is_empty() {
        return element;
    }
    element.aria_keyshortcuts(shortcuts.join(", "))
}

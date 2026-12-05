// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! The notification-area icon and its menu.
//!
//! The tray belongs to the thread that created it and its menu handles are neither `Send` nor
//! `Sync`, so the handles live in a thread-local slot: [`init_with_i18n`] fills it, [`set_language_with_i18n`]
//! rewrites the rows in place. A process the shell gives no icon (or a test thread) runs every
//! operation as a no-op.

use crate::shell::i18n::I18nManager;
use std::cell::RefCell;
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

const MENU_KEYS: [&str; 5] = [
    "tray_show",
    "tray_search",
    "tray_settings",
    "tray_check_updates",
    "tray_exit",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrayCommand {
    Toggle,
    Show,
    Search,
    Settings,
    CheckUpdates,
    Exit,
}

thread_local! {
    static MENU_ITEMS: RefCell<Option<[MenuItem; 5]>> = const { RefCell::new(None) };
}

static COMMAND_SENDER: OnceLock<UnboundedSender<TrayCommand>> = OnceLock::new();
static COMMAND_RECEIVER: Mutex<Option<UnboundedReceiver<TrayCommand>>> = Mutex::new(None);

fn send_command(command: TrayCommand) {
    let Some(sender) = COMMAND_SENDER.get() else {
        tracing::warn!(?command, "tray command channel is not initialized");
        return;
    };
    if sender.send(command).is_err() {
        tracing::warn!("tray command receiver has stopped");
    }
}

pub(crate) fn init_command_channel() {
    if COMMAND_SENDER.get().is_some() {
        return;
    }
    let (command_tx, command_rx) = tokio::sync::mpsc::unbounded_channel();
    if COMMAND_SENDER.set(command_tx).is_ok()
        && let Ok(mut receiver) = COMMAND_RECEIVER.lock()
    {
        *receiver = Some(command_rx);
    }
}

pub(crate) fn take_command_receiver() -> Option<UnboundedReceiver<TrayCommand>> {
    COMMAND_RECEIVER.lock().ok()?.take()
}

pub(crate) fn labels_with_i18n(i18n: &I18nManager) -> [String; 5] {
    MENU_KEYS.map(|key| i18n.get_text(key))
}

pub(crate) fn request_toggle() {
    send_command(TrayCommand::Toggle);
}

pub(crate) fn request_show_command() {
    send_command(TrayCommand::Show);
}

pub(crate) fn init_with_i18n(i18n: &I18nManager) -> Option<TrayIcon> {
    init_command_channel();
    let menu = Menu::new();
    let [
        show_text,
        search_text,
        settings_text,
        check_updates_text,
        exit_text,
    ] = labels_with_i18n(i18n);
    let show = MenuItem::new(show_text, true, None);
    let search = MenuItem::new(search_text, true, None);
    let settings = MenuItem::new(settings_text, true, None);
    let check_updates = MenuItem::new(check_updates_text, true, None);
    let exit = MenuItem::new(exit_text, true, None);
    let _ = menu.append(&show);
    let _ = menu.append(&search);
    let _ = menu.append(&settings);
    let _ = menu.append(&check_updates);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&exit);

    let show_id = show.id().clone();
    let search_id = search.id().clone();
    let settings_id = settings.id().clone();
    let check_updates_id = check_updates.id().clone();
    let exit_id = exit.id().clone();
    tray_icon::menu::MenuEvent::set_event_handler(Some(Arc::new(
        move |event: tray_icon::menu::MenuEvent| {
            if event.id == show_id {
                send_command(TrayCommand::Show);
            } else if event.id == search_id {
                send_command(TrayCommand::Search);
            } else if event.id == settings_id {
                send_command(TrayCommand::Settings);
            } else if event.id == check_updates_id {
                send_command(TrayCommand::CheckUpdates);
            } else if event.id == exit_id {
                send_command(TrayCommand::Exit);
            }
        },
    )));
    tray_icon::TrayIconEvent::set_event_handler(Some(|event: tray_icon::TrayIconEvent| {
        if matches!(
            event,
            tray_icon::TrayIconEvent::Click {
                button: tray_icon::MouseButton::Left,
                ..
            } | tray_icon::TrayIconEvent::DoubleClick { .. }
        ) {
            send_command(TrayCommand::Show);
        }
    }));

    const ICON_BYTES: &[u8] = include_bytes!("../../../../assets/icons/cairn-32.rgba");
    let icon = Icon::from_rgba(ICON_BYTES.to_vec(), 32, 32).ok()?;
    let tray = TrayIconBuilder::new()
        .with_tooltip("Cairn")
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .build()
        .ok()?;

    MENU_ITEMS.with(|items| {
        *items.borrow_mut() = Some([show, search, settings, check_updates, exit]);
    });
    Some(tray)
}

pub(crate) fn set_update_item_state(label: &str, enabled: bool) {
    MENU_ITEMS.with(|items| {
        if let Some([_, _, _, check_updates, _]) = &*items.borrow() {
            check_updates.set_text(label);
            check_updates.set_enabled(enabled);
        }
    });
}

pub(crate) fn set_language_with_i18n(i18n: &I18nManager) {
    let [
        show_text,
        search_text,
        settings_text,
        check_updates_text,
        exit_text,
    ] = labels_with_i18n(i18n);
    MENU_ITEMS.with(|items| {
        if let Some([show, search, settings, check_updates, exit]) = &*items.borrow() {
            show.set_text(show_text);
            search.set_text(search_text);
            settings.set_text(settings_text);
            check_updates.set_text(check_updates_text);
            exit.set_text(exit_text);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{MENU_ITEMS, MENU_KEYS, TrayCommand, labels_with_i18n, set_update_item_state};
    use crate::app::{CairnApp, WindowLifecycle, window_activation::TestWindowActivation};
    use crate::shell::command_groups::MenuGroup;
    use crate::shell::i18n::I18nManager;
    use crate::shell::settings::{LANGUAGE_EN_US, LANGUAGE_ZH_CN};
    use crate::shell::update::{ReleaseInfo, UpdateState};
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::gpui::{AppContext as _, WindowOptions};
    use std::rc::Rc;
    use tray_icon::menu::MenuItem;

    #[test]
    fn every_tray_row_has_a_message_in_both_locales() {
        let zh_i18n = I18nManager::new(LANGUAGE_ZH_CN);
        let en_i18n = I18nManager::new(LANGUAGE_EN_US);
        let zh = labels_with_i18n(&zh_i18n);
        let en = labels_with_i18n(&en_i18n);
        for (index, key) in MENU_KEYS.iter().enumerate() {
            assert_ne!(zh[index], *key, "{key} falls back to its id in zh-CN");
            assert_ne!(en[index], *key, "{key} falls back to its id in en-US");
            assert!(!zh[index].trim().is_empty(), "{key} is blank in zh-CN");
            assert!(!en[index].trim().is_empty(), "{key} is blank in en-US");
        }
        assert_ne!(zh, en, "the tray would read the same in every language");
        for label in zh.iter().chain(en.iter()) {
            assert!(
                !label.contains('…'),
                "tray command uses an ellipsis: {label}"
            );
            assert!(
                !label.contains("..."),
                "tray command uses an ellipsis: {label}"
            );
        }
    }

    #[test]
    fn update_item_state_updates_the_native_menu_item() {
        let items = std::array::from_fn(|_| MenuItem::new("", true, None));
        MENU_ITEMS.with(|slot| *slot.borrow_mut() = Some(items));

        set_update_item_state("Download and install", false);

        MENU_ITEMS.with(|slot| {
            let items = slot.borrow();
            let [_, _, _, check_updates, _] = items.as_ref().expect("tray menu items exist");
            assert_eq!(check_updates.text(), "Download and install");
            assert!(!check_updates.is_enabled());
        });
        MENU_ITEMS.with(|slot| *slot.borrow_mut() = None);
    }

    #[test]
    fn show_command_restores_a_hidden_window() {
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let activation = Rc::new(TestWindowActivation::new());
            let (handle, app) = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    ..WindowOptions::default()
                },
                cx,
                |window, cx| {
                    cx.new(|cx| CairnApp::new_with_test_activation(window, cx, activation.clone()))
                },
            )
            .expect("tray test window opens");

            handle
                .update(cx, |_, window, cx| {
                    app.update(cx, |app, cx| {
                        app.hide_to_tray(cx);
                        assert_eq!(app.lifecycle, WindowLifecycle::Hidden);
                        assert_eq!(activation.hide_count(), 1);

                        app.handle_tray_command(TrayCommand::Show, window, cx);
                        assert_eq!(app.lifecycle, WindowLifecycle::Visible);
                        assert_eq!(activation.show_count(), 1);

                        activation.set_foreground(false);
                        app.handle_tray_command(TrayCommand::Toggle, window, cx);
                        assert_eq!(activation.show_count(), 2);

                        app.handle_tray_command(TrayCommand::Toggle, window, cx);
                        assert_eq!(app.lifecycle, WindowLifecycle::Hidden);
                        assert_eq!(activation.hide_count(), 2);
                    });
                })
                .expect("window update succeeds");
            cx.quit();
        });
    }

    #[test]
    fn an_exiting_window_is_never_shown_from_tray() {
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let activation = Rc::new(TestWindowActivation::new());
            let (handle, app) = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    ..WindowOptions::default()
                },
                cx,
                |window, cx| {
                    cx.new(|cx| CairnApp::new_with_test_activation(window, cx, activation.clone()))
                },
            )
            .expect("tray test window opens");

            handle
                .update(cx, |_, window, cx| {
                    app.update(cx, |app, cx| {
                        app.lifecycle = WindowLifecycle::Exiting;
                        app.show_from_tray(window, cx);
                        assert_eq!(app.lifecycle, WindowLifecycle::Exiting);
                        assert_eq!(activation.show_count(), 0);
                    });
                })
                .expect("window update succeeds");
            cx.quit();
        });
    }

    #[test]
    fn modal_dialog_blocks_background_tray_commands() {
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let (handle, app) = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    ..WindowOptions::default()
                },
                cx,
                |window, cx| cx.new(|cx| CairnApp::new(window, cx)),
            )
            .expect("tray test window opens");

            handle
                .update(cx, |_, window, cx| {
                    window.open_dialog(cx, |dialog, _, _| dialog.title("Tray test"));
                    window.draw(cx).clear(cx);
                    app.update(cx, |app, cx| {
                        app.handle_tray_command(TrayCommand::Search, window, cx);
                        assert!(!app.query.search_focus.is_focused(window));

                        app.handle_tray_command(TrayCommand::Settings, window, cx);
                        assert!(app.open_group_menu.is_none());

                        app.update_state = UpdateState::Available(ReleaseInfo {
                            version: "999.0.0".into(),
                            setup_url: "https://github.com/zyyyyynnn/Cairn/releases/download/v999.0.0/CairnSetup.exe".into(),
                            sums_url: "https://github.com/zyyyyynnn/Cairn/releases/download/v999.0.0/SHA256SUMS.txt".into(),
                        });
                        app.handle_tray_command(TrayCommand::CheckUpdates, window, cx);
                        assert!(matches!(app.update_state, UpdateState::Available(_)));
                    });
                    assert!(window.has_active_dialog(cx));
                })
                .expect("window update succeeds");
            cx.quit();
        });
    }

    #[test]
    fn modal_sheet_blocks_background_tray_commands() {
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let (handle, app) = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    ..WindowOptions::default()
                },
                cx,
                |window, cx| cx.new(|cx| CairnApp::new(window, cx)),
            )
            .expect("tray test window opens");

            handle
                .update(cx, |_, window, cx| {
                    window.open_sheet(cx, |sheet, _, _| sheet.title("Tray sheet"));
                    window.draw(cx).clear(cx);
                    app.update(cx, |app, cx| {
                        app.handle_tray_command(TrayCommand::Search, window, cx);
                        assert!(!app.query.search_focus.is_focused(window));
                        app.handle_tray_command(TrayCommand::Settings, window, cx);
                        assert!(app.open_group_menu.is_none());
                    });
                    assert!(window.has_active_sheet(cx));
                })
                .expect("window update succeeds");
            cx.quit();
        });
    }

    #[test]
    fn settings_command_opens_the_settings_group() {
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let (handle, app) = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    ..WindowOptions::default()
                },
                cx,
                |window, cx| cx.new(|cx| CairnApp::new(window, cx)),
            )
            .expect("tray test window opens");

            handle
                .update(cx, |_, window, cx| {
                    app.update(cx, |app, cx| {
                        app.handle_tray_command(TrayCommand::Settings, window, cx);
                    });
                    assert_eq!(
                        app.read(cx).open_group_menu.as_ref().map(|menu| menu.group),
                        Some(MenuGroup::Settings)
                    );
                })
                .expect("window update succeeds");
            cx.quit();
        });
    }
}

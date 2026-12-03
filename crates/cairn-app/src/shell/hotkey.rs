// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! The global summon hotkey (UI-08).

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

pub(crate) struct GlobalHotkey {
    _manager: GlobalHotKeyManager,
}

fn default_hotkey() -> HotKey {
    HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space)
}

pub(crate) fn register() -> Result<GlobalHotkey, String> {
    let manager = GlobalHotKeyManager::new().map_err(|err| format!("hotkey manager: {err}"))?;
    let hotkey = default_hotkey();
    let id = hotkey.id();
    manager
        .register(hotkey)
        .map_err(|err| format!("register Ctrl+Alt+Space: {err}"))?;
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if event.id == id && event.state == HotKeyState::Pressed {
            crate::shell::tray::request_toggle();
        }
    }));
    Ok(GlobalHotkey { _manager: manager })
}

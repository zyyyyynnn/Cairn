// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Foreground shortcut-chord pressed state polling for keycap hints.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutState {
    Idle,
    Modifier,
    Key,
    Both,
}

#[cfg(windows)]
fn chord_virtual_keys(chord: &str) -> Option<(u16, u16)> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VK_CONTROL, VK_LEFT, VK_MENU, VK_OEM_5, VK_RIGHT,
    };

    match chord {
        "Alt+←" => Some((VK_MENU.0, VK_LEFT.0)),
        "Alt+→" => Some((VK_MENU.0, VK_RIGHT.0)),
        "Ctrl+\\" => Some((VK_CONTROL.0, VK_OEM_5.0)),
        "Ctrl+F" | "Ctrl+T" | "Ctrl+W" | "Ctrl+I" | "Ctrl+B" | "Ctrl+U" | "Ctrl+R" => {
            Some((VK_CONTROL.0, u16::from(chord.as_bytes()[5])))
        }
        _ => None,
    }
}

/// Reads only the displayed chord while the current process owns the foreground window.
#[cfg(windows)]
pub fn shortcut_state(chord: &str) -> ShortcutState {
    use windows::Win32::UI::{
        Input::KeyboardAndMouse::GetAsyncKeyState,
        WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };

    let Some((modifier, key)) = chord_virtual_keys(chord) else {
        return ShortcutState::Idle;
    };
    let mut owner = 0u32;
    // SAFETY: `GetForegroundWindow` returns the current foreground HWND (or null) and `owner` is a live writable `u32`.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut owner)) };
    if owner != std::process::id() {
        return ShortcutState::Idle;
    }
    // SAFETY: Both arguments are valid Win32 virtual-key codes.
    let down = |vk: u16| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
    match (down(modifier), down(key)) {
        (false, false) => ShortcutState::Idle,
        (true, false) => ShortcutState::Modifier,
        (false, true) => ShortcutState::Key,
        (true, true) => ShortcutState::Both,
    }
}

#[cfg(not(windows))]
pub fn shortcut_state(_chord: &str) -> ShortcutState {
    ShortcutState::Idle
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn supported_chords_map_to_virtual_keys() {
        assert!(chord_virtual_keys("Ctrl+F").is_some());
        assert!(chord_virtual_keys("Alt+←").is_some());
        assert!(chord_virtual_keys("Ctrl+\\").is_some());
        assert!(chord_virtual_keys("Unknown").is_none());
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Message-only window that lets a second launch ask the running instance to show itself
//! without touching that process's window behind its lifecycle state.

use std::sync::OnceLock;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, FindWindowExW, HWND_MESSAGE, PostMessageW, RegisterClassW,
    RegisterWindowMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW,
};
use windows::core::PCWSTR;

const WAKE_WINDOW_CLASS: &str = "Cairn.SingleInstance.Wake";
const WAKE_MESSAGE_NAME: &str = "Cairn.SingleInstance.Show";

static WAKE_MESSAGE: OnceLock<u32> = OnceLock::new();

unsafe extern "system" fn wake_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if WAKE_MESSAGE.get() == Some(&message) {
        let _ = crate::shell::tray::request_show_command();
        return LRESULT(0);
    }
    // SAFETY: the window procedure forwards every unrelated message to the default handler.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn wake_message() -> Option<u32> {
    if let Some(message) = WAKE_MESSAGE.get() {
        return Some(*message);
    }
    let name: Vec<u16> = WAKE_MESSAGE_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `name` is null-terminated for the duration of the call.
    let message = unsafe { RegisterWindowMessageW(PCWSTR(name.as_ptr())) };
    (message != 0).then(|| {
        let _ = WAKE_MESSAGE.set(message);
        message
    })
}

pub(crate) fn install_wake_window() -> bool {
    let Some(_message) = wake_message() else {
        tracing::warn!("single-instance wake message is unavailable");
        return false;
    };
    let class_name: Vec<u16> = WAKE_WINDOW_CLASS
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: the module handle is owned by this process and the class name is null-terminated.
    let Ok(module) = (unsafe { GetModuleHandleW(None) }) else {
        tracing::warn!("single-instance wake window has no module handle");
        return false;
    };
    let class = WNDCLASSW {
        lpfnWndProc: Some(wake_proc),
        hInstance: HINSTANCE(module.0),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: `class` and `class_name` stay alive for the registration call.
    if unsafe { RegisterClassW(&class) } == 0 {
        tracing::warn!("single-instance wake window class could not be registered");
        return false;
    }
    // SAFETY: the class is registered, the name is null-terminated, and the window has no owner.
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(HINSTANCE(module.0)),
            None,
        )
    };
    match window {
        Ok(hwnd) if !hwnd.0.is_null() => true,
        _ => {
            tracing::warn!("single-instance wake window could not be created");
            false
        }
    }
}

pub(crate) fn request_existing_show() -> bool {
    let Some(message) = wake_message() else {
        return false;
    };
    let class_name: Vec<u16> = WAKE_WINDOW_CLASS
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `class_name` is null-terminated and the lookup is read-only.
    let Ok(hwnd) = (unsafe {
        FindWindowExW(
            Some(HWND_MESSAGE),
            None,
            PCWSTR(class_name.as_ptr()),
            PCWSTR::null(),
        )
    }) else {
        return false;
    };
    if hwnd.0.is_null() {
        return false;
    }
    // SAFETY: `hwnd` belongs to the running Cairn instance and `message` is registered above.
    unsafe { PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0)).is_ok() }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use gpui_kit::gpui::Window;
use std::rc::Rc;

#[cfg(test)]
use std::cell::Cell;

#[cfg(windows)]
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, IsIconic, IsWindow, IsWindowVisible, SW_HIDE,
        SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    },
};

pub(crate) trait WindowActivation {
    fn hide(&self);
    fn show(&self);
    fn is_visible_and_foreground(&self) -> bool;
}

pub(crate) struct SystemWindowActivation {
    #[cfg(windows)]
    hwnd: HWND,
}

impl SystemWindowActivation {
    pub(crate) fn from_window(window: &Window) -> Self {
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};

            let handle = HasWindowHandle::window_handle(window).expect("native window handle");
            let RawWindowHandle::Win32(handle) = handle.as_raw() else {
                panic!("Cairn requires a Win32 window");
            };
            Self {
                hwnd: HWND(handle.hwnd.get() as *mut _),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = window;
            Self {}
        }
    }
}

impl WindowActivation for SystemWindowActivation {
    #[cfg(windows)]
    fn hide(&self) {
        if !self.is_live() {
            return;
        }
        // SAFETY: `hwnd` was captured from this view's `Window` and `IsWindow` reports it live.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        super::trim_working_set();
    }

    #[cfg(windows)]
    fn show(&self) {
        if !self.is_live() {
            return;
        }
        // SAFETY: `hwnd` was captured from this view's `Window` and `IsWindow` reports it live.
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            } else if !IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_SHOW);
            }
            let _ = BringWindowToTop(self.hwnd);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    #[cfg(windows)]
    fn is_visible_and_foreground(&self) -> bool {
        if !self.is_live() {
            return false;
        }
        // SAFETY: `hwnd` was captured from this view's `Window` and both queries only read its state.
        unsafe { IsWindowVisible(self.hwnd).as_bool() && GetForegroundWindow() == self.hwnd }
    }

    #[cfg(not(windows))]
    fn hide(&self) {}

    #[cfg(not(windows))]
    fn show(&self) {}

    #[cfg(not(windows))]
    fn is_visible_and_foreground(&self) -> bool {
        false
    }
}

#[cfg(windows)]
impl SystemWindowActivation {
    fn is_live(&self) -> bool {
        // SAFETY: `IsWindow` only reads the handle table and never dereferences `hwnd`.
        unsafe { IsWindow(Some(self.hwnd)).as_bool() }
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct TestWindowActivation {
    visible: Cell<bool>,
    foreground: Cell<bool>,
    hide_count: Cell<usize>,
    show_count: Cell<usize>,
}

#[cfg(test)]
impl TestWindowActivation {
    pub(crate) fn new() -> Self {
        Self {
            visible: Cell::new(true),
            foreground: Cell::new(true),
            hide_count: Cell::new(0),
            show_count: Cell::new(0),
        }
    }

    pub(crate) fn set_foreground(&self, foreground: bool) {
        self.foreground.set(foreground);
    }

    pub(crate) fn hide_count(&self) -> usize {
        self.hide_count.get()
    }

    pub(crate) fn show_count(&self) -> usize {
        self.show_count.get()
    }
}

#[cfg(test)]
impl WindowActivation for TestWindowActivation {
    fn hide(&self) {
        self.visible.set(false);
        self.foreground.set(false);
        self.hide_count.set(self.hide_count.get() + 1);
    }

    fn show(&self) {
        self.visible.set(true);
        self.foreground.set(true);
        self.show_count.set(self.show_count.get() + 1);
    }

    fn is_visible_and_foreground(&self) -> bool {
        self.visible.get() && self.foreground.get()
    }
}

pub(crate) type SharedWindowActivation = Rc<dyn WindowActivation>;

#[cfg(all(test, windows))]
mod windows_tests {
    use super::{SystemWindowActivation, WindowActivation as _};
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, RegisterClassW,
        WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW,
    };
    use windows::core::PCWSTR;

    const CLASS_NAME: &str = "CairnWindowActivationTest";

    unsafe extern "system" fn test_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: the test window forwards every message to the default handler.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    fn create_message_window() -> HWND {
        let class_name = crate::win32::to_wide_literal(CLASS_NAME);
        // SAFETY: a null module name asks for this process's own module, which is loaded.
        let module = unsafe { GetModuleHandleW(None) }.expect("test module handle");
        let class = WNDCLASSW {
            lpfnWndProc: Some(test_proc),
            hInstance: HINSTANCE(module.0),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        // SAFETY: the class is registered once per process and the name stays alive for the call.
        let atom = unsafe { RegisterClassW(&class) };
        assert_ne!(atom, 0, "test window class registers");
        // SAFETY: the class is registered, the name is null-terminated, and the owner is a constant.
        let hwnd = unsafe {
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
        }
        .expect("message-only test window");
        assert!(!hwnd.0.is_null());
        hwnd
    }

    #[test]
    fn a_cached_handle_stops_acting_once_its_window_is_destroyed() {
        let hwnd = create_message_window();
        let activation = SystemWindowActivation { hwnd };

        assert!(
            !activation.is_visible_and_foreground(),
            "a message-only window is never visible or foreground"
        );
        activation.show();
        activation.hide();
        assert!(!activation.is_visible_and_foreground());

        // SAFETY: `hwnd` names the test window created above and is destroyed once.
        unsafe { DestroyWindow(hwnd) }.expect("test window destroys");

        assert!(
            !activation.is_visible_and_foreground(),
            "a destroyed handle must not report a window state"
        );
        activation.show();
        activation.hide();
        assert!(!activation.is_visible_and_foreground());
    }
}

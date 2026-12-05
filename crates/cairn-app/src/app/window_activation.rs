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
        BringWindowToTop, GetForegroundWindow, IsIconic, IsWindowVisible, SW_HIDE, SW_RESTORE,
        SW_SHOW, SetForegroundWindow, ShowWindow,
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
        // SAFETY: `hwnd` is the exact window handle captured from this view's `Window`.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        super::trim_working_set();
    }

    #[cfg(windows)]
    fn show(&self) {
        // SAFETY: `hwnd` is the exact window handle captured from this view's `Window`.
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
        // SAFETY: `hwnd` is the exact window handle captured from this view's `Window`.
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

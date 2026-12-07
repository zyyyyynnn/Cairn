// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Clipboard text read/write over the Win32 clipboard.

use super::log_failed;

#[cfg(windows)]
const CF_UNICODETEXT: u32 = 13;

pub fn set_clipboard_text(text: &str) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    {
        use windows::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows::Win32::System::Memory::{
            GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
        };

        let u16_chars: Vec<u16> = crate::win32::to_wide_literal(text);
        let bytes_len = u16_chars.len() * 2;

        // SAFETY: OpenClipboard opens the clipboard for the current process.
        unsafe {
            if OpenClipboard(None).is_err() {
                return Err("Failed to open clipboard".into());
            }

            log_failed("empty clipboard", &EmptyClipboard());

            use windows::Win32::Foundation::GlobalFree;
            let h_mem = GlobalAlloc(GMEM_MOVEABLE, bytes_len);
            let h_val = match h_mem {
                Ok(h) => h,
                Err(err) => {
                    log_failed("close clipboard", &CloseClipboard());
                    return Err(format!("Failed to allocate clipboard memory: {err}").into());
                }
            };
            let ptr = GlobalLock(h_val) as *mut u16;
            if ptr.is_null() {
                log_failed("free clipboard memory", &GlobalFree(Some(h_val)));
                log_failed("close clipboard", &CloseClipboard());
                return Err("Failed to lock clipboard memory".into());
            }
            std::ptr::copy_nonoverlapping(u16_chars.as_ptr(), ptr, u16_chars.len());
            log_failed("unlock clipboard memory", &GlobalUnlock(h_val));
            if let Err(err) = SetClipboardData(
                CF_UNICODETEXT,
                Some(windows::Win32::Foundation::HANDLE(h_val.0)),
            ) {
                log_failed("free clipboard memory", &GlobalFree(Some(h_val)));
                log_failed("close clipboard", &CloseClipboard());
                return Err(format!("Failed to set clipboard data: {err}").into());
            }

            log_failed("close clipboard", &CloseClipboard());
        }
    }
    Ok(())
}

pub fn copy_lines(lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    log_failed("copy lines", &set_clipboard_text(&lines.join("\r\n")));
}

pub fn get_clipboard_text() -> Option<String> {
    #[cfg(windows)]
    {
        use windows::Win32::System::DataExchange::{
            CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        };
        use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};

        // SAFETY: OpenClipboard and GetClipboardData for CF_UNICODETEXT format.
        unsafe {
            if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() {
                return None;
            }
            if OpenClipboard(None).is_err() {
                return None;
            }
            let res = (|| {
                let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
                let h_global = windows::Win32::Foundation::HGLOBAL(handle.0);
                let ptr = GlobalLock(h_global) as *const u16;
                if ptr.is_null() {
                    return None;
                }
                let mut len = 0;
                while *ptr.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                let text = String::from_utf16_lossy(slice);
                log_failed("unlock clipboard memory", &GlobalUnlock(h_global));
                Some(text)
            })();
            log_failed("close clipboard", &CloseClipboard());
            res
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

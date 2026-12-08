// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Clipboard text read/write over the Win32 clipboard.

use super::log_failed;

#[cfg(windows)]
const CF_UNICODETEXT: u32 = 13;

#[cfg(windows)]
struct ClipboardGuard;

#[cfg(windows)]
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: the guard is created only after a successful OpenClipboard.
        unsafe {
            log_failed(
                "close clipboard",
                &windows::Win32::System::DataExchange::CloseClipboard(),
            );
        }
    }
}

#[cfg(windows)]
fn unlock_global(handle: windows::Win32::Foundation::HGLOBAL) -> Result<(), String> {
    use windows::Win32::System::Memory::GlobalUnlock;

    // SAFETY: `handle` is a live global allocation owned by the caller.
    match unsafe { GlobalUnlock(handle) } {
        Ok(()) => Ok(()),
        Err(error) if error.code().0 == 0 => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

pub fn set_clipboard_text(text: &str) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    {
        use windows::Win32::System::DataExchange::{
            EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock};

        let u16_chars: Vec<u16> = crate::win32::to_wide_literal(text);
        let bytes_len = u16_chars.len() * 2;

        // SAFETY: OpenClipboard opens the clipboard for the current process.
        unsafe {
            if OpenClipboard(None).is_err() {
                let error = "Failed to open clipboard";
                tracing::warn!("{error}");
                return Err(error.into());
            }
            let _guard = ClipboardGuard;

            if let Err(error) = EmptyClipboard() {
                tracing::warn!("empty clipboard failed: {error}");
                return Err(format!("Failed to empty clipboard: {error}").into());
            }

            use windows::Win32::Foundation::GlobalFree;
            let h_mem = GlobalAlloc(GMEM_MOVEABLE, bytes_len);
            let h_val = match h_mem {
                Ok(h) => h,
                Err(err) => {
                    tracing::warn!("allocate clipboard memory failed: {err}");
                    return Err(format!("Failed to allocate clipboard memory: {err}").into());
                }
            };
            let ptr = GlobalLock(h_val) as *mut u16;
            if ptr.is_null() {
                tracing::warn!("lock clipboard memory failed");
                log_failed("free clipboard memory", &GlobalFree(Some(h_val)));
                return Err("Failed to lock clipboard memory".into());
            }
            std::ptr::copy_nonoverlapping(u16_chars.as_ptr(), ptr, u16_chars.len());
            if let Err(error) = unlock_global(h_val) {
                tracing::warn!("unlock clipboard memory failed: {error}");
                log_failed("free clipboard memory", &GlobalFree(Some(h_val)));
                return Err(format!("Failed to unlock clipboard memory: {error}").into());
            }
            if let Err(err) = SetClipboardData(
                CF_UNICODETEXT,
                Some(windows::Win32::Foundation::HANDLE(h_val.0)),
            ) {
                tracing::warn!("set clipboard data failed: {err}");
                log_failed("free clipboard memory", &GlobalFree(Some(h_val)));
                return Err(format!("Failed to set clipboard data: {err}").into());
            }
        }
    }
    Ok(())
}

pub fn copy_lines(lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    if let Err(error) = set_clipboard_text(&lines.join("\r\n")) {
        tracing::warn!("copy lines to clipboard failed: {error}");
    }
}

pub fn get_clipboard_text() -> Option<String> {
    #[cfg(windows)]
    {
        use windows::Win32::System::DataExchange::GetClipboardData;
        use windows::Win32::System::Memory::GlobalLock;

        // SAFETY: OpenClipboard and GetClipboardData for CF_UNICODETEXT format.
        unsafe {
            use windows::Win32::System::DataExchange::{IsClipboardFormatAvailable, OpenClipboard};

            if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() {
                return None;
            }
            if OpenClipboard(None).is_err() {
                tracing::warn!("open clipboard for read failed");
                return None;
            }
            let _guard = ClipboardGuard;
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
            if let Err(error) = unlock_global(h_global) {
                tracing::warn!("unlock clipboard memory failed: {error}");
            }
            Some(text)
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

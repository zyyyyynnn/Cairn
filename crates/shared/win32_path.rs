// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::path::Path;

pub(crate) fn normalized_dos_path(raw: &str) -> String {
    raw.replace('/', "\\")
        .trim_start_matches(r"\\?\")
        .to_lowercase()
}

pub(crate) fn expand_long_dos_path(path: &Path) -> std::io::Result<String> {
    use windows_sys::Win32::Storage::FileSystem::{GetFullPathNameW, GetLongPathNameW};

    let raw_wide = crate::win32_wide::to_wide_path_nul(path);
    let mut full_buf = vec![0u16; 32_768];
    let full_len = loop {
        // SAFETY: `raw_wide` is NUL-terminated and `full_buf` is writable for its full length.
        let len = unsafe {
            GetFullPathNameW(
                raw_wide.as_ptr(),
                full_buf.len() as u32,
                full_buf.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        };
        if len == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if (len as usize) < full_buf.len() {
            break len as usize;
        }
        full_buf.resize(len as usize + 1, 0);
    };
    full_buf[full_len] = 0;

    let mut long_buf = vec![0u16; full_len.max(32_768) + 1];
    let long_len = loop {
        // SAFETY: `full_buf` is NUL-terminated at `full_len` and `long_buf` is writable.
        let len = unsafe {
            GetLongPathNameW(
                full_buf.as_ptr(),
                long_buf.as_mut_ptr(),
                long_buf.len() as u32,
            )
        };
        if len == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if (len as usize) < long_buf.len() {
            break len as usize;
        }
        long_buf.resize(len as usize + 1, 0);
    };

    Ok(normalized_dos_path(&String::from_utf16_lossy(
        &long_buf[..long_len],
    )))
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Subprocess property and content extraction library for `CairnWorker.exe`.

pub(crate) mod detector;

#[cfg(windows)]
pub(crate) mod win32_wide {
    include!("../../shared/win32_wide.rs");
}

#[cfg(windows)]
pub(crate) mod win32_path {
    include!("../../shared/win32_path.rs");
}
pub(crate) mod extractor;
pub mod property_extract;
pub mod runner;

#[cfg(windows)]
pub(crate) fn call_wide_path_api<F>(mut call: F) -> std::io::Result<Vec<u16>>
where
    F: FnMut(*mut u16, u32) -> u32,
{
    let mut buf = vec![0u16; 32_768];
    loop {
        let len = call(buf.as_mut_ptr(), buf.len() as u32);
        if len == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if (len as usize) < buf.len() {
            buf.truncate(len as usize);
            return Ok(buf);
        }
        buf.resize(len as usize + 1, 0);
    }
}

#[cfg(windows)]
pub(crate) fn validate_opened_path(
    file: &std::fs::File,
    path: &std::path::Path,
) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    };

    let expected = crate::win32_path::expand_long_dos_path(path)?;
    let handle = file.as_raw_handle();
    // SAFETY: `handle` remains owned by `file` for the call, and the buffer passed to the
    // closure is writable for its full length.
    let actual_units = call_wide_path_api(|buf_ptr, buf_len| unsafe {
        GetFinalPathNameByHandleW(
            handle,
            buf_ptr,
            buf_len,
            FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
        )
    })?;
    let actual = crate::win32_path::normalized_dos_path(&String::from_utf16_lossy(&actual_units));
    if actual != expected {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("opened path {actual} does not match expected {expected}"),
        ));
    }
    Ok(())
}

pub(crate) fn enter_background_mode() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, PROCESS_MODE_BACKGROUND_BEGIN, SetPriorityClass,
        };
        // SAFETY: `GetCurrentProcess()` returns the current process pseudo-handle, which is always
        // valid for `SetPriorityClass` with `PROCESS_MODE_BACKGROUND_BEGIN`.
        if unsafe { SetPriorityClass(GetCurrentProcess(), PROCESS_MODE_BACKGROUND_BEGIN) } == 0 {
            let error = std::io::Error::last_os_error();
            tracing::warn!(
                error = %error,
                error_code = error.raw_os_error().unwrap_or_default(),
                "failed to enter background priority mode"
            );
        }
    }
}

#[cfg(test)]
mod test_support {
    #[cfg(windows)]
    pub(crate) fn short_path_for_test(path: &std::path::Path) -> std::path::PathBuf {
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

        let raw_wide: Vec<u16> = crate::win32_wide::to_wide_path_nul(path);
        // SAFETY: `raw_wide` is NUL-terminated and the buffer passed to the closure is writable
        // for its full length.
        match crate::call_wide_path_api(|buf_ptr, buf_len| unsafe {
            GetShortPathNameW(raw_wide.as_ptr(), buf_ptr, buf_len)
        }) {
            Ok(units) => std::path::PathBuf::from(String::from_utf16_lossy(&units)),
            Err(_) => path.to_path_buf(),
        }
    }
}

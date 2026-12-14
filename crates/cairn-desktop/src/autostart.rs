// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Per-user Windows sign-in autostart registration under `HKCU\...\Run`.

use cairn_protocol::product::{AUTOSTART_FLAG, AUTOSTART_RUN_KEY, AUTOSTART_VALUE_NAME};
use std::{io, path::Path};

fn command(exe: &Path) -> String {
    format!("\"{}\" {AUTOSTART_FLAG}", exe.display())
}

#[cfg(windows)]
struct OwnedRegKey(windows::Win32::System::Registry::HKEY);

#[cfg(windows)]
impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        // SAFETY: `self.0` is an open registry key handle owned exclusively by this guard.
        let _ = unsafe { windows::Win32::System::Registry::RegCloseKey(self.0) };
    }
}

#[cfg(windows)]
fn win32_io_error(code: windows::Win32::Foundation::WIN32_ERROR) -> io::Error {
    io::Error::from_raw_os_error(code.0 as i32)
}

#[cfg(windows)]
pub fn enabled() -> io::Result<bool> {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::PCWSTR;

    let subkey = crate::win32::to_wide_literal(AUTOSTART_RUN_KEY);
    let value_name = crate::win32::to_wide_literal(AUTOSTART_VALUE_NAME);
    let mut byte_len = 0u32;
    // SAFETY: `subkey` and `value_name` are NUL-terminated UTF-16 buffers; null data queries required byte length.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value_name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut byte_len),
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if status != ERROR_SUCCESS {
        return Err(win32_io_error(status));
    }

    let unit_len = (byte_len as usize).div_ceil(std::mem::size_of::<u16>());
    let mut wide = vec![0u16; unit_len.max(1)];
    let mut read_bytes = (wide.len() * std::mem::size_of::<u16>()) as u32;
    // SAFETY: `wide` is writable for `read_bytes` bytes and properly aligned for UTF-16 output.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value_name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(wide.as_mut_ptr().cast()),
            Some(&mut read_bytes),
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if status != ERROR_SUCCESS {
        return Err(win32_io_error(status));
    }

    let end = wide
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(wide.len());
    let stored = String::from_utf16_lossy(&wide[..end]);
    Ok(stored.eq_ignore_ascii_case(&command(&std::env::current_exe()?)))
}

#[cfg(not(windows))]
pub fn enabled() -> io::Result<bool> {
    Ok(false)
}

#[cfg(windows)]
pub fn set_enabled(enabled: bool) -> io::Result<()> {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCreateKeyExW,
        RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
    };
    use windows::core::PCWSTR;

    let subkey = crate::win32::to_wide_literal(AUTOSTART_RUN_KEY);
    let value_name = crate::win32::to_wide_literal(AUTOSTART_VALUE_NAME);

    if enabled {
        let mut handle = HKEY::default();
        // SAFETY: `subkey` is NUL-terminated UTF-16 and `handle` receives the opened/created key.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut handle,
                None,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(win32_io_error(status));
        }
        let key = OwnedRegKey(handle);
        let value_wide = crate::win32::to_wide_literal(&command(&std::env::current_exe()?));
        // SAFETY: `value_wide` is an initialized UTF-16 slice whose byte representation matches `REG_SZ`.
        let value_bytes = unsafe {
            std::slice::from_raw_parts(
                value_wide.as_ptr().cast::<u8>(),
                std::mem::size_of_val(value_wide.as_slice()),
            )
        };
        // SAFETY: `key.0` is open with `KEY_SET_VALUE`, `value_name` is NUL-terminated, and `value_bytes` is NUL-terminated UTF-16.
        let status = unsafe {
            RegSetValueExW(
                key.0,
                PCWSTR(value_name.as_ptr()),
                None,
                REG_SZ,
                Some(value_bytes),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(win32_io_error(status));
        }
        Ok(())
    } else {
        let mut handle = HKEY::default();
        // SAFETY: `subkey` is NUL-terminated UTF-16 and `handle` receives the opened key.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                None,
                KEY_SET_VALUE,
                &mut handle,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if status != ERROR_SUCCESS {
            return Err(win32_io_error(status));
        }
        let key = OwnedRegKey(handle);
        // SAFETY: `key.0` is open with `KEY_SET_VALUE` and `value_name` is NUL-terminated UTF-16.
        let status = unsafe { RegDeleteValueW(key.0, PCWSTR(value_name.as_ptr())) };
        if status == ERROR_FILE_NOT_FOUND || status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(win32_io_error(status))
        }
    }
}

#[cfg(not(windows))]
pub fn set_enabled(_enabled: bool) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_command_quotes_the_path_and_requests_a_hidden_start() {
        assert_eq!(
            command(Path::new(r"C:\Program Files\搜索\Cairn.exe")),
            r#""C:\Program Files\搜索\Cairn.exe" --autostart"#
        );
    }
}

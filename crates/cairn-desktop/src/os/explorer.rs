// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#[cfg(windows)]
use super::to_wide_path;
#[cfg(windows)]
use crate::win32::{WIN32_ERROR_USER_CANCELLED, win32_code_from_hresult};
#[cfg(windows)]
use windows::Win32::Foundation::HWND;
#[cfg(windows)]
use windows::Win32::System::Com::CoTaskMemFree;
#[cfg(windows)]
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW, SHOP_FILEPATH, SHObjectProperties,
    SHOpenFolderAndSelectItems, SHParseDisplayName, ShellExecuteExW,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
#[cfg(windows)]
use windows::core::{PCWSTR, init_sta};

#[derive(Debug)]
pub enum OpenFileError {
    InvalidPath,
    NotFound,
    AccessDenied,
    Failed(String),
}

impl std::fmt::Display for OpenFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPath => f.write_str("invalid path to open"),
            Self::NotFound => f.write_str("item not found"),
            Self::AccessDenied => f.write_str("access denied"),
            Self::Failed(detail) => write!(f, "failed to open item: {detail}"),
        }
    }
}

impl std::error::Error for OpenFileError {}

pub fn open_file(path: &str) -> Result<(), OpenFileError> {
    if path.trim().is_empty() || path.contains('\0') {
        return Err(OpenFileError::InvalidPath);
    }
    std::fs::metadata(path).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => OpenFileError::NotFound,
        std::io::ErrorKind::PermissionDenied => OpenFileError::AccessDenied,
        _ => OpenFileError::Failed(err.to_string()),
    })?;
    shell_execute(path)
}

fn shell_execute(target: &str) -> Result<(), OpenFileError> {
    #[cfg(windows)]
    {
        let _sta = init_sta().map_err(|err| OpenFileError::Failed(err.to_string()))?;
        let wide_target: Vec<u16> = to_wide_path(target);
        let wide_verb: Vec<u16> = crate::win32::to_wide_literal("open");

        let mut exec_info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_FLAG_NO_UI,
            hwnd: HWND(std::ptr::null_mut()),
            lpVerb: PCWSTR(wide_verb.as_ptr()),
            lpFile: PCWSTR(wide_target.as_ptr()),
            lpParameters: PCWSTR(std::ptr::null()),
            lpDirectory: PCWSTR(std::ptr::null()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };

        // SAFETY: ShellExecuteExW called with valid null-terminated paths and size.
        let ok = unsafe { ShellExecuteExW(&mut exec_info) };
        if let Err(err) = ok {
            if win32_code_from_hresult(err.code().0) == Some(WIN32_ERROR_USER_CANCELLED) {
                return Ok(());
            }
            return Err(OpenFileError::Failed(err.to_string()));
        }
    }
    Ok(())
}

pub fn open_folder_and_select(path: &str) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    {
        if path.trim().is_empty() || path.contains('\0') {
            return Err("invalid path for Explorer selection".into());
        }
        struct PidlGuard(*mut windows::Win32::UI::Shell::Common::ITEMIDLIST);
        impl Drop for PidlGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    // SAFETY: `self.0` was allocated by `SHParseDisplayName` via COM task memory.
                    unsafe { CoTaskMemFree(Some(self.0.cast())) };
                }
            }
        }

        let _sta = init_sta().map_err(|err| format!("init_sta: {err}"))?;
        let wide_path = to_wide_path(path);
        let mut pidl = std::ptr::null_mut();
        // SAFETY: `wide_path` is null-terminated; `pidl` is freed by `PidlGuard`.
        unsafe { SHParseDisplayName(PCWSTR(wide_path.as_ptr()), None, &mut pidl, 0, None) }
            .map_err(|err| format!("Failed to resolve path in Shell: {err}"))?;
        let pidl = PidlGuard(pidl);
        if pidl.0.is_null() {
            return Err("Shell returned null item ID list".into());
        }
        // SAFETY: `pidl.0` is a valid full PIDL owned for the duration of the synchronous call.
        if let Err(err) = unsafe { SHOpenFolderAndSelectItems(pidl.0, None, 0) } {
            if win32_code_from_hresult(err.code().0) == Some(WIN32_ERROR_USER_CANCELLED) {
                return Ok(());
            }
            return Err(format!("Failed to highlight file in Explorer: {err}").into());
        }
    }
    Ok(())
}

pub fn show_properties_dialog(path: &str) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    {
        let _sta = init_sta().map_err(|err| format!("init_sta: {err}"))?;
        let wide_path = to_wide_path(path);
        // SAFETY: `wide_path` is null-terminated and outlives the synchronous call, which
        // blocks until the property sheet is dismissed.
        let shown = unsafe {
            SHObjectProperties(
                None,
                SHOP_FILEPATH,
                PCWSTR(wide_path.as_ptr()),
                PCWSTR::null(),
            )
        };
        if !shown.as_bool() {
            return Err("Failed to display properties dialog".into());
        }
    }
    Ok(())
}

pub fn open_url(url: &str) -> Result<(), Box<dyn std::error::Error>> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("refusing to open non-HTTP URL".into());
    }
    shell_execute(url)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{OpenFileError, open_file};

    #[test]
    fn open_file_rejects_invalid_or_missing_paths_before_shell_execute() {
        let invalid = open_file("").expect_err("empty path must be rejected");
        assert!(matches!(invalid, OpenFileError::InvalidPath), "{invalid}");
        let missing = open_file("Cairn file that does not exist.txt")
            .expect_err("missing path must be rejected");
        assert!(matches!(missing, OpenFileError::NotFound), "{missing}");
    }
}

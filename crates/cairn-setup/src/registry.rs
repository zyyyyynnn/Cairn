// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! One adapter for the HKLM reads shared by setup start-up and the uninstaller.

use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, REG_ROUTINE_FLAGS, REG_SAM_FLAGS,
    RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};

pub(crate) fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    value.encode_wide().chain(std::iter::once(0)).collect()
}

/// # Safety
///
/// `ptr` must point to a null-terminated UTF-16 string that stays valid for the call.
pub(crate) unsafe fn pwstr_to_string(ptr: *const u16) -> String {
    let mut length = 0usize;
    // SAFETY: caller guarantees `ptr` is null-terminated; the scan stops at the terminator.
    while unsafe { *ptr.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: the `length` code units before the terminator are initialized caller memory.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, length) })
}

pub(crate) fn subkeys(base: &str, view: REG_SAM_FLAGS) -> Result<Vec<String>, u32> {
    let base_wide = wide(std::ffi::OsStr::new(base));
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: `base_wide` is null-terminated and lives for the call; `key` is a stack out-parameter.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            base_wide.as_ptr(),
            0,
            KEY_READ | view,
            &raw mut key,
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(Vec::new());
    }
    if status != ERROR_SUCCESS {
        return Err(status);
    }

    let mut names = Vec::new();
    let mut index = 0;
    loop {
        let mut name = [0u16; 256];
        let mut length = name.len() as u32;
        // SAFETY: `name` is a stack buffer of `length` UTF-16 units; the call fills it and
        // reports the written length back through `length`.
        let status = unsafe {
            RegEnumKeyExW(
                key,
                index,
                name.as_mut_ptr(),
                &raw mut length,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status != ERROR_SUCCESS {
            // SAFETY: `key` was opened by this function and is closed exactly once here.
            unsafe {
                let _ = RegCloseKey(key);
            }
            return Err(status);
        }
        names.push(String::from_utf16_lossy(&name[..length as usize]));
        index += 1;
    }
    // SAFETY: `key` was opened by this function and is closed exactly once here.
    unsafe {
        let _ = RegCloseKey(key);
    }
    Ok(names)
}

pub(crate) fn read_hklm_string(
    subkey: &str,
    value: &str,
    flags: REG_ROUTINE_FLAGS,
) -> Result<Option<String>, u32> {
    let subkey_wide = wide(std::ffi::OsStr::new(subkey));
    let value_wide = wide(std::ffi::OsStr::new(value));
    let mut size = 0u32;
    // SAFETY: both paths are null-terminated, and a null data buffer asks the API for the
    // required byte count in `size`.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey_wide.as_ptr(),
            value_wide.as_ptr(),
            flags,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut size,
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS && status != ERROR_MORE_DATA {
        return Err(status);
    }
    if size == 0 {
        return Ok(Some(String::new()));
    }

    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    let mut written = size;
    // SAFETY: `buffer` owns the reported byte capacity, and `written` bounds the write.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey_wide.as_ptr(),
            value_wide.as_ptr(),
            flags,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &raw mut written,
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(status);
    }
    let length = (written as usize / 2).saturating_sub(1).min(buffer.len());
    Ok(Some(String::from_utf16_lossy(&buffer[..length])))
}

pub(crate) fn optional_subkey_value(
    subkey: &str,
    value: &str,
    result: Result<Option<String>, u32>,
) -> Option<String> {
    match result {
        Ok(value) => value,
        Err(code) => {
            tracing::warn!(subkey, value, code, "skipping an unreadable registry value");
            None
        }
    }
}

pub(crate) fn user_profiles() -> Result<Vec<(String, PathBuf)>, String> {
    const PROFILE_LIST: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";
    let mut profiles = Vec::new();
    for sid in subkeys(PROFILE_LIST, KEY_WOW64_64KEY).map_err(|code| code.to_string())? {
        let subkey = format!(r"{PROFILE_LIST}\{sid}");
        let Some(path) = optional_subkey_value(
            &subkey,
            "ProfileImagePath",
            read_hklm_string(
                &subkey,
                "ProfileImagePath",
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            ),
        ) else {
            continue;
        };
        let path = PathBuf::from(path);
        if !is_local_profile(&path) || !path.is_dir() {
            continue;
        }
        if !profiles
            .iter()
            .any(|(existing, _): &(String, PathBuf)| existing.eq_ignore_ascii_case(&sid))
        {
            profiles.push((sid, path));
        }
    }
    Ok(profiles)
}

fn is_local_profile(path: &Path) -> bool {
    use std::path::{Component, Prefix};

    matches!(
        path.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    )
}

#[cfg(test)]
mod tests {
    use super::{is_local_profile, optional_subkey_value};
    use std::path::Path;

    #[test]
    fn unreadable_unrelated_values_are_skipped() {
        for code in [5, 16387, 234] {
            assert_eq!(
                optional_subkey_value("unrelated", "DisplayName", Err(code)),
                None
            );
        }
        assert_eq!(
            optional_subkey_value("unrelated", "DisplayName", Ok(Some("Cairn".to_string()))),
            Some("Cairn".to_string())
        );
    }

    #[test]
    fn only_local_profile_paths_are_accepted() {
        assert!(is_local_profile(Path::new(r"C:\Users\Alice")));
        assert!(!is_local_profile(Path::new(
            r"\\server\share\Profiles\Alice"
        )));
        assert!(!is_local_profile(Path::new(r"Profiles\Alice")));
    }
}

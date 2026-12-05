// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! One adapter for the HKLM reads shared by setup start-up and the uninstaller.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, REG_ROUTINE_FLAGS, REG_SAM_FLAGS,
    RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};
use windows::core::PCWSTR;

pub(crate) fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    value.encode_wide().chain(std::iter::once(0)).collect()
}

pub(crate) fn subkeys(base: &str, view: REG_SAM_FLAGS) -> Result<Vec<String>, u32> {
    let base_wide = wide(std::ffi::OsStr::new(base));
    let mut key = HKEY::default();
    // SAFETY: `base_wide` is null-terminated and lives for the call; `key` is a stack out-parameter.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(base_wide.as_ptr()),
            None,
            KEY_READ | view,
            &mut key,
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(Vec::new());
    }
    if status != ERROR_SUCCESS {
        return Err(status.0);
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
                Some(windows::core::PWSTR(name.as_mut_ptr())),
                &mut length,
                None,
                None,
                None,
                None,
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
            return Err(status.0);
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
    let mut buffer = [0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: `buffer` holds the reported byte capacity; the call writes at most that many bytes
    // and updates `size` to the written size including the terminator.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey_wide.as_ptr()),
            PCWSTR(value_wide.as_ptr()),
            flags,
            None,
            Some(buffer.as_mut_ptr() as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(status.0);
    }
    let length = (size as usize / 2).saturating_sub(1);
    Ok(Some(String::from_utf16_lossy(
        &buffer[..length.min(buffer.len())],
    )))
}

pub(crate) fn user_profiles() -> Result<Vec<(String, PathBuf)>, String> {
    const PROFILE_LIST: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";
    let mut profiles = Vec::new();
    for sid in subkeys(PROFILE_LIST, KEY_WOW64_64KEY).map_err(|code| code.to_string())? {
        let subkey = format!(r"{PROFILE_LIST}\{sid}");
        let Some(path) = read_hklm_string(
            &subkey,
            "ProfileImagePath",
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
        )
        .map_err(|code| code.to_string())?
        else {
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
    use super::is_local_profile;
    use std::path::Path;

    #[test]
    fn only_local_profile_paths_are_accepted() {
        assert!(is_local_profile(Path::new(r"C:\Users\Alice")));
        assert!(!is_local_profile(Path::new(
            r"\\server\share\Profiles\Alice"
        )));
        assert!(!is_local_profile(Path::new(r"Profiles\Alice")));
    }
}

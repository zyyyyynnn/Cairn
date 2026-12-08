// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! One adapter for the HKLM reads shared by setup start-up and the uninstaller.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::platform::handles::OwnedHkey;
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS,
    ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_READ, KEY_SET_VALUE,
    KEY_WOW64_64KEY, REG_EXPAND_SZ, REG_ROUTINE_FLAGS, REG_SAM_FLAGS, REG_SZ, RRF_RT_REG_EXPAND_SZ,
    RRF_RT_REG_SZ, RegDeleteTreeW, RegDeleteValueW, RegEnumKeyExW, RegGetValueW, RegQueryValueExW,
    RegSetValueExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};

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
    let key = match OwnedHkey::open(HKEY_LOCAL_MACHINE, base, KEY_READ | view) {
        Ok(key) => key,
        Err(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => return Ok(Vec::new()),
        Err(code) => return Err(code),
    };

    let mut names = Vec::new();
    let mut index = 0;
    loop {
        let mut name = [0u16; 256];
        let mut length = name.len() as u32;
        // SAFETY: `name` is a stack buffer of `length` UTF-16 units; the call fills it and
        // reports the written length back through `length`.
        let status = unsafe {
            RegEnumKeyExW(
                key.raw(),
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
            return Err(status);
        }
        names.push(String::from_utf16_lossy(&name[..length as usize]));
        index += 1;
    }
    Ok(names)
}

const MAX_REGISTRY_STRING_BYTES: usize = 256 * 1024;

pub(crate) fn read_hklm_string(
    subkey: &str,
    value: &str,
    flags: REG_ROUTINE_FLAGS,
) -> Result<Option<String>, u32> {
    let Some(subkey_wide) = crate::win32_wide::to_wide_os_nul_checked(std::ffi::OsStr::new(subkey))
    else {
        return Err(ERROR_INVALID_PARAMETER);
    };
    let Some(value_wide) = crate::win32_wide::to_wide_os_nul_checked(std::ffi::OsStr::new(value))
    else {
        return Err(ERROR_INVALID_PARAMETER);
    };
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

    for _ in 0..4 {
        if size as usize > MAX_REGISTRY_STRING_BYTES {
            return Err(ERROR_MORE_DATA);
        }
        let mut buffer = vec![0u16; (size as usize).div_ceil(size_of::<u16>()).max(1)];
        let mut written = (buffer.len() * size_of::<u16>()) as u32;
        // SAFETY: `buffer` owns `written` bytes of writable allocation matching `&raw mut written`.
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
        if status == ERROR_SUCCESS {
            let length = (written as usize / size_of::<u16>()).min(buffer.len());
            let text = String::from_utf16_lossy(&buffer[..length]);
            return Ok(Some(text.trim_end_matches('\0').to_string()));
        }
        if status != ERROR_MORE_DATA || written <= size {
            return Err(status);
        }
        size = written;
    }
    Err(ERROR_MORE_DATA)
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

const ENVIRONMENT_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";

pub(crate) fn remove_hklm_key_tree(subkey: &str) -> Result<(), String> {
    let subkey = crate::win32_wide::to_wide_os_nul_checked(OsStr::new(subkey))
        .ok_or_else(|| "registry path contains an embedded NUL".to_string())?;
    // SAFETY: `subkey` is a null-terminated registry path under `HKEY_LOCAL_MACHINE`.
    let status = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, subkey.as_ptr()) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    Err(format!("RegDeleteTreeW failed: {status:?}"))
}

pub(crate) fn remove_machine_path_entry(install_dir: &Path) -> Result<(), String> {
    let opened = match OwnedHkey::open(
        HKEY_LOCAL_MACHINE,
        ENVIRONMENT_KEY,
        KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY,
    ) {
        Ok(key) => key,
        Err(ERROR_FILE_NOT_FOUND) => return Ok(()),
        Err(code) => return Err(format!("RegOpenKeyExW failed: {code:?}")),
    };
    (|| -> Result<(), String> {
        let mut value_type = REG_SZ;
        let mut size = 0u32;
        // SAFETY: querying value length with `None` buffer on the open `key`.
        let status = unsafe {
            RegQueryValueExW(
                opened.raw(),
                windows_sys::core::w!("Path"),
                std::ptr::null(),
                &raw mut value_type,
                std::ptr::null_mut(),
                &raw mut size,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if status != ERROR_SUCCESS {
            return Err(format!("RegQueryValueExW failed: {status:?}"));
        }
        let mut buffer = Vec::new();
        let mut read = size;
        let mut status = ERROR_MORE_DATA;
        for _ in 0..4 {
            if size as usize > MAX_REGISTRY_STRING_BYTES {
                return Err(format!(
                    "RegQueryValueExW value exceeds {MAX_REGISTRY_STRING_BYTES} bytes"
                ));
            }
            buffer = vec![0u16; (size as usize).div_ceil(size_of::<u16>()).max(1)];
            read = (buffer.len() * size_of::<u16>()) as u32;
            // SAFETY: `buffer` owns `read` bytes of writable allocation matching `&raw mut read`.
            status = unsafe {
                RegQueryValueExW(
                    opened.raw(),
                    windows_sys::core::w!("Path"),
                    std::ptr::null(),
                    &raw mut value_type,
                    buffer.as_mut_ptr().cast(),
                    &raw mut read,
                )
            };
            if status != ERROR_MORE_DATA || read <= size {
                break;
            }
            size = read;
        }
        if status != ERROR_SUCCESS {
            return Err(format!("RegQueryValueExW failed: {status:?}"));
        }
        let length = (read as usize / 2).min(buffer.len());
        let current = String::from_utf16_lossy(&buffer[..length]);
        let current = current.trim_end_matches('\0');

        let Some(replacement) = path_without_entry(current, install_dir) else {
            return Ok(());
        };
        let write_type = if value_type == REG_EXPAND_SZ {
            REG_EXPAND_SZ
        } else {
            REG_SZ
        };
        let replacement = crate::win32_wide::to_wide_os_nul_checked(OsStr::new(&replacement))
            .ok_or_else(|| "PATH value contains an embedded NUL".to_string())?;
        // SAFETY: `replacement` is a contiguous initialized `[u16]` slice, valid to view as `len * 2` bytes.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                replacement.as_ptr() as *const u8,
                replacement.len() * size_of::<u16>(),
            )
        };
        // SAFETY: `key` is open with `KEY_SET_VALUE` and `bytes` is a NUL-terminated UTF-16 buffer.
        let status = unsafe {
            RegSetValueExW(
                opened.raw(),
                windows_sys::core::w!("Path"),
                0,
                write_type,
                bytes.as_ptr(),
                bytes.len() as u32,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!("RegSetValueExW failed: {status:?}"));
        }
        broadcast_environment_change();
        Ok(())
    })()
}

fn path_without_entry(current: &str, install_dir: &Path) -> Option<String> {
    let install = install_dir
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    if install.is_empty() {
        return None;
    }
    let mut kept = Vec::new();
    let mut changed = false;
    for part in current.split(';') {
        let entry = part
            .trim()
            .trim_matches('"')
            .trim_end_matches(['\\', '/'])
            .to_ascii_lowercase();
        if entry == install {
            changed = true;
        } else {
            kept.push(part.to_string());
        }
    }
    changed.then(|| kept.join(";"))
}

fn broadcast_environment_change() {
    let environment =
        crate::win32_wide::to_wide_os_nul_checked(std::ffi::OsStr::new("Environment"))
            .expect("static environment key name contains no NUL");
    // SAFETY: `environment` is null-terminated and outlives the synchronous `SendMessageTimeoutW` broadcast.
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            environment.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            5000,
            std::ptr::null_mut(),
        );
    }
}

pub(crate) fn remove_autostart_values_for(profiles: &[(String, PathBuf)]) -> Vec<String> {
    let mut failures = Vec::new();
    for (sid, _) in profiles {
        let subkey = format!(r"{sid}\{}", crate::identity::AUTOSTART_RUN_KEY);
        if let Err(error) = remove_run_value(HKEY_USERS, &subkey) {
            failures.push(format!("autostart value for {sid}: {error}"));
        }
    }
    if let Err(error) = remove_run_value(HKEY_CURRENT_USER, crate::identity::AUTOSTART_RUN_KEY) {
        failures.push(format!("autostart value: {error}"));
    }
    failures
}

fn remove_run_value(root: HKEY, subkey: &str) -> Result<(), String> {
    let key = match OwnedHkey::open(root, subkey, KEY_SET_VALUE) {
        Ok(key) => key,
        Err(ERROR_FILE_NOT_FOUND) => return Ok(()),
        Err(code) => return Err(format!("RegOpenKeyExW failed: {code:?}")),
    };
    let value_name = crate::win32_wide::to_wide_os_nul_checked(OsStr::new(
        crate::identity::AUTOSTART_VALUE_NAME,
    ))
    .ok_or_else(|| "autostart value name contains an embedded NUL".to_string())?;
    // SAFETY: `key` is an open registry key with `KEY_SET_VALUE` permission and
    // `value_name` is null-terminated for the call.
    let deleted = unsafe { RegDeleteValueW(key.raw(), value_name.as_ptr()) };
    if deleted != ERROR_SUCCESS && deleted != ERROR_FILE_NOT_FOUND {
        return Err(format!("RegDeleteValueW failed: {deleted:?}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{is_local_profile, optional_subkey_value, path_without_entry};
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
    fn the_machine_path_loses_only_the_install_entry() {
        let install = Path::new(r"C:\Program Files\Cairn");
        assert_eq!(
            path_without_entry(r"C:\Tools;C:\Program Files\Cairn;C:\More", install),
            Some(r"C:\Tools;C:\More".to_string())
        );
        assert_eq!(
            path_without_entry(r#""C:\Program Files\Cairn\";C:\Tools"#, install),
            Some(r"C:\Tools".to_string())
        );
        assert_eq!(
            path_without_entry(r"%SystemRoot%;C:\Program Files\CAIRN", install),
            Some(r"%SystemRoot%".to_string())
        );
        assert_eq!(
            path_without_entry(r"C:\Tools;C:\Program Files\Cairn64", install),
            None
        );
        assert_eq!(path_without_entry(";C:\\Tools", Path::new("")), None);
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

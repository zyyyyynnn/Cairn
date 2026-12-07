// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Owned Win32 handles and the variable-length UTF-16 path query shared by the platform
//! boundaries. Handle owners close on drop; raw values stay behind each owner's constructor
//! and accessor so a handle can neither be forged nor copied out of its guard.
//! `LocalAllocGuard` frees `LocalAlloc`-owned blocks returned by APIs such as
//! `ConvertSidToStringSidW`.

use std::ffi::OsStr;
use std::path::Path;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{SE_FILE_OBJECT, SetSecurityInfo};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSID,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, DELETE, FILE_ATTRIBUTE_TAG_INFO,
    FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FileAttributeTagInfo, FileDispositionInfoEx, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetFinalPathNameByHandleW, OPEN_EXISTING, SYNCHRONIZE,
    SetFileInformationByHandle, VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::Registry::{HKEY, REG_SAM_FLAGS, RegCloseKey, RegOpenKeyExW};
use windows_sys::Win32::System::Services::{CloseServiceHandle, SC_HANDLE};

pub(crate) fn query_utf16_path<F>(mut query: F) -> std::io::Result<Vec<u16>>
where
    F: FnMut(*mut u16, u32) -> u32,
{
    let mut buffer = vec![0u16; 260];
    loop {
        let length = query(buffer.as_mut_ptr(), buffer.len() as u32) as usize;
        if length == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if length < buffer.len() {
            buffer.truncate(length);
            return Ok(buffer);
        }
        buffer.resize(length + 1, 0);
    }
}

pub(crate) struct OwnedHandle(HANDLE);

impl OwnedHandle {
    pub(crate) fn from_raw(handle: HANDLE) -> Self {
        Self(handle)
    }

    pub(crate) fn raw(&self) -> HANDLE {
        self.0
    }

    pub(crate) fn verify(&self, expected: &Path) -> std::io::Result<u32> {
        let attributes = self.staging_attributes()?;
        let buffer = query_utf16_path(|pointer, capacity| {
            // SAFETY: the handle is open and `pointer` is writable for `capacity` code units.
            unsafe {
                GetFinalPathNameByHandleW(
                    self.0,
                    pointer,
                    capacity,
                    FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
                )
            }
        })?;
        let actual = crate::win32_path::normalized_dos_path(&String::from_utf16_lossy(&buffer));
        if actual != crate::win32_path::expand_long_dos_path(expected)? {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "cleanup handle for {} resolved to {}",
                    expected.display(),
                    actual
                ),
            ));
        }
        Ok(attributes)
    }

    pub(crate) fn delete(&self, is_dir: bool) -> std::io::Result<()> {
        // SAFETY: the handle is owned by this guard and the information structure matches the class.
        let ok = unsafe {
            if is_dir {
                let info = FILE_DISPOSITION_INFO_EX {
                    Flags: FILE_DISPOSITION_FLAG_DELETE
                        | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
                        | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
                };
                SetFileInformationByHandle(
                    self.0,
                    FileDispositionInfoEx,
                    (&raw const info).cast(),
                    size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
                )
            } else {
                let info = FILE_DISPOSITION_INFO_EX {
                    Flags: FILE_DISPOSITION_FLAG_DELETE
                        | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
                };
                SetFileInformationByHandle(
                    self.0,
                    FileDispositionInfoEx,
                    (&raw const info).cast(),
                    size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
                )
            }
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    pub(crate) fn staging_attributes(&self) -> std::io::Result<u32> {
        let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
        // SAFETY: the handle is open and `info` is writable storage for the exact structure the class writes.
        if unsafe {
            GetFileInformationByHandleEx(
                self.0,
                FileAttributeTagInfo,
                (&raw mut info).cast(),
                size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(info.FileAttributes)
    }

    pub(crate) fn file_identity(&self) -> std::io::Result<(u32, u32, u32)> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is open and `info` is the structure the call writes.
        if unsafe { GetFileInformationByHandle(self.0, &raw mut info) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }

    pub(crate) fn set_security(&self, owner: PSID, dacl: *mut ACL) -> std::io::Result<()> {
        // SAFETY: the handle is open with WRITE_DAC/WRITE_OWNER; `owner` and `dacl` belong to the
        // live descriptor built by `secure_staging_root`.
        let error = unsafe {
            SetSecurityInfo(
                self.0,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION
                    | DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION,
                owner,
                std::ptr::null_mut(),
                dacl,
                std::ptr::null_mut(),
            )
        };
        if error != ERROR_SUCCESS {
            return Err(std::io::Error::from_raw_os_error(error as i32));
        }
        Ok(())
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: the handle was opened for this guard alone.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub(crate) fn open_cleanup_handle(path: &Path) -> std::io::Result<OwnedHandle> {
    let wide_path = crate::registry::wide(path.as_os_str());
    // SAFETY: `wide_path` is null-terminated and null security attributes select the defaults;
    // the returned handle is owned by the guard.
    let handle = unsafe {
        CreateFileW(
            wide_path.as_ptr(),
            DELETE | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    Ok(OwnedHandle(handle))
}

pub(crate) struct OwnedHkey(HKEY);

impl OwnedHkey {
    pub(crate) fn raw(&self) -> HKEY {
        self.0
    }

    pub(crate) fn open(root: HKEY, subkey: &str, access: REG_SAM_FLAGS) -> Result<Self, u32> {
        let subkey_wide = crate::registry::wide(OsStr::new(subkey));
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: `subkey_wide` is null-terminated and lives for the call; `key` receives the opened handle.
        let status = unsafe { RegOpenKeyExW(root, subkey_wide.as_ptr(), 0, access, &raw mut key) };
        if status != ERROR_SUCCESS {
            return Err(status);
        }
        if key.is_null() {
            return Err(windows_sys::Win32::Foundation::ERROR_INVALID_HANDLE);
        }
        Ok(Self(key))
    }
}

impl Drop for OwnedHkey {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the key was opened by `OwnedHkey::open` for this guard alone.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

pub(crate) struct OwnedScHandle(SC_HANDLE);

impl OwnedScHandle {
    pub(crate) fn from_raw(handle: SC_HANDLE) -> Self {
        Self(handle)
    }

    pub(crate) fn raw(&self) -> SC_HANDLE {
        self.0
    }
}

impl Drop for OwnedScHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle was opened for this guard alone.
            unsafe {
                let _ = CloseServiceHandle(self.0);
            }
        }
    }
}

pub(crate) struct LocalAllocGuard(*mut std::ffi::c_void);

impl LocalAllocGuard {
    pub(crate) fn new(pointer: *mut std::ffi::c_void) -> Self {
        Self(pointer)
    }

    pub(crate) fn as_ptr(&self) -> *mut std::ffi::c_void {
        self.0
    }
}

impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the block was LocalAlloc'd by the producing API and every pointer
            // derived from it is consumed while the guard is still alive.
            unsafe {
                let _ = LocalFree(self.0);
            }
        }
    }
}

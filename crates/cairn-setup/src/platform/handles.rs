// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Gui-only Win32 handle owners: registry keys, service handles, and local allocations.
//! Handle owners close on drop; raw values stay behind each owner's constructor and
//! accessor so a handle can neither be forged nor copied out of its guard.
//! `LocalAllocGuard` frees `LocalAlloc`-owned blocks returned by APIs such as
//! `ConvertSidToStringSidW`.

use std::ffi::OsStr;

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::Security::Authorization::{SE_FILE_OBJECT, SetSecurityInfo};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSID,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
};
use windows_sys::Win32::System::Registry::{HKEY, REG_SAM_FLAGS, RegCloseKey, RegOpenKeyExW};
use windows_sys::Win32::System::Services::{CloseServiceHandle, SC_HANDLE};

impl crate::fs_cleanup::OwnedHandle {
    pub(crate) fn file_identity(&self) -> std::io::Result<(u32, u32, u32)> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is open and `info` is the structure the call writes.
        if unsafe { GetFileInformationByHandle(self.raw(), &raw mut info) } == 0 {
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
                self.raw(),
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

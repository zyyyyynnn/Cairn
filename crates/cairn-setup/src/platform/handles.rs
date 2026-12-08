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
use windows_sys::Win32::System::Registry::{HKEY, REG_SAM_FLAGS, RegCloseKey, RegOpenKeyExW};
use windows_sys::Win32::System::Services::{CloseServiceHandle, SC_HANDLE};

pub(crate) struct OwnedHkey(HKEY);

impl OwnedHkey {
    pub(crate) fn raw(&self) -> HKEY {
        self.0
    }

    pub(crate) fn open(root: HKEY, subkey: &str, access: REG_SAM_FLAGS) -> Result<Self, u32> {
        let Some(subkey_wide) = crate::win32_wide::to_wide_os_nul_checked(OsStr::new(subkey))
        else {
            return Err(windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER);
        };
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
    /// # Safety
    ///
    /// `handle` must be an open SCM/service handle exclusively owned by this guard and safe to
    /// close with `CloseServiceHandle` on drop.
    pub(crate) unsafe fn from_raw(handle: SC_HANDLE) -> Self {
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
    /// # Safety
    ///
    /// `pointer` must be null or a `LocalAlloc`-allocated block exclusively owned by this guard
    /// and safe to release with `LocalFree` on drop.
    pub(crate) unsafe fn new(pointer: *mut std::ffi::c_void) -> Self {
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

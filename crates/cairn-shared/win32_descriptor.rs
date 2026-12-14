// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::PSECURITY_DESCRIPTOR;

pub(crate) struct OwnedDescriptor(PSECURITY_DESCRIPTOR);

impl OwnedDescriptor {
    /// # Safety
    ///
    /// `raw` must be a security descriptor allocated with LocalAlloc by the producing API, or null.
    pub(crate) unsafe fn from_raw(raw: PSECURITY_DESCRIPTOR) -> Self {
        Self(raw)
    }

    pub(crate) fn as_raw(&self) -> PSECURITY_DESCRIPTOR {
        self.0
    }
}

impl Drop for OwnedDescriptor {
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

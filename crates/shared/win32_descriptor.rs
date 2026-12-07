// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::PSECURITY_DESCRIPTOR;

pub(crate) struct OwnedDescriptor(pub(crate) PSECURITY_DESCRIPTOR);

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

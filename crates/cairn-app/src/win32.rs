// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Win32 primitives shared by the shell and the service layer.
//!
//! These live in their own leaf module so neither layer has to depend on the other for a string
//! conversion or an error-code unpacking. The module depends on nothing but `windows`.

#[cfg(windows)]
pub(crate) fn to_wide_literal(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
pub(crate) const WIN32_ERROR_USER_CANCELLED: u32 = 1223;

#[cfg(windows)]
pub(crate) const fn win32_code_from_hresult(code: i32) -> Option<u32> {
    let bits = code as u32;
    let is_failure = bits & 0x8000_0000 != 0;
    let facility = (bits >> 16) & 0x1FFF;
    if is_failure && facility == 7 {
        Some(bits & 0xFFFF)
    } else {
        None
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn an_hresult_from_win32_carries_the_win32_code() {
        assert_eq!(win32_code_from_hresult(0x8007_0005u32 as i32), Some(5));
        assert_eq!(win32_code_from_hresult(0), None);
        assert_eq!(win32_code_from_hresult(0x8004_0000u32 as i32), None);
    }
}

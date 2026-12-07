// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Win32 primitives shared by the shell and the service layer.
//!
//! These live in their own leaf module so neither layer has to depend on the other for a string
//! conversion or an error-code unpacking. The module depends on nothing but `windows`.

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

#[cfg(windows)]
pub(crate) fn local_datetime_from_unix_seconds(sec: i64) -> Option<(u16, u8, u8, u8, u8)> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
    use windows::Win32::System::Time::FileTimeToSystemTime;

    let ticks = (sec as i128 + 11_644_473_600).checked_mul(10_000_000)?;
    if !(0..=u64::MAX as i128).contains(&ticks) {
        return None;
    }
    let ticks = ticks as u64;
    let utc = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut local = FILETIME::default();
    // SAFETY: both pointers reference live FILETIME values; the API only writes the output.
    unsafe { FileTimeToLocalFileTime(&utc, &mut local) }.ok()?;
    let mut system = SYSTEMTIME::default();
    // SAFETY: the local FILETIME is initialized and the output points at a live SYSTEMTIME.
    unsafe { FileTimeToSystemTime(&local, &mut system) }.ok()?;
    Some((
        system.wYear,
        system.wMonth as u8,
        system.wDay as u8,
        system.wHour as u8,
        system.wMinute as u8,
    ))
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

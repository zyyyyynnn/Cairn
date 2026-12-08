// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::path::Path;

pub(crate) const WIDE_PATH_INITIAL_CAPACITY: usize = 512;
pub(crate) const WIDE_PATH_MAX_CAPACITY: usize = 65536;
pub(crate) const WIDE_PATH_MAX_RETRIES: usize = 4;

pub(crate) fn normalized_dos_path(raw: &str) -> String {
    let lower = raw.replace('/', "\\").to_lowercase();
    if let Some(rest) = lower.strip_prefix(r"\\?\unc\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = lower.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        lower
    }
}

pub(crate) fn call_wide_path_api<F>(mut call: F) -> std::io::Result<Vec<u16>>
where
    F: FnMut(*mut u16, u32) -> u32,
{
    let mut buf = vec![0u16; WIDE_PATH_INITIAL_CAPACITY];
    for attempt in 0..=WIDE_PATH_MAX_RETRIES {
        let len = call(buf.as_mut_ptr(), buf.len() as u32) as usize;
        if len == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if len < buf.len() {
            buf.truncate(len);
            return Ok(buf);
        }
        if len > WIDE_PATH_MAX_CAPACITY {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "wide path query returned a length above the supported capacity",
            ));
        }
        if attempt == WIDE_PATH_MAX_RETRIES {
            break;
        }
        buf.resize(len + 1, 0);
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "wide path query did not converge within the retry limit",
    ))
}

fn utf16_string(units: Vec<u16>) -> std::io::Result<String> {
    String::from_utf16(&units).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "path returned by Win32 is not valid UTF-16",
        )
    })
}

pub(crate) fn expand_long_dos_path(path: &Path) -> std::io::Result<String> {
    use windows_sys::Win32::Storage::FileSystem::{GetFullPathNameW, GetLongPathNameW};

    let raw_wide = crate::win32_wide::to_wide_path_nul_checked(path).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "path contains an embedded NUL",
        )
    })?;
    // SAFETY: `raw_wide` is NUL-terminated and the buffer passed to the closure is writable
    // for its full length.
    let full_units = call_wide_path_api(|buf_ptr, buf_len| unsafe {
        GetFullPathNameW(raw_wide.as_ptr(), buf_len, buf_ptr, std::ptr::null_mut())
    })?;
    let full_wide = crate::win32_wide::to_wide_nul(&utf16_string(full_units)?);
    // SAFETY: `full_wide` is NUL-terminated and the buffer passed to the closure is writable
    // for its full length.
    let long_units = call_wide_path_api(|buf_ptr, buf_len| unsafe {
        GetLongPathNameW(full_wide.as_ptr(), buf_ptr, buf_len)
    })?;

    Ok(normalized_dos_path(&utf16_string(long_units)?))
}

#[cfg(test)]
mod tests {
    use super::{WIDE_PATH_INITIAL_CAPACITY, call_wide_path_api, normalized_dos_path};

    #[test]
    fn normalized_dos_path_restores_unc_and_strips_only_one_verbatim_prefix() {
        assert_eq!(
            normalized_dos_path(r"\\?\UNC\Server\Share\Dir"),
            r"\\server\share\dir"
        );
        assert_eq!(normalized_dos_path(r"\\?\C:\Dir"), r"c:\dir");
        assert_eq!(normalized_dos_path(r"C:\Dir"), r"c:\dir");
        assert_eq!(normalized_dos_path(r"\\?\?\C:\Dir"), r"?\c:\dir");
        assert_eq!(
            normalized_dos_path("//?/UNC/Server/Share"),
            r"\\server\share"
        );
        assert_eq!(
            normalized_dos_path(r"\\?\Unc\Server\Share\Dir"),
            r"\\server\share\dir"
        );
    }

    #[test]
    fn call_wide_path_api_retries_with_the_reported_length() {
        let mut calls = 0u32;
        let units = call_wide_path_api(|pointer, capacity| {
            calls += 1;
            if capacity as usize <= WIDE_PATH_INITIAL_CAPACITY {
                return capacity + 8;
            }
            // SAFETY: call_wide_path_api passes a writable buffer of capacity units.
            unsafe {
                *pointer = u16::from(b'a');
                *pointer.add(1) = u16::from(b'b');
            }
            2
        })
        .expect("wide path fits after one retry");
        assert_eq!(units, [u16::from(b'a'), u16::from(b'b')]);
        assert_eq!(calls, 2);
    }

    #[test]
    fn call_wide_path_api_bounds_retries_and_capacity() {
        let mut calls = 0u32;
        let err = call_wide_path_api(|_pointer, capacity| {
            calls += 1;
            capacity
        })
        .expect_err("an unconverging query is refused");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(calls, 5);

        let err = call_wide_path_api(|_pointer, _capacity| 65537)
            .expect_err("an over-capacity query is refused");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }
}

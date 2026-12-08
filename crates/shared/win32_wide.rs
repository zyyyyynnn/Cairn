// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::ffi::OsStr;
use std::path::Path;

pub(crate) fn to_wide_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) fn to_wide_nul_checked(text: &str) -> Option<Vec<u16>> {
    if text.contains('\0') {
        None
    } else {
        Some(to_wide_nul(text))
    }
}

pub(crate) fn to_wide_os_nul_checked(value: &OsStr) -> Option<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;

    let mut units: Vec<u16> = value.encode_wide().collect();
    if units.contains(&0) {
        return None;
    }
    units.push(0);
    Some(units)
}

pub(crate) fn to_wide_path_nul_checked(path: &Path) -> Option<Vec<u16>> {
    match path.to_str() {
        Some(text) => to_wide_nul_checked(text),
        None => to_wide_os_nul_checked(path.as_os_str()),
    }
}

#[cfg(test)]
mod tests {
    use super::{to_wide_nul_checked, to_wide_path_nul_checked};
    use std::path::Path;

    #[test]
    fn checked_wide_conversion_rejects_embedded_nul() {
        assert_eq!(to_wide_nul_checked("ab"), Some(vec![u16::from(b'a'), u16::from(b'b'), 0]));
        assert_eq!(to_wide_nul_checked("a\0b"), None);
        assert_eq!(to_wide_path_nul_checked(Path::new("ab")), Some(vec![u16::from(b'a'), u16::from(b'b'), 0]));
        assert_eq!(to_wide_path_nul_checked(Path::new("a\0b")), None);
    }
}

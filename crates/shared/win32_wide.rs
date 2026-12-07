// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::path::Path;

pub(crate) fn to_wide_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) fn to_wide_path_nul(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    match path.to_str() {
        Some(text) => to_wide_nul(text),
        None => path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect(),
    }
}

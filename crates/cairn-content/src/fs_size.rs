// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Byte sizes of directory trees without following links.

use std::fs;
use std::path::Path;

/// Bytes occupied by every regular file under `dir`, never traversing a reparse point or a
/// symbolic link, so a junction cannot pull a foreign tree (or a cycle) into the total.
pub fn directory_size_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                return 0;
            };
            if is_reparse_or_symlink(&meta) {
                return 0;
            }
            if meta.is_dir() {
                directory_size_bytes(&path)
            } else {
                meta.len()
            }
        })
        .sum()
}

fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

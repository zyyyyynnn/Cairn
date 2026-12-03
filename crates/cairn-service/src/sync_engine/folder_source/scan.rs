// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Folder-root normalization and metadata-to-record projection used while scanning.

use crate::filetime::system_time_to_filetime;
use cairn_core::frn_index::FrnLookup;
use cairn_core::model::{FLAG_REPARSE_POINT, flags_from_win32_attributes};
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
pub(in crate::sync_engine) fn normalize_folder_root_syntax(path: &Path) -> Result<String, String> {
    let raw = path.to_string_lossy().replace('/', "\\");
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("folder source path cannot be empty".to_string());
    }
    let stripped = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    if stripped.starts_with(r"\\") {
        return Err("folder source must be a local drive path".to_string());
    }
    let bytes = stripped.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return Err("folder source must be an absolute drive path".to_string());
    }
    if bytes.len() > 2 && bytes[2] != b'\\' {
        return Err("folder source must be an absolute drive path".to_string());
    }
    let drive = (bytes[0] as char).to_ascii_uppercase();
    let mut candidate = format!("{drive}:{}", &stripped[2..]);
    while candidate.ends_with('\\') && candidate.len() > 2 {
        candidate.pop();
    }
    if candidate.len() == 2 {
        candidate.push('\\');
    }
    let rest = if candidate.len() > 3 {
        &candidate[3..]
    } else {
        ""
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in rest.split('\\').filter(|segment| !segment.is_empty()) {
        match segment {
            "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let mut folded = format!("{drive}:\\");
    if !segments.is_empty() {
        folded.push_str(&segments.join("\\"));
    }
    Ok(folded)
}

/// Normalizes and validates a folder source root.
///
/// Only local drive paths are accepted: UNC shares, device paths, relative paths and reparse-point
/// roots are refused. The returned path is canonical, so `..`, short names and mixed separators
/// resolve to one identity.
pub fn normalize_folder_root(path: &Path) -> Result<(PathBuf, String), String> {
    let candidate = normalize_folder_root_syntax(path)?;

    let probe = Path::new(&candidate);
    let drive = candidate
        .chars()
        .next()
        .map_or('C', |ch| ch.to_ascii_uppercase());
    let root_meta = fs::symlink_metadata(probe)
        .map_err(|err| format!("folder source {} is unreachable: {err}", probe.display()))?;
    if !root_meta.is_dir() {
        return Err(format!(
            "folder source {} is not a directory",
            probe.display()
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if root_meta.file_attributes() & 0x400 != 0 {
            return Err(format!(
                "folder source {} is a reparse point",
                probe.display()
            ));
        }
        ensure_local_drive(drive)?;
    }

    let canonical = fs::canonicalize(probe)
        .map_err(|err| format!("folder source {} is unreachable: {err}", probe.display()))?;
    let canonical = canonical.to_string_lossy();
    let canonical = canonical.strip_prefix(r"\\?\").unwrap_or(&canonical);
    let mut display = canonical.trim_end_matches('\\').to_string();
    if display.len() == 2 {
        display.push('\\');
    }
    Ok((PathBuf::from(&display), display))
}

#[cfg(windows)]
fn ensure_local_drive(drive: char) -> Result<(), String> {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::core::PCWSTR;

    const DRIVE_UNKNOWN: u32 = 0;
    const DRIVE_NO_ROOT_DIR: u32 = 1;
    const DRIVE_REMOTE: u32 = 4;

    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: `root` is a null-terminated "X:\" drive root.
    let kind = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
    if kind == DRIVE_REMOTE || kind == DRIVE_UNKNOWN || kind == DRIVE_NO_ROOT_DIR {
        return Err(format!("folder source drive {drive}: is not a local disk"));
    }
    Ok(())
}

fn stable_record_key(rel_key: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in rel_key.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    if hash == 0 { 1 } else { hash }
}

pub(super) fn next_unique_key(rel_key: &str, lookup: &FrnLookup) -> u64 {
    let mut key = stable_record_key(rel_key);
    while lookup.get(key).is_some() {
        key = key.wrapping_add(0x9E37_79B9_7F4A_7C15);
        if key == 0 {
            key = 1;
        }
    }
    key
}

#[cfg(windows)]
pub(crate) fn metadata_win32_attributes(meta: &Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes()
}

#[cfg(not(windows))]
pub(crate) fn metadata_win32_attributes(meta: &Metadata) -> u32 {
    let mut attrs = 0u32;
    if meta.is_dir() {
        attrs |= cairn_core::WIN32_ATTR_DIRECTORY;
    }
    if meta.file_type().is_symlink() {
        attrs |= cairn_core::WIN32_ATTR_REPARSE_POINT;
    }
    if meta.permissions().readonly() {
        attrs |= cairn_core::WIN32_ATTR_READONLY;
    }
    attrs
}

fn is_reparse_or_symlink(meta: &Metadata, flags: u16) -> bool {
    meta.file_type().is_symlink() || (flags & FLAG_REPARSE_POINT) != 0
}

pub(super) fn metadata_record_fields(meta: &Metadata) -> (u16, bool, bool, u64, i64, i64) {
    let attrs = metadata_win32_attributes(meta);
    let mut flags = flags_from_win32_attributes(attrs);
    let is_dir = meta.is_dir();
    if is_dir {
        flags |= cairn_core::FLAG_DIRECTORY;
    }
    let is_reparse = is_reparse_or_symlink(meta, flags);
    if is_reparse {
        flags |= FLAG_REPARSE_POINT;
    }
    let size = if is_dir { 0 } else { meta.len() };
    let created_ts = system_time_to_filetime(meta.created());
    let modified_ts = system_time_to_filetime(meta.modified());
    (flags, is_dir, is_reparse, size, created_ts, modified_ts)
}

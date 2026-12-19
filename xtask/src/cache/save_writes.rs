// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

fn is_doc_only_fingerprint_directory(dir: &Path, entries: &[fs::DirEntry]) -> bool {
    if dir.file_name().and_then(|name| name.to_str()) != Some("fingerprint") {
        return false;
    }
    let mut has_doc = false;
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("doc-") {
            has_doc = true;
        } else {
            let is_file = entry
                .file_type()
                .map(|kind| kind.is_file())
                .unwrap_or(false);
            if name != "invoked.timestamp" || !is_file {
                return false;
            }
        }
    }
    has_doc
}

fn file_mtime_ms(metadata: &fs::Metadata) -> i64 {
    match metadata.modified() {
        Ok(modified) => match modified.duration_since(UNIX_EPOCH) {
            Ok(duration) => duration.as_millis().min(i64::MAX as u128) as i64,
            Err(error) => -(error.duration().as_millis().min(i64::MAX as u128) as i64),
        },
        Err(_) => 0,
    }
}

fn is_skipped_target_entry(name: &str) -> bool {
    name.starts_with(".cargo-")
        || name == ".forge-fp-scan"
        || name.ends_with(".d")
        || name.starts_with("doc-")
        || matches!(
            name,
            ".cairn-src-manifest.json"
                | ".rustc_info.json"
                | ".rustdoc_fingerprint.json"
                | "CACHEDIR.TAG"
                | "doc"
                | "tmp"
                | "nextest"
                | "incremental"
        )
}

fn has_artifact_writes_since_inner(
    dir: &Path,
    threshold_ms: i64,
    depth: usize,
    seen: &mut HashSet<PathBuf>,
) -> bool {
    let Ok(key) = fs::canonicalize(dir) else {
        return true;
    };
    if !seen.insert(key) {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return true;
    };
    let entries = entries.flatten().collect::<Vec<_>>();
    if is_doc_only_fingerprint_directory(dir, &entries) {
        return false;
    }
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if depth == 0 && is_skipped_target_entry(&name) {
            continue;
        }
        let full = entry.path();
        let Ok(metadata) = fs::metadata(&full) else {
            return true;
        };
        if metadata.is_file() {
            let skip = name.ends_with(".pdb")
                || (dir
                    .file_name()
                    .and_then(|value| value.to_str())
                    .is_some_and(|value| value == "fingerprint")
                    && name.starts_with("doc-"))
                || name == ".rustdoc_fingerprint.json";
            if !skip && file_mtime_ms(&metadata) >= threshold_ms {
                return true;
            }
        } else if metadata.is_dir()
            && has_artifact_writes_since_inner(&full, threshold_ms, depth + 1, seen)
        {
            return true;
        }
    }
    false
}

pub(crate) fn has_target_writes_since(target_dir: &Path, threshold_ms: i64) -> bool {
    if !target_dir.exists() {
        return false;
    }
    let mut profile_dirs = Vec::new();
    let mut scan_failed = false;
    fn collect(dir: &Path, depth: usize, profile_dirs: &mut Vec<PathBuf>, scan_failed: &mut bool) {
        let Ok(entries) = fs::read_dir(dir) else {
            *scan_failed = true;
            return;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_dir() && !file_type.is_symlink() {
                continue;
            }
            let candidate = entry.path();
            let Ok(metadata) = fs::metadata(&candidate) else {
                *scan_failed = true;
                continue;
            };
            if !metadata.is_dir() {
                continue;
            }
            if candidate.join("deps").exists()
                || candidate.join(".fingerprint").exists()
                || candidate.join("build").exists()
            {
                profile_dirs.push(candidate);
            } else if depth < 2 {
                collect(&candidate, depth + 1, profile_dirs, scan_failed);
            }
        }
    }
    collect(target_dir, 0, &mut profile_dirs, &mut scan_failed);
    if scan_failed {
        return true;
    }
    for profile_dir in profile_dirs {
        let mut seen = HashSet::new();
        if has_artifact_writes_since_inner(&profile_dir, threshold_ms, 0, &mut seen) {
            return true;
        }
    }
    false
}

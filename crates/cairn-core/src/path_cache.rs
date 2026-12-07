// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Path reconstruction and directory path memoization cache.
//!
//! Paths move through the system as lossy strings: `strip_long_path_prefix` converts
//! through `to_string_lossy`, so a segment that cannot round-trip through lossy UTF-8
//! conversion is replaced rather than preserved. A lossless path encoding would need
//! an end-to-end `OsStr` rewrite and is deliberately out of scope here.

use crate::arena::NamePool;
use crate::model::FileRecord;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

const MAX_DIRECTORY_CACHE_ENTRIES: usize = 16_384;

pub(crate) const MAX_PATH_DEPTH: usize = 256;

static ROOT_PATHS: std::sync::LazyLock<[Arc<str>; 26]> = std::sync::LazyLock::new(|| {
    std::array::from_fn(|i| {
        let letter = (b'A' + i as u8) as char;
        Arc::from(format!("{letter}:\\"))
    })
});

/// Returns a pre-allocated static `Arc<str>` for standard root drive paths (e.g. `C:\`), avoiding heap allocation.
#[inline]
pub fn root_path_for_drive(drive_letter: char) -> Arc<str> {
    let upper = drive_letter.to_ascii_uppercase();
    if upper.is_ascii_uppercase() {
        let idx = (upper as u8 - b'A') as usize;
        ROOT_PATHS[idx].clone()
    } else {
        Arc::from(format!("{upper}:\\"))
    }
}

/// Extracts the uppercase ASCII drive letter from a path beginning with `X:` (e.g. `C:\...` or `C:`).
#[inline]
pub fn drive_letter_prefix(path: &str) -> Option<char> {
    let bytes = path.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        .then(|| (bytes[0] as char).to_ascii_uppercase())
}

pub fn canonical_path(path: &Path) -> PathBuf {
    if path.is_relative() {
        return lexical_normalize_path(path);
    }
    enum Suffix {
        Normal(std::ffi::OsString),
        ParentDir,
    }
    let mut suffix: Vec<Suffix> = Vec::new();
    let mut current = path.to_path_buf();
    loop {
        if let Ok(resolved) = std::fs::canonicalize(&current) {
            let mut out = strip_long_path_prefix(&resolved);
            for part in suffix.iter().rev() {
                match part {
                    Suffix::Normal(name) => out.push(name),
                    Suffix::ParentDir => {
                        out.pop();
                    }
                }
            }
            return out;
        }
        match current.components().next_back() {
            Some(Component::Normal(name)) => {
                suffix.push(Suffix::Normal(name.to_os_string()));
            }
            Some(Component::ParentDir) => suffix.push(Suffix::ParentDir),
            Some(Component::CurDir) => {}
            _ => return lexical_normalize_path(path),
        }
        if !current.pop() {
            return lexical_normalize_path(path);
        }
    }
}

pub fn lexical_normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir) => {}
                Some(Component::Prefix(_)) => out.push(".."),
                _ => out.push(".."),
            },
            Component::Normal(part) => out.push(part),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

fn strip_long_path_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    PathBuf::from(strip_device_prefix(&text).to_string())
}

pub fn canonical_existing_path(path: &Path) -> std::io::Result<PathBuf> {
    Ok(strip_long_path_prefix(&std::fs::canonicalize(path)?))
}

pub fn canonical_parent_path(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => canonical_path(parent).join(name),
        _ => canonical_path(path),
    }
}

#[inline]
pub(crate) fn is_device_path(path: &str) -> bool {
    path.starts_with(r"\\?\") || path.starts_with(r"\\.\")
}

#[inline]
pub(crate) fn strip_device_prefix(path: &str) -> &str {
    path.strip_prefix(r"\\?\")
        .or_else(|| path.strip_prefix(r"\\.\"))
        .unwrap_or(path)
}

/// Extracts the uppercase ASCII drive letter from an exact mount root (`X:\` or `X:/`).
#[inline]
pub fn drive_letter_of_mount(path: &str) -> Option<char> {
    if path.len() == 3 && matches!(path.as_bytes()[2], b'\\' | b'/') {
        drive_letter_prefix(path)
    } else {
        None
    }
}

/// Normalizes an index source root (drive letter `C:\`, mount point `C:\Mounts\Data`, or folder
/// `D:\Projects`) into an `Arc<str>` ending with `\` while reusing static drive roots when matched.
pub fn normalize_root(root_prefix: &str) -> Arc<str> {
    let trimmed = root_prefix.trim();
    if let Some(drive) = drive_letter_prefix(trimmed)
        && trimmed.as_bytes()[2..]
            .iter()
            .all(|ch| *ch == b'\\' || *ch == b'/')
    {
        return root_path_for_drive(drive);
    }
    if trimmed.is_empty() {
        return Arc::from("");
    }
    let mut normalized = trimmed.replace('/', "\\");
    if !normalized.ends_with('\\') {
        normalized.push('\\');
    }
    Arc::from(normalized.as_str())
}

/// Thread-safe directory path cache mapping directory indices to cached directory paths.
#[derive(Default)]
pub struct DirectoryPathCache {
    cache: RwLock<HashMap<u32, Arc<str>>>,
}

fn read_cache_recovered(
    cache: &RwLock<HashMap<u32, Arc<str>>>,
) -> RwLockReadGuard<'_, HashMap<u32, Arc<str>>> {
    match cache.read() {
        Ok(guard) => guard,
        Err(poison) => {
            drop(poison);
            drop(write_cache_recovered(cache));
            cache
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        }
    }
}

fn write_cache_recovered(
    cache: &RwLock<HashMap<u32, Arc<str>>>,
) -> RwLockWriteGuard<'_, HashMap<u32, Arc<str>>> {
    match cache.write() {
        Ok(guard) => guard,
        Err(poison) => {
            let mut guard = poison.into_inner();
            guard.clear();
            guard.shrink_to_fit();
            cache.clear_poison();
            guard
        }
    }
}

impl DirectoryPathCache {
    pub fn new() -> Self {
        Self {
            cache: RwLock::new(HashMap::new()),
        }
    }

    fn read_guard(&self) -> RwLockReadGuard<'_, HashMap<u32, Arc<str>>> {
        read_cache_recovered(&self.cache)
    }

    fn write_guard(&self) -> RwLockWriteGuard<'_, HashMap<u32, Arc<str>>> {
        write_cache_recovered(&self.cache)
    }

    /// Clears the path cache (e.g. after USN rename or directory moves) and frees memory.
    pub fn clear(&self) {
        let mut lock = self.write_guard();
        lock.clear();
        lock.shrink_to_fit();
    }

    /// Returns estimated heap bytes held by the map table and cached `Arc<str>` payloads.
    pub fn allocated_bytes(&self) -> usize {
        let lock = self.read_guard();
        let table = crate::frn_index::hashmap_table_bytes::<u32, Arc<str>>(lock.capacity());
        let strings: usize = lock
            .values()
            .map(|s| 2 * size_of::<usize>() + s.len())
            .sum();
        table + strings
    }

    /// Number of directory paths currently retained by the cache eviction policy.
    pub fn entry_count(&self) -> usize {
        self.read_guard().len()
    }

    /// Reconstructs the parent directory path using a pre-normalized `Arc<str>` root ending in `\`.
    pub fn get_parent_path_with_root(
        &self,
        records: &[FileRecord],
        arena: &NamePool,
        root: &Arc<str>,
        record_idx: u32,
    ) -> Arc<str> {
        let parent_idx = match records.get(record_idx as usize) {
            Some(rec) => rec.parent_idx,
            None => return root.clone(),
        };

        if parent_idx == FileRecord::ROOT_PARENT || parent_idx == record_idx {
            return root.clone();
        }

        {
            let read_guard = self.read_guard();
            if let Some(cached) = read_guard.get(&parent_idx) {
                return cached.clone();
            }
        }

        let (computed_path, intermediates) =
            reconstruct_dir_path(records, arena, root, parent_idx, &self.cache);

        {
            let mut write_guard = self.write_guard();
            if write_guard.len() >= MAX_DIRECTORY_CACHE_ENTRIES {
                let to_remove = MAX_DIRECTORY_CACHE_ENTRIES / 4;
                let keys: Vec<u32> = write_guard.keys().take(to_remove).copied().collect();
                for k in keys {
                    write_guard.remove(&k);
                }
            }
            for (idx, path) in intermediates {
                write_guard.insert(idx, path);
            }
            write_guard.insert(parent_idx, computed_path.clone());
        }

        computed_path
    }

    /// Reconstructs the complete path (including file name) for `record_idx` using a drive letter.
    pub fn get_full_path(
        &self,
        records: &[FileRecord],
        arena: &NamePool,
        drive_letter: char,
        record_idx: u32,
    ) -> String {
        let root = root_path_for_drive(drive_letter);
        self.get_full_path_with_root(records, arena, &root, record_idx)
    }

    /// Reconstructs the complete path using a pre-normalized `Arc<str>` root.
    pub fn get_full_path_with_root(
        &self,
        records: &[FileRecord],
        arena: &NamePool,
        root: &Arc<str>,
        record_idx: u32,
    ) -> String {
        let mut path = String::new();
        self.write_full_path_with_root(records, arena, root, record_idx, &mut path);
        path
    }

    /// Writes the complete path into a caller-owned buffer.
    pub fn write_full_path_with_root(
        &self,
        records: &[FileRecord],
        arena: &NamePool,
        root: &Arc<str>,
        record_idx: u32,
        path: &mut String,
    ) {
        path.clear();
        let Some(rec) = records.get(record_idx as usize) else {
            return;
        };

        let parent_path = self.get_parent_path_with_root(records, arena, root, record_idx);
        path.push_str(&parent_path);
        if !parent_path.ends_with('\\') {
            path.push('\\');
        }
        path.push_str(arena.get_name(rec.name_offset, rec.name_len));
    }
}

fn reconstruct_dir_path(
    records: &[FileRecord],
    arena: &NamePool,
    root: &str,
    dir_idx: u32,
    cache: &RwLock<HashMap<u32, Arc<str>>>,
) -> (Arc<str>, Vec<(u32, Arc<str>)>) {
    let mut chain = Vec::new();
    let mut curr_idx = dir_idx;
    let mut visited = 0;
    let mut cached_prefix = None;

    {
        let read_guard = Some(read_cache_recovered(cache));
        while curr_idx != FileRecord::ROOT_PARENT && visited < MAX_PATH_DEPTH {
            visited += 1;
            let Some(rec) = records.get(curr_idx as usize) else {
                break;
            };

            let name = arena.get_name(rec.name_offset, rec.name_len);
            if !name.is_empty() {
                chain.push((curr_idx, name));
            }

            if rec.parent_idx == curr_idx || rec.parent_idx == FileRecord::ROOT_PARENT {
                break;
            }

            if let Some(prefix) = read_guard.as_ref().and_then(|g| g.get(&rec.parent_idx)) {
                cached_prefix = Some(prefix.clone());
                break;
            }

            curr_idx = rec.parent_idx;
        }
    }

    let mut current_path = if let Some(prefix) = cached_prefix {
        let mut s = String::with_capacity(prefix.len() + chain.len() * 16);
        s.push_str(&prefix);
        s
    } else {
        let mut s = String::with_capacity(root.len() + chain.len() * 16);
        s.push_str(root);
        if !root.is_empty() && !root.ends_with('\\') {
            s.push('\\');
        }
        s
    };

    let mut intermediates = Vec::new();
    let chain_len = chain.len();

    for (i, &(node_idx, seg)) in chain.iter().rev().enumerate() {
        current_path.push_str(seg);
        current_path.push('\\');
        if i + 1 < chain_len {
            intermediates.push((node_idx, Arc::from(current_path.as_str())));
        }
    }

    (Arc::from(current_path.as_str()), intermediates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_path_cache_reconstruction() {
        let mut arena = NamePool::default();
        let (root_name_off, root_name_len, _) = arena.insert("");
        let (win_off, win_len, _) = arena.insert("Windows");
        let (sys_off, sys_len, _) = arena.insert("System32");
        let (cmd_off, cmd_len, cmd_ext) = arena.insert("cmd.exe");

        let records = vec![
            FileRecord {
                frn: 5,
                parent_idx: FileRecord::ROOT_PARENT,
                name_offset: root_name_off,
                name_len: root_name_len,
                ext_offset: u16::MAX,
                volume_id: 0,
                flags: crate::model::FLAG_DIRECTORY,
                size: 0,
                modified_ts: 0,
                created_ts: 0,
            },
            FileRecord {
                frn: 100,
                parent_idx: 0,
                name_offset: win_off,
                name_len: win_len,
                ext_offset: u16::MAX,
                volume_id: 0,
                flags: crate::model::FLAG_DIRECTORY,
                size: 0,
                modified_ts: 0,
                created_ts: 0,
            },
            FileRecord {
                frn: 101,
                parent_idx: 1,
                name_offset: sys_off,
                name_len: sys_len,
                ext_offset: u16::MAX,
                volume_id: 0,
                flags: crate::model::FLAG_DIRECTORY,
                size: 0,
                modified_ts: 0,
                created_ts: 0,
            },
            FileRecord {
                frn: 102,
                parent_idx: 2,
                name_offset: cmd_off,
                name_len: cmd_len,
                ext_offset: cmd_ext,
                volume_id: 0,
                flags: 0,
                size: 300000,
                modified_ts: 0,
                created_ts: 0,
            },
        ];

        let cache = DirectoryPathCache::new();
        let full = cache.get_full_path(&records, &arena, 'C', 3);
        assert_eq!(full, "C:\\Windows\\System32\\cmd.exe");

        let root = root_path_for_drive('C');
        let parent = cache.get_parent_path_with_root(&records, &arena, &root, 3);
        assert_eq!(&*parent, "C:\\Windows\\System32\\");
        assert!(cache.allocated_bytes() > 0);
    }

    #[test]
    fn cache_eviction_preserves_most_entries_through_path_lookups() {
        let cache = DirectoryPathCache::new();
        let mut arena = NamePool::default();
        let mut records = Vec::with_capacity(MAX_DIRECTORY_CACHE_ENTRIES * 2 + 2);
        let (root_off, root_len, root_ext) = arena.insert("");
        records.push(FileRecord {
            frn: 1,
            parent_idx: FileRecord::ROOT_PARENT,
            name_offset: root_off,
            name_len: root_len,
            ext_offset: root_ext,
            volume_id: 0,
            flags: crate::model::FLAG_DIRECTORY,
            size: 0,
            modified_ts: 0,
            created_ts: 0,
        });

        for i in 0..=MAX_DIRECTORY_CACHE_ENTRIES {
            let (off, len, ext) = arena.insert(&format!("dir_{i}"));
            records.push(FileRecord {
                frn: 10 + i as u64,
                parent_idx: 0,
                name_offset: off,
                name_len: len,
                ext_offset: ext,
                volume_id: 0,
                flags: crate::model::FLAG_DIRECTORY,
                size: 0,
                modified_ts: 0,
                created_ts: 0,
            });
        }
        for i in 0..=MAX_DIRECTORY_CACHE_ENTRIES {
            let (off, len, ext) = arena.insert("file.txt");
            records.push(FileRecord {
                frn: 20_000 + i as u64,
                parent_idx: 1 + i as u32,
                name_offset: off,
                name_len: len,
                ext_offset: ext,
                volume_id: 0,
                flags: 0,
                size: 0,
                modified_ts: 0,
                created_ts: 0,
            });
        }

        let root = root_path_for_drive('C');
        for i in 0..MAX_DIRECTORY_CACHE_ENTRIES {
            let path = cache.get_parent_path_with_root(
                &records,
                &arena,
                &root,
                (MAX_DIRECTORY_CACHE_ENTRIES + 2 + i) as u32,
            );
            assert_eq!(&*path, format!("C:\\dir_{i}\\"));
        }

        let path = cache.get_parent_path_with_root(
            &records,
            &arena,
            &root,
            (MAX_DIRECTORY_CACHE_ENTRIES * 2 + 2) as u32,
        );
        assert_eq!(&*path, format!("C:\\dir_{MAX_DIRECTORY_CACHE_ENTRIES}\\"));
        let cached = cache.entry_count();
        assert!(cached > MAX_DIRECTORY_CACHE_ENTRIES * 7 / 10);
        assert!(cached <= MAX_DIRECTORY_CACHE_ENTRIES);
    }

    #[test]
    fn canonical_path_resolves_dot_segments_and_missing_leaf() {
        let base = std::env::temp_dir().join(format!("cairn-canonical-{}", std::process::id()));
        let leaf_dir = base.join("leaf-dir");
        std::fs::create_dir_all(&leaf_dir).expect("create leaf dir");
        let messy = leaf_dir
            .join("..")
            .join("leaf-dir")
            .join(".")
            .join("leaf.txt");
        let direct = leaf_dir.join("leaf.txt");
        assert_eq!(canonical_path(&messy), canonical_path(&direct));
        let missing_middle = leaf_dir.join("no-such-dir").join("file.txt");
        assert_eq!(
            canonical_path(&missing_middle),
            strip_long_path_prefix(
                &std::fs::canonicalize(&leaf_dir).expect("leaf dir canonicalizes")
            )
            .join("no-such-dir")
            .join("file.txt")
        );
        assert_eq!(
            canonical_path(std::path::Path::new("a/./b/../c")),
            std::path::PathBuf::from("a").join("c")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn long_path_prefixes_strip_to_plain_drive_and_unc_forms() {
        assert_eq!(
            strip_long_path_prefix(std::path::Path::new(r"\\?\C:\Users\test")),
            PathBuf::from(r"C:\Users\test")
        );
        assert_eq!(
            strip_long_path_prefix(std::path::Path::new(r"\\?\UNC\server\share\dir")),
            PathBuf::from(r"\\server\share\dir")
        );
        assert_eq!(
            strip_long_path_prefix(std::path::Path::new(r"C:\Users\test")),
            PathBuf::from(r"C:\Users\test")
        );
    }

    #[test]
    fn canonical_path_preserves_leading_parent_segments_of_relative_paths() {
        assert_eq!(
            canonical_path(std::path::Path::new("../a")),
            PathBuf::from("..").join("a")
        );
        assert_eq!(
            canonical_path(std::path::Path::new("a/../../b")),
            PathBuf::from("..").join("b")
        );
    }

    #[cfg(windows)]
    #[test]
    fn canonical_path_keeps_drive_relative_and_root_parent_segments() {
        assert_eq!(
            canonical_path(std::path::Path::new(r"C:..\a")),
            PathBuf::from(r"C:..\a")
        );
        assert_eq!(
            canonical_path(std::path::Path::new(r"C:a\..\..\b")),
            PathBuf::from(r"C:..\b")
        );
        assert_eq!(
            canonical_path(std::path::Path::new(r"C:\..\a")),
            PathBuf::from(r"C:\a")
        );
    }

    #[cfg(windows)]
    #[test]
    fn lexical_normalize_keeps_the_unc_share_root() {
        assert_eq!(
            lexical_normalize_path(std::path::Path::new(r"\\server\share\..\a")),
            PathBuf::from(r"\\server\share\a")
        );
        assert_eq!(
            lexical_normalize_path(std::path::Path::new(r"\\server\share\a\..\..\b")),
            PathBuf::from(r"\\server\share\b")
        );
    }

    #[cfg(windows)]
    #[test]
    fn canonical_paths_pin_dangling_leaf_and_junction_parent_semantics() {
        let base =
            std::env::temp_dir().join(format!("cairn-canonical-junction-{}", std::process::id()));
        let real = base.join("real");
        let deep = base.join("other").join("deep");
        std::fs::create_dir_all(&real).expect("create real dir");
        std::fs::create_dir_all(&deep).expect("create deep dir");
        let dir_link = base.join("link");
        let real_link = base.join("real-link");
        let dangling = real.join("dangling.txt");
        let links_ready = std::os::windows::fs::symlink_dir(&deep, &dir_link)
            .and_then(|()| std::os::windows::fs::symlink_dir(&real, &real_link))
            .and_then(|()| {
                std::os::windows::fs::symlink_file(real.join("missing-target.txt"), &dangling)
            });
        if let Err(error) = links_ready {
            let ci = std::env::var("CI")
                .map(|value| {
                    let trimmed = value.trim();
                    !trimmed.is_empty() && trimmed != "false" && trimmed != "0"
                })
                .unwrap_or(false);
            if ci {
                panic!("symlink creation failed in CI: {error}");
            }
            eprintln!("skipping dangling leaf test: {error}");
            let _ = std::fs::remove_dir_all(&base);
            return;
        }
        let real_canonical =
            strip_long_path_prefix(&std::fs::canonicalize(&real).expect("real dir canonicalizes"));
        let through_real_link = real_link.join("dangling.txt");
        assert_eq!(
            canonical_parent_path(&through_real_link),
            real_canonical.join("dangling.txt")
        );
        assert_eq!(
            canonical_path(&through_real_link),
            real_canonical.join("dangling.txt")
        );
        assert_eq!(
            canonical_path(&real_link.join("no-such-dir").join("file.txt")),
            real_canonical.join("no-such-dir").join("file.txt")
        );
        let through_junction = dir_link.join("..").join("missing.txt");
        let base_canonical =
            strip_long_path_prefix(&std::fs::canonicalize(&base).expect("base dir canonicalizes"));
        assert_eq!(
            canonical_path(&through_junction),
            base_canonical.join("missing.txt")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn canonical_parent_path_keeps_a_symlink_leaf_name() {
        let base = std::env::temp_dir().join(format!("cairn-parent-{}", std::process::id()));
        let real = base.join("real");
        let dir_link = base.join("link");
        std::fs::create_dir_all(&real).expect("create real dir");
        std::fs::write(real.join("target.txt"), "x").expect("write target");
        let leaf_link = real.join("link.txt");
        let links_ready = std::os::windows::fs::symlink_dir(&real, &dir_link)
            .and_then(|()| std::os::windows::fs::symlink_file(real.join("target.txt"), &leaf_link))
            .is_ok();
        if !links_ready {
            let ci = std::env::var("CI")
                .map(|value| {
                    let trimmed = value.trim();
                    !trimmed.is_empty() && trimmed != "false" && trimmed != "0"
                })
                .unwrap_or(false);
            if ci {
                panic!("symlink creation failed in CI; cannot verify leaf preservation");
            }
            eprintln!("skipping leaf symlink test: symlink creation unavailable");
            let _ = std::fs::remove_dir_all(&base);
            return;
        }
        assert_eq!(
            canonical_parent_path(&dir_link.join("link.txt")),
            canonical_path(&real).join("link.txt")
        );
        assert_eq!(
            canonical_path(&dir_link.join("link.txt")),
            canonical_path(&real.join("target.txt"))
        );
        let _ = std::fs::remove_dir_all(&base);
    }
    #[test]
    fn poisoned_cache_recovers_by_clearing() {
        let cache = Arc::new(DirectoryPathCache::new());
        cache.write_guard().insert(1, Arc::from("C:\\sentinel\\"));
        let writer = Arc::clone(&cache);
        let joined = std::thread::spawn(move || {
            let _guard = writer.write_guard();
            panic!("poison the cache lock");
        })
        .join();
        let panic_payload = joined.expect_err("writer thread must have panicked");
        assert!(
            panic_payload.downcast_ref::<&str>().is_some()
                || panic_payload.downcast_ref::<String>().is_some(),
            "writer thread payload must carry the panic message"
        );
        assert_eq!(
            cache.entry_count(),
            0,
            "poison recovery clears stale entries"
        );
        cache.write_guard().insert(7, Arc::from("C:\\data\\"));
        assert_eq!(cache.entry_count(), 1, "cache stays usable after recovery");
    }
}

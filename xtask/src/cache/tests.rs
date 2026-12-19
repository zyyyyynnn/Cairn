// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::CacheKeys;
use super::archive::{ArchiveError, archive_items_bytes, extract_tar_zstd, is_excluded};
use super::env::{Runtime, now_ms};
use super::maintain::{MainHashes, classify_object_for_tests, run_pool_for_tests};
use super::manifest::{restore_workspace_mtimes, write_workspace_manifest};
use super::profile::{
    ARCHIVE_FORMAT, SOURCE_ARCHIVE_SHARDS, SOURCES_EXCLUDES, build_target_excludes,
    compute_workspace_hashes, normalize_workspace_rel_path, parse_workspace_rel_paths,
};
use super::r2::{SignRequest, canonical_request_for_test, fixed_time, hmac_sha256_for_tests};
use super::r2_xml::{parse_delete_objects_for_tests, parse_list_objects};
use super::restore::{
    TargetRestoreOptions, extract_r2_archive, restore_main, restore_sources, restore_target,
};
use super::save::{
    SaveTargetOptions, archive_error_input_enabled, classify_save_failure, has_target_writes_since,
    save_sources_for_tests, save_target, source_archive_shards, upload_r2_archive,
};
use super::store::{
    DeleteFailure, DeleteObjectsResult, ListedObject, ObjectHead, ObjectStore, UploadError,
    UploadResult, upload_error_from_io,
};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const EMOJI_RS: &str = "caf\u{00e9}-\u{4e2d}\u{6587}-\u{1f41b}.rs";
const EMOJI_MD: &str = "bug-report-\u{4e2d}\u{6587}.md";

#[derive(Clone, Debug)]
struct FakeObject {
    bytes: Vec<u8>,
    meta: BTreeMap<String, String>,
}

#[derive(Default)]
struct FakeState {
    objects: BTreeMap<String, FakeObject>,
    remote_error: Option<String>,
    upload_keys: Vec<String>,
    head_keys: Vec<String>,
    copy_keys: Vec<String>,
    delete_calls: Vec<Vec<String>>,
}

#[derive(Clone, Default)]
struct FakeStore {
    state: Arc<Mutex<FakeState>>,
}

impl FakeStore {
    fn new() -> Self {
        Self::default()
    }

    fn insert(&self, key: &str, bytes: Vec<u8>, meta: BTreeMap<String, String>) {
        self.state
            .lock()
            .expect("store lock")
            .objects
            .insert(key.to_string(), FakeObject { bytes, meta });
    }

    fn corrupt(&self, key: &str, bytes: &[u8]) {
        let mut state = self.state.lock().expect("store lock");
        state.objects.get_mut(key).expect("object exists").bytes = bytes.to_vec();
    }

    fn set_remote_error(&self, message: &str) {
        self.state.lock().expect("store lock").remote_error = Some(message.to_string());
    }

    fn object_keys(&self) -> Vec<String> {
        self.state
            .lock()
            .expect("store lock")
            .objects
            .keys()
            .cloned()
            .collect()
    }

    fn upload_keys(&self) -> Vec<String> {
        self.state.lock().expect("store lock").upload_keys.clone()
    }
}

impl ObjectStore for FakeStore {
    fn head_object(&self, key: &str) -> Result<ObjectHead, String> {
        let mut state = self.state.lock().expect("store lock");
        state.head_keys.push(key.to_owned());
        let Some(object) = state.objects.get(key) else {
            return Ok(ObjectHead::default());
        };
        Ok(ObjectHead {
            exists: true,
            size: object.bytes.len() as u64,
            etag: String::new(),
            last_modified: String::new(),
            meta: object.meta.clone(),
        })
    }

    fn download_to_writer(
        &self,
        key: &str,
        total_size: u64,
        writer: &mut dyn Write,
    ) -> Result<u64, String> {
        let object = {
            let state = self.state.lock().expect("store lock");
            state
                .objects
                .get(key)
                .cloned()
                .ok_or_else(|| format!("missing object {key}"))?
        };
        if total_size == 0 {
            return Ok(0);
        }
        writer
            .write_all(&object.bytes)
            .map_err(|error| error.to_string())?;
        Ok(object.bytes.len() as u64)
    }

    fn upload_from_reader(
        &self,
        key: &str,
        reader: &mut dyn Read,
        meta: &BTreeMap<String, String>,
        before_commit: &mut dyn FnMut() -> Result<(), ArchiveError>,
    ) -> Result<UploadResult, UploadError> {
        if let Some(message) = self.state.lock().expect("store lock").remote_error.clone() {
            return Err(UploadError::Remote(message));
        }
        let mut bytes = Vec::new();
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => bytes.extend_from_slice(&buffer[..count]),
                Err(error) => return Err(upload_error_from_io(error)),
            }
        }
        before_commit()?;
        let length = bytes.len();
        let mut state = self.state.lock().expect("store lock");
        state.upload_keys.push(key.to_string());
        state.objects.insert(
            key.to_string(),
            FakeObject {
                bytes,
                meta: meta.clone(),
            },
        );
        Ok(UploadResult {
            bytes: length as u64,
            parts: 1,
        })
    }

    fn delete_object(&self, key: &str) -> Result<(), String> {
        self.state.lock().expect("store lock").objects.remove(key);
        Ok(())
    }

    fn delete_objects(&self, keys: &[String]) -> Result<DeleteObjectsResult, String> {
        let mut state = self.state.lock().expect("store lock");
        state.delete_calls.push(keys.to_vec());
        for key in keys {
            state.objects.remove(key);
        }
        Ok(DeleteObjectsResult {
            deleted_keys: keys.to_vec(),
            failures: Vec::new(),
        })
    }

    fn copy_object_in_place(
        &self,
        key: &str,
        meta: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        let mut state = self.state.lock().expect("store lock");
        let Some(object) = state.objects.get_mut(key) else {
            return Err(format!("missing object {key}"));
        };
        object.meta = meta.clone();
        state.copy_keys.push(key.to_string());
        Ok(())
    }

    fn list_objects(&self, prefix: &str) -> Result<Vec<ListedObject>, String> {
        let state = self.state.lock().expect("store lock");
        Ok(state
            .objects
            .iter()
            .filter(|(key, _)| key.starts_with(prefix))
            .map(|(key, object)| ListedObject {
                key: key.clone(),
                size: object.bytes.len() as u64,
                last_modified: String::new(),
            })
            .collect())
    }
}

fn write_file(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, content).expect("write fixture");
}

fn list_files(dir: &Path) -> Vec<String> {
    fn walk(root: &Path, current: &Path, out: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(current) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else if let Ok(relative) = path.strip_prefix(root) {
                out.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn write_fixture(root: &Path) {
    let files = [
        (
            "registry/src/index.crates.io-test/sample-crate/src/lib.rs",
            "pub fn lib() {}\n",
        ),
        (
            &format!("registry/src/index.crates.io-test/sample-crate/src/{EMOJI_RS}"),
            "pub fn emoji() {}\n",
        ),
        (
            &format!(
                "registry/src/index.crates.io-test/sample-crate/.github/ISSUE_TEMPLATE/{EMOJI_MD}"
            ),
            "template\n",
        ),
        (
            "registry/src/index.crates.io-test/sample-crate/Cargo.toml",
            "[package]\nname = \"sample\"\n",
        ),
        (
            "registry/src/index.crates.io-test/sample-crate/.cargo-ok",
            "",
        ),
        (
            "registry/src/index.crates.io-test/sample-crate/build.rs",
            "fn main() {}\n",
        ),
        (
            "git/checkouts/sample/rev1/src/lib.rs",
            "pub fn git_lib() {}\n",
        ),
        (
            "git/checkouts/sample/rev1/.github/ISSUE_TEMPLATE/bug.md",
            "template\n",
        ),
        ("target/debug/deps/libsample.rlib", "rlib-bytes"),
        ("target/debug/deps/sample.pdb", "pdb-bytes"),
        ("target/debug/incremental/object.o", "incremental-bytes"),
        (
            "target/x86_64-pc-windows-msvc/debug/incremental/object.o",
            "incremental-bytes-2",
        ),
        ("target/doc/index.html", "<html></html>\n"),
        ("target/.rustc_info.json", "{}\n"),
    ];
    for (relative, content) in files {
        write_file(root, relative, content);
    }
}

fn sources_excludes() -> Vec<String> {
    SOURCES_EXCLUDES
        .iter()
        .map(|pattern| (*pattern).to_string())
        .collect()
}

fn target_excludes() -> Vec<String> {
    build_target_excludes("target", &[], false).expect("target excludes")
}

fn round_trip(root: &Path, dest: &Path, items: &[&str], excludes: &[String]) {
    let items = items
        .iter()
        .map(|item| (*item).to_string())
        .collect::<Vec<_>>();
    let bytes = archive_items_bytes(root, &items, excludes).expect("archive");
    extract_tar_zstd(&mut Cursor::new(bytes), dest).expect("extract");
}

fn assert_round_trip(dest: &Path) {
    let crate_rel = "registry/src/index.crates.io-test/sample-crate";
    assert_eq!(
        fs::read_to_string(dest.join(crate_rel).join("src").join(EMOJI_RS)).expect("emoji file"),
        "pub fn emoji() {}\n"
    );
    let mut expected = vec![
        "git/checkouts/sample/rev1/src/lib.rs".to_string(),
        format!("{crate_rel}/.cargo-ok"),
        format!("{crate_rel}/Cargo.toml"),
        format!("{crate_rel}/build.rs"),
        format!("{crate_rel}/src/lib.rs"),
        format!("{crate_rel}/src/{EMOJI_RS}"),
        "target/debug/deps/libsample.rlib".to_string(),
    ];
    expected.sort();
    assert_eq!(list_files(dest), expected);
}

fn set_mtime_ms(path: &Path, ms: i64) {
    let seconds = ms.div_euclid(1000);
    let nanos = (ms.rem_euclid(1000) * 1_000_000) as u32;
    let time = UNIX_EPOCH + Duration::new(seconds as u64, nanos);
    fs::set_times(
        path,
        fs::FileTimes::new().set_accessed(time).set_modified(time),
    )
    .expect("set mtime");
}

fn mtime_ms(path: &Path) -> i64 {
    fs::metadata(path)
        .expect("metadata")
        .modified()
        .expect("modified")
        .duration_since(UNIX_EPOCH)
        .expect("after epoch")
        .as_millis() as i64
}

fn copy_tree(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).expect("create destination");
    for entry in fs::read_dir(source).expect("read source") {
        let entry = entry.expect("entry");
        let target = destination.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy file");
        }
    }
}

mod archive;
mod maintain;
mod manifest;
mod profile;
mod runtime;
mod source_cache;
mod target;
mod transport;

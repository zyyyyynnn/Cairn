// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::env::now_ms;
use super::profile::{TargetProfile, sha256_hex, target_cache_profile};
use filetime::FileTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const MANIFEST_FILE: &str = ".cairn-src-manifest.json";
const ROOT_FILES: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "clippy.toml",
    "rust-toolchain.toml",
    ".cargo/config.toml",
];
const SHARED_HOST_DESKTOP_DIRS: &[&str] = &[
    "desktop/src/",
    "desktop/components/",
    "desktop/lib/",
    "desktop/ext/",
    "desktop/themes/",
];
const SHARED_HOST_DESKTOP_FILES: &[&str] =
    &["desktop/theme.json", "desktop/nsh.json", "desktop/nsh.lock"];

fn is_shared_host_desktop_input(rel: &str) -> bool {
    SHARED_HOST_DESKTOP_FILES.contains(&rel)
        || SHARED_HOST_DESKTOP_DIRS
            .iter()
            .any(|prefix| rel.starts_with(prefix))
}

fn affects_nsh_build(profile: &TargetProfile, rel: &str) -> bool {
    if profile.nsh.is_some() {
        return rel == "Cargo.toml" || rel.starts_with("crates/") || rel.starts_with("desktop/");
    }
    is_shared_host_desktop_input(rel)
        || matches!(
            rel,
            "Cargo.lock"
                | "desktop/App.tsx"
                | "desktop/Setup.tsx"
                | "crates/cairn-host/Cargo.toml"
                | "crates/cairn-host/build.rs"
                | "crates/cairn-shared/identity.rs"
        )
}

fn manifest_path_for(workspace: &Path, target_dir: &str) -> PathBuf {
    workspace.join(target_dir).join(MANIFEST_FILE)
}

fn sha256_file(path: &Path) -> io::Result<String> {
    fs::read(path).map(|bytes| sha256_hex(&bytes))
}

fn mtime_ms(metadata: &fs::Metadata) -> io::Result<i64> {
    let modified = metadata.modified()?;
    match modified.duration_since(UNIX_EPOCH) {
        Ok(duration) => Ok(duration.as_millis().min(i64::MAX as u128) as i64),
        Err(error) => {
            let duration = error.duration();
            let negative = duration.as_millis().min(i64::MAX as u128) as i64;
            Ok(-negative)
        }
    }
}

fn walk_files(
    workspace: &Path,
    rel_dir: &str,
    out: &mut Vec<String>,
    desktop_dirs: &mut Vec<String>,
) -> io::Result<()> {
    let abs_dir = workspace.join(rel_dir);
    if !abs_dir.exists() {
        return Ok(());
    }
    let mut entries = fs::read_dir(&abs_dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if matches!(name.as_ref(), ".git" | ".nsh" | "target" | "node_modules") {
            continue;
        }
        let child_rel = format!("{rel_dir}/{name}");
        if child_rel == "desktop/tests" {
            continue;
        }
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if child_rel.starts_with("desktop/") {
                desktop_dirs.push(child_rel.clone());
            }
            walk_files(workspace, &child_rel, out, desktop_dirs)?;
        } else if file_type.is_file() {
            out.push(child_rel);
        }
    }
    Ok(())
}

fn canonical_json(value: &Value) -> String {
    match value {
        Value::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(canonical_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Object(map) => {
            let mut entries = map.iter().collect::<Vec<_>>();
            entries.sort_by_key(|(key, _)| *key);
            format!(
                "{{{}}}",
                entries
                    .into_iter()
                    .map(|(key, value)| format!("{}:{}", json_string(key), canonical_json(value)))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        _ => json_scalar(value),
    }
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

fn json_scalar(value: &Value) -> String {
    match value {
        Value::String(text) => json_string(text),
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                integer.to_string()
            } else if let Some(unsigned) = number.as_u64() {
                unsigned.to_string()
            } else if let Some(float) = number.as_f64() {
                if float.fract() == 0.0 {
                    format!("{float:.0}")
                } else {
                    float.to_string()
                }
            } else {
                "null".to_string()
            }
        }
        Value::Bool(flag) => flag.to_string(),
        Value::Null => "null".to_string(),
        other => canonical_json(other),
    }
}

fn built_record_identity(file: &Path) -> Option<String> {
    let content = fs::read_to_string(file).ok()?;
    let mut value = serde_json::from_str::<Value>(&content).ok()?;
    let object = value.as_object_mut()?;
    object.remove("stamp");
    (!object.is_empty()).then(|| canonical_json(&Value::Object(object.clone())))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ManifestFile {
    pub(crate) sha256: String,
    #[serde(default, rename = "mtimeMs")]
    pub(crate) mtime_ms: i64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ScannedWorkspace {
    pub(crate) files: BTreeMap<String, ManifestFile>,
    pub(crate) desktop_dirs: Vec<String>,
    pub(crate) clippy_hash: String,
    pub(crate) workspace_src_hash: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Manifest {
    #[serde(
        default,
        rename = "buildStartMs",
        skip_serializing_if = "Option::is_none"
    )]
    build_start_ms: Option<i64>,
    #[serde(default, rename = "savedAtMs", skip_serializing_if = "Option::is_none")]
    saved_at_ms: Option<i64>,
    #[serde(default, rename = "lockHash", skip_serializing_if = "Option::is_none")]
    lock_hash: Option<String>,
    #[serde(
        default,
        rename = "clippyHash",
        skip_serializing_if = "Option::is_none"
    )]
    clippy_hash: Option<String>,
    #[serde(default, rename = "workspaceSrcHash")]
    workspace_src_hash: String,
    #[serde(default)]
    files: BTreeMap<String, ManifestFile>,
}

fn scan_workspace_sources(
    workspace: &Path,
    profile: &TargetProfile,
) -> io::Result<ScannedWorkspace> {
    let mut rel_files = Vec::new();
    for rel in ROOT_FILES
        .iter()
        .map(|rel| (*rel).to_string())
        .chain(profile.scan_roots.iter().cloned())
    {
        if workspace.join(&rel).exists() {
            rel_files.push(rel);
        }
    }
    let mut desktop_dirs = Vec::new();
    for dir in &profile.scan_dirs {
        walk_files(workspace, dir, &mut rel_files, &mut desktop_dirs)?;
    }
    if profile.target_dir == "desktop/target" {
        rel_files
            .retain(|path| path != "xtask/src/cache.rs" && !path.starts_with("xtask/src/cache/"));
    }
    rel_files.sort();
    rel_files.dedup();
    let mut files = BTreeMap::new();
    let mut ws_hasher = WsHasher::new();
    for rel in rel_files {
        let abs = workspace.join(&rel);
        let metadata = fs::symlink_metadata(&abs)?;
        let modified = mtime_ms(&metadata)?;
        let sha256 = sha256_file(&abs)?;
        ws_hasher.update(&rel, None, &sha256);
        files.insert(
            rel,
            ManifestFile {
                sha256,
                mtime_ms: modified,
            },
        );
    }
    if let Some(nsh) = &profile.nsh {
        let records = workspace.join(nsh.generated).join(".built");
        if let Ok(entries) = fs::read_dir(&records) {
            let mut names = entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            names.sort();
            for name in names {
                let file = records.join(&name);
                let identity = built_record_identity(&file);
                let recorded = identity.unwrap_or_else(|| {
                    sha256_file(&file).unwrap_or_else(|_| "unreadable".to_string())
                });
                ws_hasher.update(&format!(".built/{name}"), None, &recorded);
            }
        }
    }
    let clippy_hash = files
        .get("clippy.toml")
        .map(|file| file.sha256[..file.sha256.len().min(16)].to_string())
        .unwrap_or_else(|| "none".to_string());
    Ok(ScannedWorkspace {
        files,
        desktop_dirs,
        clippy_hash,
        workspace_src_hash: ws_hasher.finish(),
    })
}

struct WsHasher {
    state: Vec<u8>,
}

impl WsHasher {
    fn new() -> Self {
        Self { state: Vec::new() }
    }

    fn update(&mut self, rel: &str, prefix: Option<&str>, value: &str) {
        let line = match prefix {
            Some(prefix) => format!("{prefix}{rel}\0{value}\n"),
            None => format!("{rel}\0{value}\n"),
        };
        self.state.extend_from_slice(line.as_bytes());
    }

    fn finish(self) -> String {
        sha256_hex(&self.state)[..16].to_string()
    }
}

pub(crate) fn write_workspace_manifest(
    workspace: &Path,
    build_start_ms: Option<i64>,
    saved_at_ms: Option<i64>,
    lock_hash: Option<&str>,
    target_dir: &str,
) -> Result<ScannedWorkspace, String> {
    let profile = target_cache_profile(target_dir)?;
    let scanned = scan_workspace_sources(workspace, &profile).map_err(|error| error.to_string())?;
    let manifest = Manifest {
        build_start_ms,
        saved_at_ms,
        lock_hash: lock_hash.map(str::to_owned),
        clippy_hash: Some(scanned.clippy_hash.clone()),
        workspace_src_hash: scanned.workspace_src_hash.clone(),
        files: scanned.files.clone(),
    };
    let out_path = manifest_path_for(workspace, &profile.target_dir);
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_string(&manifest).map_err(|error| error.to_string())?;
    fs::write(&out_path, text).map_err(|error| error.to_string())?;
    Ok(scanned)
}

#[derive(Clone, Debug, Default)]
pub(crate) struct MtimeRestore {
    pub(crate) nsh_inputs_changed: bool,
    pub(crate) restored: usize,
    pub(crate) modified: usize,
    pub(crate) added: usize,
    pub(crate) deleted: usize,
    pub(crate) skipped_reason: String,
    pub(crate) workspace_src_hash: String,
}

impl MtimeRestore {
    fn skipped(reason: &str, scanned: &ScannedWorkspace, modified: usize) -> Self {
        Self {
            skipped_reason: reason.to_string(),
            modified,
            workspace_src_hash: scanned.workspace_src_hash.clone(),
            ..Self::default()
        }
    }
}

fn find_enclosing_manifest(workspace: &Path, rel_path: &str) -> Option<PathBuf> {
    let parts = rel_path.split('/').collect::<Vec<_>>();
    for len in (1..parts.len()).rev() {
        let candidate = workspace.join(parts[..len].join("/")).join("Cargo.toml");
        if candidate.exists() {
            return Some(candidate);
        }
    }
    let root = workspace.join("Cargo.toml");
    root.exists().then_some(root)
}

fn set_times_ms(path: &Path, ms: i64) -> io::Result<()> {
    let seconds = ms.div_euclid(1000);
    let nanos = (ms.rem_euclid(1000) * 1_000_000) as u32;
    let time: std::time::SystemTime = FileTime::from_unix_time(seconds, nanos).into();
    fs::set_times(
        path,
        fs::FileTimes::new().set_accessed(time).set_modified(time),
    )
}

pub(crate) fn restore_workspace_mtimes(
    workspace: &Path,
    target_dir: &str,
) -> Result<MtimeRestore, String> {
    let profile = target_cache_profile(target_dir)?;
    let manifest_path = manifest_path_for(workspace, &profile.target_dir);
    let scanned = scan_workspace_sources(workspace, &profile).map_err(|error| error.to_string())?;
    if !manifest_path.exists() {
        return Ok(MtimeRestore::skipped("manifest absent", &scanned, 0));
    }
    let Ok(manifest_text) = fs::read_to_string(&manifest_path) else {
        return Ok(MtimeRestore::skipped("manifest unreadable", &scanned, 0));
    };
    let manifest: Manifest = match serde_json::from_str(&manifest_text) {
        Ok(manifest) => manifest,
        Err(_) => return Ok(MtimeRestore::skipped("manifest unreadable", &scanned, 0)),
    };
    if manifest.clippy_hash.as_deref() != Some(scanned.clippy_hash.as_str()) {
        return Ok(MtimeRestore::skipped(
            "clippy.toml changed",
            &scanned,
            scanned.files.len(),
        ));
    }
    let now = now_ms();
    let build_start = manifest
        .build_start_ms
        .filter(|value| *value != 0)
        .or(manifest.saved_at_ms.filter(|value| *value != 0))
        .unwrap_or(0);
    let saved_at = manifest
        .saved_at_ms
        .filter(|value| *value != 0)
        .unwrap_or(build_start);
    if saved_at > now + 2_000 {
        return Ok(MtimeRestore::skipped(
            "clock skew detected",
            &scanned,
            scanned.files.len(),
        ));
    }
    let safe_fresh = build_start.min(now).saturating_sub(5_000).max(0);
    let dirty_date = now;
    let mut restored = 0usize;
    let mut modified = 0usize;
    let mut added = 0usize;
    let mut deleted = 0usize;
    let mut shared_desktop_changed = false;
    let mut nsh_inputs_changed = false;
    let mut desktop_fresh = safe_fresh;
    for (rel, current) in &scanned.files {
        let abs = workspace.join(rel);
        match manifest.files.get(rel) {
            Some(previous) if previous.sha256 == current.sha256 => {
                let target_ms = if previous.mtime_ms == 0 {
                    safe_fresh
                } else {
                    previous.mtime_ms.min(safe_fresh)
                };
                if rel.starts_with("desktop/") {
                    desktop_fresh = desktop_fresh.min(target_ms);
                }
                set_times_ms(&abs, target_ms).map_err(|error| error.to_string())?;
                restored += 1;
            }
            previous => {
                nsh_inputs_changed |= affects_nsh_build(&profile, rel);
                if is_shared_host_desktop_input(rel) {
                    shared_desktop_changed = true;
                }
                if previous.is_some() {
                    modified += 1;
                } else {
                    added += 1;
                }
            }
        }
    }
    let mut touched_manifests = BTreeSet::new();
    for previous_rel in manifest.files.keys() {
        if !scanned.files.contains_key(previous_rel) {
            nsh_inputs_changed |= affects_nsh_build(&profile, previous_rel);
            deleted += 1;
            if is_shared_host_desktop_input(previous_rel) {
                shared_desktop_changed = true;
            }
            if let Some(crate_toml) = find_enclosing_manifest(workspace, previous_rel)
                && touched_manifests.insert(crate_toml.clone())
            {
                set_times_ms(&crate_toml, dirty_date).map_err(|error| error.to_string())?;
            }
        }
    }
    if profile.nsh.is_none() {
        if shared_desktop_changed {
            let host_build = workspace.join("crates/cairn-host/build.rs");
            if host_build.exists() {
                set_times_ms(&host_build, dirty_date).map_err(|error| error.to_string())?;
            }
        } else {
            for dir in &scanned.desktop_dirs {
                set_times_ms(&workspace.join(dir), desktop_fresh)
                    .map_err(|error| error.to_string())?;
            }
        }
    }
    Ok(MtimeRestore {
        nsh_inputs_changed,
        restored,
        modified,
        added,
        deleted,
        skipped_reason: String::new(),
        workspace_src_hash: scanned.workspace_src_hash,
    })
}

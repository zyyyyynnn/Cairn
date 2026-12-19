// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::archive::spawn_tar_zstd;
use super::env::{
    Cell, Runtime, TableCell, TableFooter, Tone, format_mib, format_sec, format_title, now_ms,
    render_table,
};
use super::manifest::write_workspace_manifest;
use super::profile::{
    ARCHIVE_FORMAT, SOURCE_ARCHIVE_SHARDS, SOURCES_CORRUPT_STATE, SOURCES_EXCLUDES,
    build_target_excludes, normalize_workspace_rel_path, parse_workspace_rel_paths,
    resolve_rust_paths, target_cache_profile,
};
use super::r2::R2Client;
pub(crate) use super::save_writes::has_target_writes_since;
use super::store::{ObjectStore, UploadError, UploadResult};
use crate::cache::CacheKeys;
use sha1::{Digest as _, Sha1};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SaveFailureClass {
    Warn,
    ArchiveWarn,
    ArchiveFail,
}

pub(crate) fn classify_save_failure(
    error: &UploadError,
    fail_on_archive_error: bool,
) -> SaveFailureClass {
    match error {
        UploadError::Archive(_) if fail_on_archive_error => SaveFailureClass::ArchiveFail,
        UploadError::Archive(_) => SaveFailureClass::ArchiveWarn,
        UploadError::Remote(_) => SaveFailureClass::Warn,
    }
}

pub(crate) fn archive_error_input_enabled(runtime: &Runtime) -> bool {
    let value = runtime
        .get("CAIRN_CACHE_FAIL_ON_ARCHIVE_ERROR")
        .unwrap_or("true")
        .trim()
        .to_ascii_lowercase();
    !matches!(value.as_str(), "false" | "0" | "no")
}

pub(super) fn upload_r2_archive(
    store: &dyn ObjectStore,
    key: &str,
    workspace: &Path,
    items: &[String],
    excludes: &[String],
    meta: &BTreeMap<String, String>,
) -> Result<UploadResult, UploadError> {
    let mut meta = meta.clone();
    meta.insert("archive-format".to_string(), ARCHIVE_FORMAT.to_string());
    let stream = spawn_tar_zstd(workspace, items, excludes)?;
    let (mut reader, mut completion, cancelled) = stream.into_parts();
    let result = {
        let mut before_commit = || completion.finish();
        store.upload_from_reader(key, &mut reader, &meta, &mut before_commit)
    };
    if result.is_err() {
        cancelled.store(true, std::sync::atomic::Ordering::SeqCst);
        drop(reader);
        let _ = completion.finish();
    }
    result
}

fn has_matching_remote(
    store: &dyn ObjectStore,
    keys: &[&str],
    meta_key: &str,
    expected_value: &str,
) -> Result<bool, String> {
    for key in keys {
        let head = store.head_object(key)?;
        if head.exists
            && head.size > 0
            && head.meta_value("archive-format") == Some(ARCHIVE_FORMAT)
            && head.meta_value(meta_key) == Some(expected_value)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

struct ToolchainSaveOptions<'a> {
    keys: &'a CacheKeys,
    is_pr: bool,
    toolchain_hash: &'a str,
    toolchain_hit: bool,
    rustup_home: &'a Path,
    toolchain_dir_name: &'a str,
    runtime: &'a Runtime,
}

fn save_toolchain(
    store: &dyn ObjectStore,
    options: ToolchainSaveOptions<'_>,
) -> Result<String, UploadError> {
    if !options.runtime.is_windows() {
        return Ok("skip (non-windows)".to_string());
    }
    if options.toolchain_hit {
        return Ok("skip (hit)".to_string());
    }
    let tc_root = options
        .rustup_home
        .join("toolchains")
        .join(options.toolchain_dir_name);
    if !tc_root.join("bin").join("rustc.exe").exists() {
        return Ok("skip (not installed)".to_string());
    }
    let probe_keys = if options.is_pr {
        vec![
            options.keys.toolchain_main.as_str(),
            options.keys.toolchain_pr.as_str(),
        ]
    } else {
        vec![options.keys.toolchain_main.as_str()]
    };
    if has_matching_remote(store, &probe_keys, "toolchain-hash", options.toolchain_hash)
        .map_err(UploadError::Remote)?
    {
        return Ok("skip (present)".to_string());
    }
    let mut items = Vec::new();
    for sub in ["bin", "lib", "libexec", "etc"] {
        if tc_root.join(sub).exists() {
            items.push(format!("toolchains/{}/{sub}", options.toolchain_dir_name));
        }
    }
    if options
        .rustup_home
        .join("update-hashes")
        .join(options.toolchain_dir_name)
        .exists()
    {
        items.push(format!("update-hashes/{}", options.toolchain_dir_name));
    }
    if items.is_empty() {
        return Ok("skip (empty)".to_string());
    }
    let start = now_ms();
    let mut meta = BTreeMap::new();
    meta.insert(
        "toolchain-hash".to_string(),
        options.toolchain_hash.to_string(),
    );
    meta.insert("saved-at".to_string(), now_ms().to_string());
    let result = upload_r2_archive(
        store,
        &options.keys.toolchain_write,
        options.rustup_home,
        &items,
        &[],
        &meta,
    )?;
    Ok(format!(
        "uploaded {} ({}p, {})",
        format_mib(result.bytes),
        result.parts,
        format_sec((now_ms() - start).max(0) as u64)
    ))
}

#[derive(Clone, Debug)]
pub(crate) struct SourceShard {
    pub(crate) name: &'static str,
    pub(crate) items: Vec<String>,
}

pub(crate) fn source_archive_shards(cargo_home: &Path) -> Vec<SourceShard> {
    let mut meta = Vec::new();
    for relative in ["registry/index", "git/db", "git/checkouts"] {
        if cargo_home.join(relative).exists() {
            meta.push(relative.to_string());
        }
    }
    let mut buckets: [Vec<String>; 2] = [Vec::new(), Vec::new()];
    let mut distribute_children = |root_rel: &str| -> bool {
        let root_abs = cargo_home.join(root_rel);
        let Ok(entries) = fs::read_dir(&root_abs) else {
            return false;
        };
        let mut entries = entries.flatten().collect::<Vec<_>>();
        entries.sort_by_key(fs::DirEntry::file_name);
        let mut distributed = false;
        for registry in entries {
            let registry_name = registry.file_name().to_string_lossy().into_owned();
            let registry_rel = format!("{root_rel}/{registry_name}");
            if !registry.path().is_dir() {
                meta.push(registry_rel);
                continue;
            }
            let Ok(children) = fs::read_dir(registry.path()) else {
                meta.push(registry_rel);
                continue;
            };
            let mut children = children.flatten().collect::<Vec<_>>();
            children.sort_by_key(fs::DirEntry::file_name);
            let mut count = 0usize;
            for child in children {
                let child_name = child.file_name().to_string_lossy().into_owned();
                let child_rel = format!("{registry_rel}/{child_name}");
                let digest = Sha1::digest(child_rel.as_bytes());
                let bucket = (digest[0] as usize) % 2;
                buckets[bucket].push(child_rel);
                count += 1;
            }
            if count == 0 {
                meta.push(registry_rel);
            }
            distributed = distributed || count > 0;
        }
        distributed
    };
    let saw_cache = distribute_children("registry/cache");
    let saw_src = distribute_children("registry/src");
    if !saw_cache && cargo_home.join("registry/cache").exists() {
        meta.push("registry/cache".to_string());
    }
    if !saw_src && cargo_home.join("registry/src").exists() {
        meta.push("registry/src".to_string());
    }
    let [bucket_a, bucket_b] = buckets;
    let shard_items = [meta, bucket_a, bucket_b];
    SOURCE_ARCHIVE_SHARDS
        .iter()
        .zip(shard_items)
        .map(|(name, items)| SourceShard { name, items })
        .collect()
}

fn sources_present_for_lock(
    store: &dyn ObjectStore,
    key_sets: &[&[String; 3]],
    lock_hash: &str,
) -> Result<bool, String> {
    for keys in key_sets {
        let mut all = true;
        for key in *keys {
            let head = store.head_object(key)?;
            if !(head.exists
                && head.size > 0
                && head.meta_value("archive-format") == Some(ARCHIVE_FORMAT)
                && head.meta_value("lock-hash") == Some(lock_hash))
            {
                all = false;
                break;
            }
        }
        if all {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) struct SourcesSaveOptions<'a> {
    pub(crate) keys: &'a CacheKeys,
    pub(crate) is_pr: bool,
    pub(crate) lock_hash: &'a str,
    pub(crate) sources_hit: bool,
    pub(crate) cargo_home: &'a Path,
    pub(crate) force_upload: bool,
}

fn save_sources(
    store: &dyn ObjectStore,
    options: SourcesSaveOptions<'_>,
) -> Result<String, UploadError> {
    if options.sources_hit && !options.force_upload {
        return Ok("skip (hit)".to_string());
    }
    for relative in ["registry/index", "registry/cache", "registry/src"] {
        if !options.cargo_home.join(relative).exists() {
            return Ok(format!("skip (missing {relative})"));
        }
    }
    let probe_key_sets: Vec<&[String; 3]> = if options.is_pr {
        vec![&options.keys.sources_main, &options.keys.sources_pr]
    } else {
        vec![&options.keys.sources_main]
    };
    if !options.force_upload
        && sources_present_for_lock(store, &probe_key_sets, options.lock_hash)
            .map_err(UploadError::Remote)?
    {
        return Ok("skip (present)".to_string());
    }
    let shards = source_archive_shards(options.cargo_home);
    let saved_at = now_ms().to_string();
    let start = now_ms();
    let mut uploaded_bytes = 0u64;
    let mut uploaded_parts = 0usize;
    let mut uploaded_shards = 0usize;
    for (index, shard) in shards.iter().enumerate() {
        let key = &options.keys.sources_write[index];
        if !options.force_upload {
            let head = store.head_object(key).map_err(UploadError::Remote)?;
            if head.exists
                && head.size > 0
                && head.meta_value("archive-format") == Some(ARCHIVE_FORMAT)
                && head.meta_value("lock-hash") == Some(options.lock_hash)
            {
                continue;
            }
        }
        let mut meta = BTreeMap::new();
        meta.insert("lock-hash".to_string(), options.lock_hash.to_string());
        meta.insert("saved-at".to_string(), saved_at.clone());
        meta.insert("source-shard".to_string(), shard.name.to_string());
        let excludes = SOURCES_EXCLUDES
            .iter()
            .map(|pattern| (*pattern).to_string())
            .collect::<Vec<_>>();
        let result = upload_r2_archive(
            store,
            key,
            options.cargo_home,
            &shard.items,
            &excludes,
            &meta,
        )?;
        uploaded_bytes += result.bytes;
        uploaded_parts += result.parts;
        uploaded_shards += 1;
    }
    if uploaded_shards == 0 {
        return Ok("skip (present)".to_string());
    }
    Ok(format!(
        "uploaded {} ({}p, {})",
        format_mib(uploaded_bytes),
        uploaded_parts,
        format_sec((now_ms() - start).max(0) as u64)
    ))
}

pub(crate) struct SaveTargetOptions<'a> {
    pub(crate) keys: &'a CacheKeys,
    pub(crate) is_pr: bool,
    pub(crate) workspace: &'a Path,
    pub(crate) target_dir: &'a str,
    pub(crate) extra_target_paths: &'a [String],
    pub(crate) build_start_ms: i64,
    pub(crate) config_hash: &'a str,
    pub(crate) lock_hash: &'a str,
    pub(crate) from_fallback: bool,
    pub(crate) restored_tier: &'a str,
    pub(crate) restored_lock_hash: &'a str,
    pub(crate) restored_ws_hash: &'a str,
    pub(crate) restored_config_hash: &'a str,
}

pub(crate) fn save_target(
    store: &dyn ObjectStore,
    options: SaveTargetOptions<'_>,
) -> Result<String, UploadError> {
    let profile = target_cache_profile(options.target_dir).map_err(UploadError::Remote)?;
    let normalized_target_dir = profile.target_dir.clone();
    let target_dir_abs = options.workspace.join(&normalized_target_dir);
    if !target_dir_abs.exists() {
        return Ok(format!("skip (no {normalized_target_dir}/)"));
    }
    let reusable = !options.from_fallback
        && options.restored_config_hash == options.config_hash
        && options.restored_lock_hash == options.lock_hash
        && (options.restored_tier == options.keys.write_tier
            || (options.is_pr && options.restored_tier == "main"));
    if reusable
        && profile.nsh.is_none()
        && !has_target_writes_since(&target_dir_abs, options.build_start_ms)
    {
        return Ok("skip (unchanged)".to_string());
    }
    let saved_at_ms = now_ms();
    let scanned = write_workspace_manifest(
        options.workspace,
        Some(options.build_start_ms),
        Some(saved_at_ms),
        Some(options.lock_hash),
        &normalized_target_dir,
    )
    .map_err(UploadError::Remote)?;
    if reusable && profile.nsh.is_some() && options.restored_ws_hash == scanned.workspace_src_hash {
        return Ok("skip (unchanged)".to_string());
    }
    let mut items = vec![normalized_target_dir.clone()];
    for relative in options.extra_target_paths {
        if options.workspace.join(relative).exists() {
            items.push(relative.clone());
        }
    }
    let excludes = build_target_excludes(
        &normalized_target_dir,
        options.extra_target_paths,
        options.keys.slot == "windows-forge-wrapper",
    )
    .map_err(UploadError::Remote)?;
    let start = now_ms();
    let mut meta = BTreeMap::new();
    meta.insert("config-hash".to_string(), options.config_hash.to_string());
    meta.insert("lock-hash".to_string(), options.lock_hash.to_string());
    meta.insert("ws-hash".to_string(), scanned.workspace_src_hash.clone());
    meta.insert("target-dir".to_string(), normalized_target_dir.clone());
    meta.insert("saved-at".to_string(), saved_at_ms.to_string());
    let result = upload_r2_archive(
        store,
        &options.keys.target_write,
        options.workspace,
        &items,
        &excludes,
        &meta,
    )?;
    Ok(format!(
        "uploaded {} ({}p, {})",
        format_mib(result.bytes),
        result.parts,
        format_sec((now_ms() - start).max(0) as u64)
    ))
}

#[cfg(test)]
pub(crate) fn save_sources_for_tests(
    store: &dyn ObjectStore,
    keys: &CacheKeys,
    is_pr: bool,
    lock_hash: &str,
    sources_hit: bool,
    cargo_home: &Path,
    force_upload: bool,
) -> Result<String, UploadError> {
    save_sources(
        store,
        SourcesSaveOptions {
            keys,
            is_pr,
            lock_hash,
            sources_hit,
            cargo_home,
            force_upload,
        },
    )
}

struct SaveSummary<'a> {
    slot: &'a str,
    write_tier: &'a str,
    toolchain_save: &'a str,
    sources_save: &'a str,
    target_save: &'a str,
    save_ms: i64,
}

fn write_summary(runtime: &Runtime, summary: SaveSummary<'_>) -> Result<(), String> {
    let toolchain_restore = runtime.state("restore_tc_status", "n/a");
    let sources_restore = runtime.state("restore_src_status", "n/a");
    let target_restore = runtime.state("restore_tgt_status", "n/a");
    let mtime_note = runtime.state("restore_mtime_note", "n/a");
    let restore_ms = runtime
        .state("restore_total_ms", "0")
        .parse::<f64>()
        .unwrap_or(0.0);
    let slot = summary.slot;
    let write_tier = summary.write_tier;
    let toolchain_save = summary.toolchain_save;
    let sources_save = summary.sources_save;
    let target_save = summary.target_save;
    let lines = [
        format!("### R2 Cache ({slot} \u{00b7} {write_tier})"),
        String::new(),
        "| Layer | Restore | Save |".to_string(),
        "| --- | --- | --- |".to_string(),
        format!("| Toolchain | {toolchain_restore} | {toolchain_save} |"),
        format!("| Cargo sources | {sources_restore} | {sources_save} |"),
        format!("| Target | {target_restore} | {target_save} |"),
        String::new(),
        format!(
            "Workspace mtimes: {mtime_note} \u{00b7} Restore wall: {} \u{00b7} Save wall: {}",
            format_sec(restore_ms.max(0.0) as u64),
            format_sec(summary.save_ms.max(0) as u64)
        ),
    ];
    runtime
        .append_summary(&lines.join("\n"))
        .map_err(|error| error.to_string())
}

struct SaveRow {
    badge: &'static str,
    tone: Tone,
    name: &'static str,
    elapsed: String,
    detail: String,
}

fn parse_uploaded(raw: &str) -> Option<(&str, &str, &str)> {
    let rest = raw.strip_prefix("uploaded ")?;
    let split = rest.find(" (")?;
    let size = &rest[..split];
    let inner = rest[split + 2..].strip_suffix(')')?;
    let (parts, elapsed) = inner.split_once(", ")?;
    Some((size, parts, elapsed))
}

fn save_row(name: &'static str, raw: &str) -> SaveRow {
    if let Some((size, parts, elapsed)) = parse_uploaded(raw) {
        return SaveRow {
            badge: "SAVED",
            tone: Tone::Pass,
            name,
            elapsed: elapsed.to_string(),
            detail: format!("{size} \u{00b7} {parts}"),
        };
    }
    if let Some(detail) = raw
        .strip_prefix("skip (")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return SaveRow {
            badge: "SKIP",
            tone: Tone::Dim,
            name,
            elapsed: "-".to_string(),
            detail: detail.to_string(),
        };
    }
    if raw.starts_with("archive-error") {
        return SaveRow {
            badge: "FAIL",
            tone: Tone::Fail,
            name,
            elapsed: "-".to_string(),
            detail: raw.to_string(),
        };
    }
    if raw.starts_with("error") {
        return SaveRow {
            badge: "WARN",
            tone: Tone::Warn,
            name,
            elapsed: "-".to_string(),
            detail: raw.to_string(),
        };
    }
    SaveRow {
        badge: "SKIP",
        tone: Tone::Dim,
        name,
        elapsed: "-".to_string(),
        detail: raw.to_string(),
    }
}

struct SaveTableFooter<'a> {
    detail: &'a str,
    tag: &'a str,
    tone: Tone,
}

fn render_save_table(
    runtime: &Runtime,
    title: &str,
    slot: &str,
    tier: &str,
    rows: &[SaveRow],
    footer: SaveTableFooter<'_>,
) {
    let mode = runtime.output_mode();
    let table_rows = rows
        .iter()
        .map(|row| {
            vec![
                TableCell::Styled(Cell::new(row.badge, row.tone)),
                TableCell::Text(row.name),
                TableCell::Text(&row.elapsed),
                TableCell::Text(&row.detail),
            ]
        })
        .collect::<Vec<_>>();
    println!(
        "{}\n",
        format_title(mode, title, &format!("{slot} \u{00b7} tier={tier}"))
    );
    println!(
        "{}",
        render_table(
            mode,
            &["STATUS", "LAYER", "ELAPSED", "DETAIL"],
            &table_rows,
            2,
            Some(TableFooter {
                tag: footer.tag,
                tone: footer.tone,
                detail: footer.detail,
            }),
        )
    );
}

fn save_main(runtime: &Runtime) -> Result<ExitCode, String> {
    let start = now_ms();
    let workspace = runtime
        .get("GITHUB_WORKSPACE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir().map_err(|error| error.to_string())?);
    let slot = runtime.state("slot", "");
    if slot.is_empty() {
        return Ok(ExitCode::SUCCESS);
    }
    let is_pr = runtime.get("GITHUB_EVENT_NAME") == Some("pull_request");
    let keys = CacheKeys::build(&slot, is_pr);
    let save_cache = runtime
        .get("CAIRN_CACHE_SAVE_CACHE")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("true");
    if save_cache != "true" {
        let rows = [
            SaveRow {
                badge: "SKIP",
                tone: Tone::Dim,
                name: "Toolchain",
                elapsed: "-".to_string(),
                detail: "readonly".to_string(),
            },
            SaveRow {
                badge: "SKIP",
                tone: Tone::Dim,
                name: "Sources",
                elapsed: "-".to_string(),
                detail: "readonly".to_string(),
            },
            SaveRow {
                badge: "SKIP",
                tone: Tone::Dim,
                name: "Target",
                elapsed: "-".to_string(),
                detail: "readonly".to_string(),
            },
        ];
        render_save_table(
            runtime,
            "R2 Cache Save",
            &slot,
            "readonly",
            &rows,
            SaveTableFooter {
                detail: "read-only mode, 0 uploads (0.0s wall)",
                tag: "PASS",
                tone: Tone::Pass,
            },
        );
        write_summary(
            runtime,
            SaveSummary {
                slot: &slot,
                write_tier: "readonly",
                toolchain_save: "skip (readonly)",
                sources_save: "skip (readonly)",
                target_save: "skip (readonly)",
                save_ms: 0,
            },
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    let bucket = runtime.credential("BUCKET");
    let endpoint = runtime.credential("ENDPOINT");
    let access_key_id = runtime.credential("ACCESS_KEY_ID");
    let secret_access_key = runtime.credential("SECRET_ACCESS_KEY");
    if bucket.is_empty()
        || endpoint.is_empty()
        || access_key_id.is_empty()
        || secret_access_key.is_empty()
    {
        return Ok(ExitCode::SUCCESS);
    }
    let toolchain_hash = runtime.state("toolchain_hash", "");
    let target_dir =
        normalize_workspace_rel_path(&runtime.state("target_dir", "target"), "target")?;
    let extra_target_paths =
        parse_workspace_rel_paths(&runtime.state("extra_target_paths", ""), &target_dir)?;
    let lock_hash = runtime.state("lock_hash", "");
    let config_hash = runtime.state("config_hash", "");
    let build_start_ms_raw = runtime.state("build_start_ms", &now_ms().to_string());
    let build_start_ms = build_start_ms_raw.parse::<i64>().unwrap_or(0);
    let toolchain_hit = runtime.state("toolchain_hit", "false") == "true";
    let sources_hit = runtime.state("sources_exact", "false") == "true";
    let sources_corrupt = runtime.state(SOURCES_CORRUPT_STATE, "false") == "true";
    let from_fallback = runtime.state("target_from_fallback", "false") == "true";
    let restored_tier = runtime.state("target_restored_tier", "");
    let restored_lock_hash = runtime.state("target_restored_lock_hash", "");
    let restored_ws_hash = runtime.state("target_restored_ws_hash", "");
    let restored_config_hash = runtime.state("target_restored_config_hash", "");
    let (cargo_home, rustup_home, _channel, toolchain_dir_name) =
        resolve_rust_paths(&workspace, runtime)?;
    let client = R2Client::new(&endpoint, &bucket, &access_key_id, &secret_access_key)?;
    let fail_on_archive_error = archive_error_input_enabled(runtime);
    let mut archive_failed = false;
    let classify_failure =
        |label: &str, error: &UploadError, archive_failed: &mut bool| -> String {
            let clean = error
                .message()
                .split('\n')
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
                .replace('|', "\\|");
            match classify_save_failure(error, fail_on_archive_error) {
                SaveFailureClass::ArchiveFail => {
                    runtime.log_archive_failure(
                        "R2 Cache Archive Failure",
                        &format!("{label} save failed: {}", error.message()),
                    );
                    *archive_failed = true;
                    format!("archive-error ({clean})")
                }
                SaveFailureClass::ArchiveWarn | SaveFailureClass::Warn => {
                    runtime.warn(&format!("{label} save failed; continuing: {clean}"));
                    format!("error ({clean})")
                }
            }
        };
    let tc_save = match save_toolchain(
        &client,
        ToolchainSaveOptions {
            keys: &keys,
            is_pr,
            toolchain_hash: &toolchain_hash,
            toolchain_hit,
            rustup_home: &rustup_home,
            toolchain_dir_name: &toolchain_dir_name,
            runtime,
        },
    ) {
        Ok(result) => result,
        Err(error) => classify_failure("R2 toolchain", &error, &mut archive_failed),
    };
    let src_save = match save_sources(
        &client,
        SourcesSaveOptions {
            keys: &keys,
            is_pr,
            lock_hash: &lock_hash,
            sources_hit,
            cargo_home: &cargo_home,
            force_upload: sources_corrupt,
        },
    ) {
        Ok(result) => result,
        Err(error) => classify_failure("R2 cargo sources", &error, &mut archive_failed),
    };
    let tgt_save = match save_target(
        &client,
        SaveTargetOptions {
            keys: &keys,
            is_pr,
            workspace: &workspace,
            target_dir: &target_dir,
            extra_target_paths: &extra_target_paths,
            build_start_ms,
            config_hash: &config_hash,
            lock_hash: &lock_hash,
            from_fallback,
            restored_tier: &restored_tier,
            restored_lock_hash: &restored_lock_hash,
            restored_ws_hash: &restored_ws_hash,
            restored_config_hash: &restored_config_hash,
        },
    ) {
        Ok(result) => result,
        Err(error) => classify_failure("R2 target", &error, &mut archive_failed),
    };
    let save_ms = now_ms() - start;
    let rows = [
        save_row("Toolchain", &tc_save),
        save_row("Sources", &src_save),
        save_row("Target", &tgt_save),
    ];
    let saved_count = rows.iter().filter(|row| row.badge == "SAVED").count();
    let warn_count = rows.iter().filter(|row| row.badge == "WARN").count();
    let fail_count = rows.iter().filter(|row| row.badge == "FAIL").count();
    let wall = format_sec(save_ms.max(0) as u64);
    let footer_detail = if fail_count > 0 {
        format!(
            "{saved_count} saved, {fail_count} archive-failed, {warn_count} failed ({wall} wall)"
        )
    } else if warn_count > 0 {
        format!("{saved_count} saved, {warn_count} failed ({wall} wall)")
    } else if saved_count == 0 {
        format!("unchanged, 0 uploads ({wall} wall)")
    } else {
        format!(
            "{saved_count} {} saved ({wall} wall)",
            if saved_count == 1 { "layer" } else { "layers" }
        )
    };
    let (footer_tag, footer_tone) = if fail_count > 0 {
        ("FAIL", Tone::Fail)
    } else if warn_count > 0 {
        ("WARN", Tone::Warn)
    } else {
        ("PASS", Tone::Pass)
    };
    render_save_table(
        runtime,
        "R2 Cache Save",
        &slot,
        &keys.write_tier,
        &rows,
        SaveTableFooter {
            detail: &footer_detail,
            tag: footer_tag,
            tone: footer_tone,
        },
    );
    write_summary(
        runtime,
        SaveSummary {
            slot: &slot,
            write_tier: &keys.write_tier,
            toolchain_save: &tc_save,
            sources_save: &src_save,
            target_save: &tgt_save,
            save_ms,
        },
    )?;
    Ok(if archive_failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

pub(crate) fn run_cli() -> ExitCode {
    let runtime = Runtime::process();
    match save_main(&runtime) {
        Ok(code) => code,
        Err(error) => {
            runtime.warn(&format!("R2 cache save aborted gracefully: {error}"));
            ExitCode::SUCCESS
        }
    }
}

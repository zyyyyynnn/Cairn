// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::archive::{ArchiveError, spawn_tar_zstd_extract};
use super::env::{
    Cell, Runtime, TableCell, TableFooter, Tone, format_mib, format_sec, format_title, now_ms,
    render_table,
};
use super::profile::{
    ARCHIVE_FORMAT, SOURCE_SAVE_STATE, TARGET_PLATFORM, compute_workspace_hashes,
    normalize_workspace_rel_path, parse_fallback_slots, parse_workspace_rel_paths,
    resolve_rust_paths, sanitize_slot,
};
use super::r2::R2Client;
use super::store::{ObjectHead, ObjectStore};
use crate::cache::CacheKeys;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

#[derive(Debug)]
pub(crate) enum ExtractError {
    Archive(ArchiveError),
    Remote(String),
}

impl fmt::Display for ExtractError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Archive(error) => formatter.write_str(error.message()),
            Self::Remote(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ExtractError {}

pub(crate) fn extract_r2_archive(
    store: &dyn ObjectStore,
    key: &str,
    total_size: u64,
    destination: &Path,
) -> Result<(), ExtractError> {
    if let Err(error) = fs::create_dir_all(destination) {
        return Err(ExtractError::Remote(format!(
            "Could not create {}: {error}",
            destination.display()
        )));
    }
    let (mut writer, handle) = spawn_tar_zstd_extract(destination);
    let download = store.download_to_writer(key, total_size, &mut writer);
    drop(writer);
    let extracted = match handle.join() {
        Ok(result) => result.map_err(ExtractError::Archive),
        Err(_) => Err(ExtractError::Archive(ArchiveError::new(
            "tar extractor panicked",
        ))),
    };
    extracted?;
    download.map_err(ExtractError::Remote)?;
    Ok(())
}

pub(crate) fn is_verified(head: &ObjectHead) -> bool {
    head.exists && head.size > 0 && head.meta_value("archive-format") == Some(ARCHIVE_FORMAT)
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ToolchainRestore {
    pub(crate) hit: bool,
    pub(crate) status: String,
    pub(crate) ms: i64,
}

fn restore_toolchain(
    store: &dyn ObjectStore,
    keys: &CacheKeys,
    is_pr: bool,
    toolchain_hash: &str,
    rustup_home: &Path,
    toolchain_dir_name: &str,
    runtime: &Runtime,
) -> Result<ToolchainRestore, String> {
    if !runtime.is_windows() {
        return Ok(ToolchainRestore {
            status: "skip (non-windows)".to_string(),
            ..ToolchainRestore::default()
        });
    }
    let start = now_ms();
    let candidates = if is_pr {
        vec![
            ("main", keys.toolchain_main.as_str()),
            ("pr", keys.toolchain_pr.as_str()),
        ]
    } else {
        vec![("main", keys.toolchain_main.as_str())]
    };
    for (tier, key) in candidates {
        let head = store.head_object(key)?;
        if !is_verified(&head) || head.meta_value("toolchain-hash") != Some(toolchain_hash) {
            continue;
        }
        match extract_r2_archive(store, key, head.size, rustup_home) {
            Ok(()) => {
                return Ok(ToolchainRestore {
                    hit: true,
                    status: format!("hit ({tier}, {})", format_mib(head.size)),
                    ms: now_ms() - start,
                });
            }
            Err(error) => {
                runtime.warn(&format!(
                    "R2 toolchain restore failed for {key}; falling back to rustup: {error}"
                ));
                let _ = fs::remove_dir_all(rustup_home.join("toolchains").join(toolchain_dir_name));
                return Ok(ToolchainRestore {
                    status: "error (fallback)".to_string(),
                    ms: now_ms() - start,
                    ..ToolchainRestore::default()
                });
            }
        }
    }
    Ok(ToolchainRestore {
        status: "miss".to_string(),
        ms: now_ms() - start,
        ..ToolchainRestore::default()
    })
}

pub(crate) use super::restore_sources::restore_sources;
pub(crate) use super::restore_target::{TargetRestoreOptions, restore_target};

fn populate_cargo_sources(workspace: &Path, runtime: &Runtime) -> (bool, i64) {
    let start = now_ms();
    let cargo = runtime
        .get("CARGO")
        .filter(|value| !value.is_empty())
        .unwrap_or("cargo");
    let output = Command::new(cargo)
        .args([
            "metadata",
            "--locked",
            "--all-features",
            "--filter-platform",
            TARGET_PLATFORM,
            "--format-version",
            "1",
        ])
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();
    let elapsed = now_ms() - start;
    match output {
        Ok(output) if output.status.success() => (true, elapsed),
        Ok(output) => {
            let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let suffix = if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            };
            runtime.warn(&format!(
                "cargo metadata pre-fetch exited with status {}{suffix}; continuing build.",
                output.status
            ));
            (false, elapsed)
        }
        Err(error) => {
            runtime.warn(&format!(
                "cargo metadata pre-fetch failed to start: {error}; continuing build."
            ));
            (false, elapsed)
        }
    }
}

struct LayerRow<'a> {
    badge: Cell<'a>,
    name: &'a str,
    ms: u64,
    detail: String,
}

fn layer_row<'a>(name: &'a str, result: &LayerSummary) -> LayerRow<'a> {
    if result.hit {
        let detail = result
            .status
            .strip_prefix("hit (")
            .and_then(|rest| rest.strip_suffix(')'))
            .map(|inner| inner.replace(", ", " \u{00b7} "))
            .unwrap_or_else(|| result.status.clone());
        return LayerRow {
            badge: Cell::new("HIT", Tone::Pass),
            name,
            ms: result.ms.max(0) as u64,
            detail,
        };
    }
    if let Some(inner) = result
        .status
        .strip_prefix("miss (")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return LayerRow {
            badge: Cell::new("MISS", Tone::Warn),
            name,
            ms: result.ms.max(0) as u64,
            detail: format!("cold build \u{00b7} {inner}"),
        };
    }
    if result.status.starts_with("miss") {
        return LayerRow {
            badge: Cell::new("MISS", Tone::Warn),
            name,
            ms: result.ms.max(0) as u64,
            detail: "cold build".to_string(),
        };
    }
    if result.status.starts_with("skip") {
        let detail = result
            .status
            .strip_prefix("skip")
            .map(str::trim)
            .and_then(|rest| rest.strip_prefix('('))
            .and_then(|rest| rest.strip_suffix(')'))
            .unwrap_or(&result.status)
            .to_string();
        return LayerRow {
            badge: Cell::new("SKIP", Tone::Dim),
            name,
            ms: result.ms.max(0) as u64,
            detail,
        };
    }
    if result.status.starts_with("error") {
        return LayerRow {
            badge: Cell::new("WARN", Tone::Warn),
            name,
            ms: result.ms.max(0) as u64,
            detail: result.status.clone(),
        };
    }
    LayerRow {
        badge: Cell::new("MISS", Tone::Warn),
        name,
        ms: result.ms.max(0) as u64,
        detail: "cold build".to_string(),
    }
}

#[derive(Clone)]
struct LayerSummary {
    hit: bool,
    status: String,
    ms: i64,
}

fn finish_layer<T: Default>(
    worker: thread::ScopedJoinHandle<'_, Result<T, String>>,
    layer: &str,
    runtime: &Runtime,
) -> T {
    match worker
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    {
        Ok(hit) => hit,
        Err(error) => {
            runtime.warn(&format!("R2 {layer} restore failed: {error}"));
            T::default()
        }
    }
}

pub(crate) fn restore_main(runtime: &Runtime) -> Result<(), String> {
    let total_start = now_ms();
    let workspace = runtime
        .get("GITHUB_WORKSPACE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir().map_err(|error| error.to_string())?);
    let shared_key = runtime
        .trimmed("CAIRN_CACHE_SHARED_KEY")
        .unwrap_or_default();
    let fallback_keys_raw = runtime
        .trimmed("CAIRN_CACHE_FALLBACK_KEYS")
        .unwrap_or_default();
    let target_dir = normalize_workspace_rel_path(
        runtime.get("CAIRN_CACHE_TARGET_DIR").unwrap_or("target"),
        "target",
    )?;
    let extra_target_paths = parse_workspace_rel_paths(
        runtime.get("CAIRN_CACHE_EXTRA_TARGET_PATHS").unwrap_or(""),
        &target_dir,
    )?;
    let bucket = runtime.credential("BUCKET");
    let endpoint = runtime.credential("ENDPOINT");
    let access_key_id = runtime.credential("ACCESS_KEY_ID");
    let secret_access_key = runtime.credential("SECRET_ACCESS_KEY");
    if shared_key.is_empty()
        || bucket.is_empty()
        || endpoint.is_empty()
        || access_key_id.is_empty()
        || secret_access_key.is_empty()
    {
        return Err("Missing required R2 cache inputs.".to_string());
    }
    let slot = sanitize_slot(&shared_key);
    let fallback_slots = parse_fallback_slots(&fallback_keys_raw, &slot);
    let is_pr = runtime.get("GITHUB_EVENT_NAME") == Some("pull_request");
    let keys = CacheKeys::build(&slot, is_pr);
    let (cargo_home, rustup_home, _channel, toolchain_dir_name) =
        resolve_rust_paths(&workspace, runtime)?;
    let hashes = compute_workspace_hashes(&workspace);
    let config_hash = hashes
        .config_hash_for(Some(&target_dir))
        .ok_or_else(|| format!("Invalid cache target directory `{target_dir}`"))?;
    let store = R2Client::new(&endpoint, &bucket, &access_key_id, &secret_access_key)?;
    let (tc_res, mut src_res, tgt_res, compiler_mode) = thread::scope(|scope| {
        let toolchain = scope.spawn(|| {
            restore_toolchain(
                &store,
                &keys,
                is_pr,
                &hashes.toolchain_hash,
                &rustup_home,
                &toolchain_dir_name,
                runtime,
            )
        });
        let sources = scope.spawn(|| {
            restore_sources(
                &store,
                &keys,
                is_pr,
                &hashes.lock_hash,
                &cargo_home,
                runtime,
            )
        });
        let target = scope.spawn(|| {
            restore_target(
                &store,
                TargetRestoreOptions {
                    slot: &keys.slot,
                    fallback_slots: &fallback_slots,
                    is_pr,
                    config_hash: &config_hash,
                    lock_hash: &hashes.lock_hash,
                    workspace: &workspace,
                    target_dir: &target_dir,
                    extra_target_paths: &extra_target_paths,
                },
                runtime,
            )
        });
        let compiler_mode = (runtime.get("CAIRN_CACHE_CHECK_SCCACHE") == Some("true"))
            .then(|| super::budget::compiler_cache_mode(store.list_objects(""), runtime));
        (
            finish_layer(toolchain, "toolchain", runtime),
            finish_layer(sources, "sources", runtime),
            finish_layer(target, "target", runtime),
            compiler_mode,
        )
    });

    if let Some(mode) = compiler_mode {
        runtime
            .export_env("CAIRN_CACHE_SCCACHE_MODE", mode)
            .map_err(|error| error.to_string())?;
    }

    let sources_ready = if src_res.exact {
        true
    } else {
        let (ok, prefetch_ms) = populate_cargo_sources(&workspace, runtime);
        if ok {
            src_res.ms += prefetch_ms;
            src_res.status = if src_res.hit {
                format!("{} + pre-fetched", src_res.status)
            } else {
                format!(
                    "miss (pre-fetched {})",
                    format_sec(prefetch_ms.max(0) as u64)
                )
            };
        } else if !src_res.hit {
            src_res.ms += prefetch_ms;
            src_res.status = "miss (pre-fetch failed)".to_string();
        }
        ok
    };

    let build_start_ms = now_ms();
    let total_ms = build_start_ms - total_start;
    let mtime_note = match &tgt_res.mtime {
        Some(mtime) if !mtime.skipped_reason.is_empty() => {
            format!("skipped ({})", mtime.skipped_reason)
        }
        Some(mtime) => format!(
            "{} fresh, {} modified, {} added, {} deleted",
            mtime.restored, mtime.modified, mtime.added, mtime.deleted
        ),
        None => "n/a".to_string(),
    };
    let mode = runtime.output_mode();
    let tc_summary = LayerSummary {
        hit: tc_res.hit,
        status: tc_res.status.clone(),
        ms: tc_res.ms,
    };
    let src_summary = LayerSummary {
        hit: src_res.hit,
        status: src_res.status.clone(),
        ms: src_res.ms,
    };
    let tgt_summary = LayerSummary {
        hit: tgt_res.hit,
        status: tgt_res.status.clone(),
        ms: tgt_res.ms,
    };
    let rows = [
        layer_row("Toolchain", &tc_summary),
        layer_row("Sources", &src_summary),
        layer_row("Target", &tgt_summary),
    ];
    let ws_badge = match &tgt_res.mtime {
        Some(mtime) if mtime.skipped_reason.is_empty() => Cell::new("FRESH", Tone::Pass),
        _ => Cell::new("SKIP", Tone::Dim),
    };
    let hits = [tc_res.hit, src_res.hit, tgt_res.hit]
        .into_iter()
        .filter(|hit| *hit)
        .count();
    let footer_detail = if hits == 3 {
        format!(
            "3/3 cache layers hit ({} wall)",
            format_sec(total_ms.max(0) as u64)
        )
    } else {
        format!(
            "{hits}/3 cache layers hit ({} wall)",
            format_sec(total_ms.max(0) as u64)
        )
    };
    let footer = if hits == 3 {
        TableFooter {
            tag: "PASS",
            tone: Tone::Pass,
            detail: &footer_detail,
        }
    } else {
        TableFooter {
            tag: "INFO",
            tone: Tone::Accent,
            detail: &footer_detail,
        }
    };
    let elapsed = rows
        .iter()
        .map(|row| format_sec(row.ms))
        .collect::<Vec<_>>();
    let ws_elapsed = "-".to_string();
    let detail_strings = rows
        .iter()
        .map(|row| row.detail.clone())
        .collect::<Vec<_>>();
    let mut table_rows = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            vec![
                TableCell::Styled(row.badge),
                TableCell::Text(row.name),
                TableCell::Text(&elapsed[index]),
                TableCell::Text(&detail_strings[index]),
            ]
        })
        .collect::<Vec<_>>();
    table_rows.push(vec![
        TableCell::Styled(ws_badge),
        TableCell::Text("Workspace"),
        TableCell::Text(&ws_elapsed),
        TableCell::Text(&mtime_note),
    ]);
    println!(
        "{}\n",
        format_title(
            mode,
            "R2 Cache Restore",
            &format!("{slot} \u{00b7} tier={}", keys.write_tier)
        )
    );
    println!(
        "{}",
        render_table(
            mode,
            &["STATUS", "LAYER", "ELAPSED", "DETAIL"],
            &table_rows,
            2,
            Some(footer),
        )
    );

    let export_state = |name: &str, value: &str| {
        runtime
            .export_state(name, value)
            .map_err(|error| error.to_string())
    };
    export_state("slot", &slot)?;
    export_state("target_dir", &target_dir)?;
    export_state("extra_target_paths", &extra_target_paths.join(","))?;
    export_state("toolchain_hash", &hashes.toolchain_hash)?;
    export_state("lock_hash", &hashes.lock_hash)?;
    export_state("config_hash", &config_hash)?;
    export_state("build_start_ms", &build_start_ms.to_string())?;
    export_state("toolchain_hit", &tc_res.hit.to_string())?;
    export_state(
        SOURCE_SAVE_STATE,
        match (sources_ready, src_res.corrupt, src_res.exact) {
            (false, _, _) => "incomplete",
            (true, true, _) => "repair",
            (true, false, true) => "hit",
            (true, false, false) => "publish",
        },
    )?;
    export_state("target_from_fallback", &tgt_res.from_fallback.to_string())?;
    export_state("target_restored_tier", &tgt_res.tier)?;
    export_state("target_restored_lock_hash", &tgt_res.lock_hash)?;
    export_state("target_restored_ws_hash", &tgt_res.ws_hash)?;
    export_state("target_restored_config_hash", &tgt_res.config_hash)?;
    export_state(
        "restore_tc_status",
        &format!(
            "{} ({})",
            tc_res.status,
            format_sec(tc_res.ms.max(0) as u64)
        ),
    )?;
    export_state(
        "restore_src_status",
        &format!(
            "{} ({})",
            src_res.status,
            format_sec(src_res.ms.max(0) as u64)
        ),
    )?;
    export_state("restore_src_tier", &src_res.tier)?;
    export_state(
        "restore_tgt_status",
        &format!(
            "{} ({})",
            tgt_res.status,
            format_sec(tgt_res.ms.max(0) as u64)
        ),
    )?;
    export_state("restore_mtime_note", &mtime_note)?;
    if let Some(mtime) = &tgt_res.mtime {
        export_state("restore_workspace_src_hash", &mtime.workspace_src_hash)?;
        if mtime.skipped_reason.is_empty() && !tgt_res.from_fallback && !mtime.nsh_inputs_changed {
            export_state("nsh_inputs_fresh", "true")?;
        }
    }
    export_state("restore_total_ms", &total_ms.to_string())?;
    let save_cache = runtime
        .get("CAIRN_CACHE_SAVE_CACHE")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("true");
    runtime
        .export_env("CAIRN_CACHE_SAVE_CACHE", save_cache)
        .map_err(|error| error.to_string())?;
    let fail_policy = runtime
        .get("CAIRN_CACHE_FAIL_ON_ARCHIVE_ERROR")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("true");
    runtime
        .export_env("CAIRN_CACHE_FAIL_ON_ARCHIVE_ERROR", fail_policy)
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub(crate) fn run_cli() {
    let runtime = Runtime::process();
    if let Err(error) = restore_main(&runtime) {
        runtime.warn(&format!("R2 cache restore aborted gracefully: {error}"));
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::env::{Runtime, format_mib, now_ms};
use super::manifest::{MtimeRestore, restore_workspace_mtimes};
use super::restore::{extract_r2_archive, is_verified};
use super::store::{ObjectHead, ObjectStore};
use crate::cache::CacheKeys;
use std::fs;
use std::path::Path;

#[derive(Clone, Debug, Default)]
pub(crate) struct TargetRestore {
    pub(crate) hit: bool,
    pub(crate) from_fallback: bool,
    pub(crate) tier: String,
    pub(crate) lock_hash: String,
    pub(crate) ws_hash: String,
    pub(crate) config_hash: String,
    pub(crate) status: String,
    pub(crate) ms: i64,
    pub(crate) mtime: Option<MtimeRestore>,
}

struct TargetCandidate {
    tier: &'static str,
    slot: String,
    key: String,
    head: ObjectHead,
    saved_at: f64,
}

fn select_best_target_candidate(
    store: &dyn ObjectStore,
    slot: &str,
    is_pr: bool,
    config_hash: &str,
    lock_hash: &str,
    target_dir: &str,
) -> Result<Option<TargetCandidate>, String> {
    let keys = CacheKeys::build(slot, is_pr);
    let probe_list = if is_pr {
        vec![
            ("pr", keys.target_pr.clone()),
            ("main", keys.target_main.clone()),
        ]
    } else {
        vec![("main", keys.target_main.clone())]
    };
    let mut compatible = Vec::new();
    for (tier, key) in probe_list {
        let head = store.head_object(&key)?;
        if is_verified(&head)
            && head.meta_value("config-hash") == Some(config_hash)
            && head.meta_value("target-dir").unwrap_or("target") == target_dir
        {
            let saved_at = head
                .meta_value("saved-at")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
                .unwrap_or(0.0);
            compatible.push(TargetCandidate {
                tier,
                slot: slot.to_string(),
                key,
                head,
                saved_at,
            });
        }
    }
    compatible.sort_by(|a, b| {
        let a_exact = a.head.meta_value("lock-hash") == Some(lock_hash);
        let b_exact = b.head.meta_value("lock-hash") == Some(lock_hash);
        b_exact
            .cmp(&a_exact)
            .then_with(|| {
                b.saved_at
                    .partial_cmp(&a.saved_at)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| (b.tier == "pr").cmp(&(a.tier == "pr")))
    });
    Ok(compatible.into_iter().next())
}

pub(crate) struct TargetRestoreOptions<'a> {
    pub(crate) slot: &'a str,
    pub(crate) fallback_slots: &'a [String],
    pub(crate) is_pr: bool,
    pub(crate) config_hash: &'a str,
    pub(crate) lock_hash: &'a str,
    pub(crate) workspace: &'a Path,
    pub(crate) target_dir: &'a str,
    pub(crate) extra_target_paths: &'a [String],
}

pub(crate) fn restore_target(
    store: &dyn ObjectStore,
    options: TargetRestoreOptions<'_>,
    runtime: &Runtime,
) -> Result<TargetRestore, String> {
    let start = now_ms();
    let mut best = select_best_target_candidate(
        store,
        options.slot,
        options.is_pr,
        options.config_hash,
        options.lock_hash,
        options.target_dir,
    )?;
    let mut from_fallback = false;
    if best.is_none() {
        for fallback in options.fallback_slots {
            if let Some(candidate) = select_best_target_candidate(
                store,
                fallback,
                options.is_pr,
                options.config_hash,
                options.lock_hash,
                options.target_dir,
            )? {
                best = Some(candidate);
                from_fallback = true;
                break;
            }
        }
    }
    let Some(best) = best else {
        return Ok(TargetRestore {
            status: "miss".to_string(),
            ms: now_ms() - start,
            ..TargetRestore::default()
        });
    };
    let target_dir = options.target_dir;
    let workspace = options.workspace;
    match extract_r2_archive(store, &best.key, best.head.size, workspace) {
        Ok(()) => {
            let mtime = match restore_workspace_mtimes(workspace, target_dir) {
                Ok(mtime) => mtime,
                Err(error) => {
                    runtime.warn(&format!(
                        "R2 target restore failed for {}; starting with clean {target_dir}/: {error}",
                        best.key
                    ));
                    cleanup_target(workspace, target_dir, options.extra_target_paths);
                    return Ok(TargetRestore {
                        status: format!("error (clean {target_dir})"),
                        ms: now_ms() - start,
                        ..TargetRestore::default()
                    });
                }
            };
            let match_kind = if from_fallback {
                format!("sibling:{}", best.slot)
            } else if best.head.meta_value("lock-hash") == Some(options.lock_hash) {
                "exact".to_string()
            } else {
                "lock-fallback".to_string()
            };
            Ok(TargetRestore {
                hit: true,
                from_fallback,
                tier: best.tier.to_string(),
                lock_hash: best.head.meta_value("lock-hash").unwrap_or("").to_string(),
                ws_hash: best.head.meta_value("ws-hash").unwrap_or("").to_string(),
                config_hash: best
                    .head
                    .meta_value("config-hash")
                    .unwrap_or("")
                    .to_string(),
                status: format!(
                    "hit ({}/{}, {})",
                    best.tier,
                    match_kind,
                    format_mib(best.head.size)
                ),
                ms: now_ms() - start,
                mtime: Some(mtime),
            })
        }
        Err(error) => {
            runtime.warn(&format!(
                "R2 target restore failed for {}; starting with clean {target_dir}/: {error}",
                best.key
            ));
            cleanup_target(workspace, target_dir, options.extra_target_paths);
            Ok(TargetRestore {
                status: format!("error (clean {target_dir})"),
                ms: now_ms() - start,
                ..TargetRestore::default()
            })
        }
    }
}

fn cleanup_target(workspace: &Path, target_dir: &str, extra_target_paths: &[String]) {
    let mut paths = vec![target_dir.to_string()];
    paths.extend(extra_target_paths.iter().cloned());
    for relative in paths {
        let _ = fs::remove_dir_all(workspace.join(relative));
    }
}

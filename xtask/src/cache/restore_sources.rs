// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::env::{Runtime, format_mib, now_ms};
use super::profile::SOURCE_SCOPE;
use super::restore::{ExtractError, extract_r2_archive, is_verified};
use super::store::{ObjectHead, ObjectStore};
use crate::cache::CacheKeys;
use std::fs;
use std::path::Path;
use std::thread;

fn clear_cargo_sources(cargo_home: &Path) {
    for relative in ["registry", "git"] {
        let _ = fs::remove_dir_all(cargo_home.join(relative));
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SourcesRestore {
    pub(crate) hit: bool,
    pub(crate) exact: bool,
    pub(crate) corrupt: bool,
    pub(crate) tier: String,
    pub(crate) status: String,
    pub(crate) ms: i64,
}

struct SourceCandidate {
    tier: &'static str,
    keys: [String; 3],
    sizes: [u64; 3],
    bytes: u64,
    saved_at: u64,
}

fn extract_source_shards(
    store: &dyn ObjectStore,
    candidate: &SourceCandidate,
    cargo_home: &Path,
) -> Result<(), String> {
    let results: Vec<Result<(), ExtractError>> = thread::scope(|scope| {
        let handles = candidate
            .keys
            .iter()
            .zip(candidate.sizes.iter())
            .map(|(key, size)| {
                scope.spawn(move || extract_r2_archive(store, key, *size, cargo_home))
            })
            .collect::<Vec<_>>();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err(ExtractError::Remote("extract worker panicked".into())))
            })
            .collect()
    });
    for result in results {
        result.map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub(crate) fn complete_source_lock(head: &ObjectHead) -> Option<&str> {
    if !is_verified(head) || head.meta_value("source-scope") != Some(SOURCE_SCOPE) {
        return None;
    }
    head.meta_value("lock-hash").filter(|lock| !lock.is_empty())
}

pub(crate) fn restore_sources(
    store: &dyn ObjectStore,
    keys: &CacheKeys,
    is_pr: bool,
    lock_hash: &str,
    cargo_home: &Path,
    runtime: &Runtime,
) -> Result<SourcesRestore, String> {
    let start = now_ms();
    let mut fallbacks = Vec::new();
    let mut failed_exact = false;
    let tiers = [("pr", &keys.sources_pr), ("main", &keys.sources_main)];
    for (tier, shard_keys) in tiers.into_iter().skip(usize::from(!is_pr)) {
        let heads = thread::scope(|scope| {
            let requests = shard_keys
                .each_ref()
                .map(|key| scope.spawn(|| store.head_object(key)));
            requests
                .into_iter()
                .map(|request| {
                    request
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                })
                .collect::<Result<Vec<_>, _>>()
        })?;
        if !heads.iter().all(is_verified) {
            continue;
        }
        let locks = heads
            .iter()
            .map(|head| head.meta_value("lock-hash").unwrap_or("").to_string())
            .collect::<Vec<_>>();
        if locks[0].is_empty() || locks.iter().any(|lock| lock != &locks[0]) {
            continue;
        }
        let bytes = heads.iter().map(|head| head.size).sum::<u64>();
        let saved_at = heads
            .iter()
            .map(|head| {
                head.meta_value("saved-at")
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| value.is_finite() && *value > 0.0)
                    .unwrap_or(0.0) as u64
            })
            .max()
            .unwrap_or(0);
        let candidate = SourceCandidate {
            tier,
            keys: shard_keys.clone(),
            sizes: [heads[0].size, heads[1].size, heads[2].size],
            bytes,
            saved_at,
        };
        if !heads
            .iter()
            .all(|head| complete_source_lock(head) == Some(lock_hash))
        {
            fallbacks.push(candidate);
            continue;
        }
        match extract_source_shards(store, &candidate, cargo_home) {
            Ok(()) => {
                if runtime.get("CARGO_NET_OFFLINE") != Some("false") {
                    runtime
                        .export_env("CARGO_NET_OFFLINE", "true")
                        .map_err(|error| error.to_string())?;
                }
                return Ok(SourcesRestore {
                    hit: true,
                    exact: true,
                    corrupt: failed_exact,
                    tier: candidate.tier.to_string(),
                    status: format!(
                        "hit ({}, {}, {} shards)",
                        candidate.tier,
                        format_mib(candidate.bytes),
                        candidate.keys.len()
                    ),
                    ms: now_ms() - start,
                });
            }
            Err(error) => {
                runtime.warn(&format!(
                    "R2 cargo sources restore failed for {}: {error}",
                    candidate.tier
                ));
                clear_cargo_sources(cargo_home);
                failed_exact = true;
            }
        }
    }

    fallbacks.sort_by_key(|entry| std::cmp::Reverse(entry.saved_at));
    if let Some(latest) = fallbacks.first() {
        match extract_source_shards(store, latest, cargo_home) {
            Ok(()) => {
                return Ok(SourcesRestore {
                    hit: true,
                    exact: false,
                    corrupt: failed_exact,
                    tier: latest.tier.to_string(),
                    status: format!(
                        "hit ({}/fallback, {}, {} shards)",
                        latest.tier,
                        format_mib(latest.bytes),
                        latest.keys.len()
                    ),
                    ms: now_ms() - start,
                });
            }
            Err(error) => {
                runtime.warn(&format!(
                    "R2 cargo sources fallback restore failed for {}: {error}",
                    latest.tier
                ));
                clear_cargo_sources(cargo_home);
                return Ok(SourcesRestore {
                    corrupt: true,
                    status: "error (fallback)".to_string(),
                    ms: now_ms() - start,
                    ..SourcesRestore::default()
                });
            }
        }
    }
    if failed_exact {
        return Ok(SourcesRestore {
            corrupt: true,
            status: "error (fallback)".to_string(),
            ms: now_ms() - start,
            ..SourcesRestore::default()
        });
    }
    Ok(SourcesRestore {
        status: "miss".to_string(),
        ms: now_ms() - start,
        ..SourcesRestore::default()
    })
}

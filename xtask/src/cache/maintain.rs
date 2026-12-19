// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::budget::{GC_TARGET_BYTES, Inventory, WRITE_LIMIT_BYTES, prune_sccache};
use super::env::{Runtime, Tone, format_mib, format_title, now_ms, paint, render_table};
use super::profile::{
    ARCHIVE_FORMAT, R2_PREFIX, SOURCE_ARCHIVE_SHARDS, WorkspaceHashes, compute_workspace_hashes,
    source_archive_keys,
};
use super::r2::R2Client;
use super::store::parse_last_modified_ms;
use super::store::{ListedObject, ObjectHead, ObjectStore};
use crate::cache_slots::KEEP_ALIVE_PR_SLOTS;
use std::collections::{BTreeMap, BTreeSet};
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;

const FREE_TIER_BYTES: u64 = 10_000_000_000;
const FREE_TIER_WARNING_RATIO: f64 = 0.85;
const MUTANTS_SLOT: &str = "windows-mutants";
const RETIRED_TARGET_SLOTS: [&str; 3] = [
    "windows-forge-release",
    "windows-test-desktop-fixtures",
    "windows-release-uninstall-main",
];
const MUTANTS_RETENTION_MS: i64 = 14 * 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MaintenanceAction {
    Delete,
    Refresh,
    Keep,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MaintenanceDecision {
    pub(crate) action: MaintenanceAction,
    pub(crate) reason: &'static str,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct MainHashes {
    pub(crate) toolchain: Option<String>,
    pub(crate) sources: Option<String>,
}

pub(crate) fn classify_object(
    key: &str,
    head: &ObjectHead,
    hashes: &WorkspaceHashes,
    main_hashes: &MainHashes,
    now: i64,
) -> MaintenanceDecision {
    if !head.exists || head.size == 0 || head.meta_value("archive-format") != Some(ARCHIVE_FORMAT) {
        return MaintenanceDecision {
            action: MaintenanceAction::Delete,
            reason: "unverified format",
        };
    }
    if key.starts_with(&format!("{R2_PREFIX}/toolchain/")) {
        if head.meta_value("toolchain-hash") != Some(hashes.toolchain_hash.as_str()) {
            return MaintenanceDecision {
                action: MaintenanceAction::Delete,
                reason: "stale toolchain",
            };
        }
        let is_main = key.starts_with(&format!("{R2_PREFIX}/toolchain/main/"));
        if !is_main && main_hashes.toolchain.as_deref() == head.meta_value("toolchain-hash") {
            return MaintenanceDecision {
                action: MaintenanceAction::Delete,
                reason: "duplicate of main toolchain",
            };
        }
        return MaintenanceDecision {
            action: if is_main {
                MaintenanceAction::Refresh
            } else {
                MaintenanceAction::Keep
            },
            reason: if is_main {
                "active main toolchain"
            } else {
                "active pr toolchain"
            },
        };
    }
    if key.starts_with(&format!("{R2_PREFIX}/sources/")) {
        let file_name = key.rsplit('/').next().unwrap_or("");
        let shard = file_name
            .strip_prefix("windows-x64-")
            .and_then(|value| value.strip_suffix(".tar.zst"))
            .unwrap_or("");
        if !SOURCE_ARCHIVE_SHARDS.contains(&shard) {
            return MaintenanceDecision {
                action: MaintenanceAction::Delete,
                reason: "retired sources archive",
            };
        }
        if head.meta_value("lock-hash") != Some(hashes.lock_hash.as_str()) {
            return MaintenanceDecision {
                action: MaintenanceAction::Delete,
                reason: "stale lockfile sources",
            };
        }
        let is_main = key.starts_with(&format!("{R2_PREFIX}/sources/main/"));
        if !is_main && main_hashes.sources.as_deref() == head.meta_value("lock-hash") {
            return MaintenanceDecision {
                action: MaintenanceAction::Delete,
                reason: "duplicate of main sources",
            };
        }
        return MaintenanceDecision {
            action: if is_main {
                MaintenanceAction::Refresh
            } else {
                MaintenanceAction::Keep
            },
            reason: if is_main {
                "active main sources"
            } else {
                "active pr sources"
            },
        };
    }
    if let Some(rest) = key.strip_prefix(&format!("{R2_PREFIX}/target/main/")) {
        let config_hash = hashes.config_hash_for(head.meta_value("target-dir"));
        if head.meta_value("config-hash") != config_hash.as_deref() || config_hash.is_none() {
            return MaintenanceDecision {
                action: MaintenanceAction::Delete,
                reason: "stale main config",
            };
        }
        let slot = rest.strip_suffix(".tar.zst").unwrap_or(rest);
        if RETIRED_TARGET_SLOTS.contains(&slot) {
            return MaintenanceDecision {
                action: MaintenanceAction::Delete,
                reason: "retired target slot",
            };
        }
        if slot == MUTANTS_SLOT {
            let saved_at = head
                .meta_value("saved-at")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value > 0.0)
                .unwrap_or(0.0) as i64;
            let last_modified = parse_last_modified_ms(&head.last_modified);
            let modified_ms = if last_modified > 0 {
                last_modified
            } else {
                saved_at
            };
            if modified_ms > 0 && now - modified_ms > MUTANTS_RETENTION_MS {
                return MaintenanceDecision {
                    action: MaintenanceAction::Delete,
                    reason: "stale mutants target",
                };
            }
            return MaintenanceDecision {
                action: MaintenanceAction::Keep,
                reason: if modified_ms > 0 {
                    "mutants target within retention"
                } else {
                    "mutants target retained (timestamp unknown)"
                },
            };
        }
        if !super::budget::registered_main_slot(slot) {
            return MaintenanceDecision {
                action: MaintenanceAction::Keep,
                reason: "unregistered main target",
            };
        }
        return MaintenanceDecision {
            action: MaintenanceAction::Refresh,
            reason: "active main target",
        };
    }
    if let Some(rest) = key.strip_prefix(&format!("{R2_PREFIX}/target/pr/")) {
        let config_hash = hashes.config_hash_for(head.meta_value("target-dir"));
        if head.meta_value("config-hash") != config_hash.as_deref() || config_hash.is_none() {
            return MaintenanceDecision {
                action: MaintenanceAction::Delete,
                reason: "stale pr config",
            };
        }
        let slot = rest.strip_suffix(".tar.zst").unwrap_or(rest);
        if RETIRED_TARGET_SLOTS.contains(&slot) {
            return MaintenanceDecision {
                action: MaintenanceAction::Delete,
                reason: "retired target slot",
            };
        }
        if KEEP_ALIVE_PR_SLOTS.contains(&slot) {
            return MaintenanceDecision {
                action: MaintenanceAction::Refresh,
                reason: "active pr-only target",
            };
        }
        return MaintenanceDecision {
            action: MaintenanceAction::Keep,
            reason: "active pr target",
        };
    }
    MaintenanceDecision {
        action: MaintenanceAction::Delete,
        reason: "unknown key",
    }
}

#[derive(Default)]
pub(crate) struct PoolOutcome {
    pub(crate) deleted: usize,
    pub(crate) deleted_bytes: u64,
    pub(crate) refreshed: usize,
    pub(crate) covered_pr_bytes: u64,
    pub(crate) kept: usize,
    pub(crate) remaining_bytes: u64,
}

fn parallel_map<T: Sync, U: Send>(
    items: &[T],
    operation: impl Fn(&T) -> Result<U, String> + Sync,
) -> Result<Vec<U>, String> {
    let chunk_size = items.len().div_ceil(8).max(1);
    thread::scope(|scope| {
        let workers = items
            .chunks(chunk_size)
            .map(|chunk| {
                scope.spawn(|| chunk.iter().map(&operation).collect::<Result<Vec<_>, _>>())
            })
            .collect::<Vec<_>>();
        let mut results = Vec::with_capacity(items.len());
        for worker in workers {
            results.extend(
                worker
                    .join()
                    .map_err(|_| "R2 maintenance worker panicked")??,
            );
        }
        Ok(results)
    })
}

fn run_pool(
    store: &Arc<dyn ObjectStore>,
    objects: &[ListedObject],
    hashes: &WorkspaceHashes,
    main_hashes: &MainHashes,
) -> Result<PoolOutcome, String> {
    let now = now_ms();
    let inspected = parallel_map(objects, |object| {
        let head = store.head_object(&object.key)?;
        let decision = classify_object(&object.key, &head, hashes, main_hashes, now);
        Ok((head, decision.action))
    })?;
    let main_prefix = format!("{R2_PREFIX}/target/main/");
    let pr_prefix = format!("{R2_PREFIX}/target/pr/");
    let mut main_targets = BTreeMap::new();
    for (object, (head, action)) in objects.iter().zip(&inspected) {
        if *action == MaintenanceAction::Refresh
            && let Some(slot) = object.key.strip_prefix(&main_prefix)
            && head.meta_value("lock-hash") == Some(hashes.lock_hash.as_str())
        {
            main_targets.insert(slot, head);
        }
    }
    let mut outcome = PoolOutcome::default();
    let mut operations = Vec::new();
    for (object, (head, action)) in objects.iter().zip(&inspected) {
        if !head.exists {
            continue;
        }
        let size = head.size;
        if *action == MaintenanceAction::Refresh
            && let Some(slot) = object.key.strip_prefix(&pr_prefix)
            && let Some(main) = main_targets.get(slot)
            && main.meta_value("lock-hash") == head.meta_value("lock-hash")
            && main.meta_value("config-hash") == head.meta_value("config-hash")
            && main.meta_value("target-dir").unwrap_or("target")
                == head.meta_value("target-dir").unwrap_or("target")
        {
            outcome.covered_pr_bytes += size;
            outcome.kept += 1;
            outcome.remaining_bytes += size;
            continue;
        }
        match action {
            MaintenanceAction::Keep => {
                outcome.kept += 1;
                outcome.remaining_bytes += size;
            }
            MaintenanceAction::Refresh => {
                outcome.refreshed += 1;
                outcome.remaining_bytes += size;
                operations.push((&object.key, Some(&head.meta)));
            }
            MaintenanceAction::Delete => {
                outcome.deleted += 1;
                outcome.deleted_bytes += size;
                operations.push((&object.key, None));
            }
        }
    }
    parallel_map(&operations, |(key, metadata)| match metadata {
        Some(meta) => store.copy_object_in_place(key, meta),
        None => store.delete_object(key),
    })?;
    Ok(outcome)
}

fn plural_object(count: usize) -> String {
    format!("{count} {}", if count == 1 { "object" } else { "objects" })
}

fn maintain(runtime: &Runtime) -> Result<(), String> {
    let bucket = runtime.credential("BUCKET");
    let endpoint = runtime.credential("ENDPOINT");
    let access_key_id = runtime.credential("ACCESS_KEY_ID");
    let secret_access_key = runtime.credential("SECRET_ACCESS_KEY");
    let mode = runtime.output_mode();
    if bucket.is_empty()
        || endpoint.is_empty()
        || access_key_id.is_empty()
        || secret_access_key.is_empty()
    {
        println!(
            "{}\n",
            format_title(mode, "Cloudflare R2 Cache Maintenance", "")
        );
        println!(
            "  {}  R2 credentials not configured",
            paint(mode, Tone::Dim, "SKIP")
        );
        return Ok(());
    }
    let workspace = runtime
        .get("GITHUB_WORKSPACE")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or(std::env::current_dir().map_err(|error| error.to_string())?);
    let hashes = compute_workspace_hashes(&workspace);
    let client = R2Client::new(&endpoint, &bucket, &access_key_id, &secret_access_key)?;
    let store: Arc<dyn ObjectStore> = Arc::new(client);
    let objects = store.list_objects("")?;
    let object_count = objects.len();
    let Inventory {
        archives,
        compiler,
        legacy,
        unknown_count,
        unknown_bytes,
        total_bytes: total_bytes_before,
    } = Inventory::from_objects(objects);
    if unknown_count > 0 {
        runtime.warn(&format!(
            "Retained {unknown_count} objects outside registered R2 prefixes ({})",
            format_mib(unknown_bytes)
        ));
    }
    let mut refreshed = 0usize;
    let mut kept = 0usize;
    let mut deleted = 0usize;
    let mut deleted_bytes = 0u64;
    for batch in legacy.chunks(1000) {
        let keys = batch
            .iter()
            .map(|object| object.key.clone())
            .collect::<Vec<_>>();
        let result = store.delete_objects(&keys)?;
        let deleted_keys = result.deleted_keys.iter().cloned().collect::<BTreeSet<_>>();
        deleted += deleted_keys.len();
        deleted_bytes += batch
            .iter()
            .filter(|object| deleted_keys.contains(&object.key))
            .map(|object| object.size)
            .sum::<u64>();
        if !result.failures.is_empty() {
            let detail = result
                .failures
                .iter()
                .map(|failure| format!("{}: {}", failure.key, failure.code))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(format!("legacy object batch delete failures: {detail}"));
        }
    }
    let main_toolchain_head =
        store.head_object(&format!("{R2_PREFIX}/toolchain/main/windows-x64.tar.zst"))?;
    let mut main_source_locks = Vec::new();
    for key in source_archive_keys("main") {
        let head = store.head_object(&key)?;
        main_source_locks.push(if head.exists {
            head.meta_value("lock-hash").map(str::to_string)
        } else {
            None
        });
    }
    let main_sources_hash = if main_source_locks[0].is_some()
        && main_source_locks
            .iter()
            .all(|lock| lock == &main_source_locks[0])
    {
        main_source_locks[0].clone()
    } else {
        None
    };
    let main_hashes = MainHashes {
        toolchain: if main_toolchain_head.exists {
            main_toolchain_head
                .meta_value("toolchain-hash")
                .map(str::to_string)
        } else {
            None
        },
        sources: main_sources_hash,
    };
    let pool = run_pool(&store, &archives, &hashes, &main_hashes)?;
    refreshed += pool.refreshed;
    kept += pool.kept;
    deleted += pool.deleted;
    deleted_bytes += pool.deleted_bytes;
    let sccache = prune_sccache(
        store.as_ref(),
        &compiler,
        pool.remaining_bytes + unknown_bytes,
        now_ms(),
    )?;
    let remaining_bytes = pool.remaining_bytes;
    let total_active_bytes = remaining_bytes + sccache.remaining_bytes + unknown_bytes;
    if remaining_bytes + unknown_bytes > GC_TARGET_BYTES {
        runtime.warn("Protected objects alone exceed the GC target. Only sccache entries are eligible for budget eviction.");
    }
    let quota_percent = format!(
        "{:.1}",
        total_active_bytes as f64 / FREE_TIER_BYTES as f64 * 100.0
    );
    if total_active_bytes as f64 / FREE_TIER_BYTES as f64 > FREE_TIER_WARNING_RATIO {
        runtime.warn(&format!(
            "Active R2 storage {} exceeds the free-tier warning threshold ({quota_percent}%)",
            format_mib(total_active_bytes)
        ));
    }
    let rows = [
        (
            "Scanned",
            format!(
                "{} ({})",
                plural_object(object_count),
                format_mib(total_bytes_before)
            ),
        ),
        (
            "Refreshed",
            format!("{} (TTL keep-alive)", plural_object(refreshed)),
        ),
        ("Kept", plural_object(kept)),
        (
            "PR targets covered by main (no renewal)",
            format_mib(pool.covered_pr_bytes),
        ),
        (
            "Deleted",
            format!(
                "{} ({} legacy/stale)",
                plural_object(deleted),
                format_mib(deleted_bytes)
            ),
        ),
        (
            "sccache pruned",
            format!(
                "{} ({} by age and last modification)",
                plural_object(sccache.pruned),
                format_mib(sccache.pruned_bytes)
            ),
        ),
        ("GC target", format_mib(GC_TARGET_BYTES)),
        ("sccache write threshold", format_mib(WRITE_LIMIT_BYTES)),
        ("Active ci-cache", format_mib(remaining_bytes)),
        ("Active sccache", format_mib(sccache.remaining_bytes)),
        (
            "Active total",
            format!(
                "{} ({quota_percent}% of free tier)",
                format_mib(total_active_bytes)
            ),
        ),
        (
            "Unknown retained",
            format!("{} objects ({})", unknown_count, format_mib(unknown_bytes)),
        ),
    ];
    let table_rows = rows
        .iter()
        .map(|(metric, value)| {
            vec![
                super::env::TableCell::Text(metric),
                super::env::TableCell::Text(value.as_str()),
            ]
        })
        .collect::<Vec<_>>();
    let footer_detail = format!(
        "Active R2 storage {} ({quota_percent}% of free tier, {deleted} deleted, {} sccache pruned)",
        format_mib(total_active_bytes),
        sccache.pruned
    );
    println!(
        "{}\n",
        format_title(mode, "Cloudflare R2 Cache Maintenance", "")
    );
    println!(
        "{}",
        render_table(
            mode,
            &["METRIC", "VALUE"],
            &table_rows,
            2,
            Some(super::env::TableFooter {
                tag: "PASS",
                tone: Tone::Pass,
                detail: &footer_detail,
            }),
        )
    );
    let summary = [
        "### Cloudflare R2 Cache Maintenance".to_string(),
        String::new(),
        "| Metric | Value |".to_string(),
        "| --- | --- |".to_string(),
        rows.iter()
            .map(|(metric, value)| format!("| {metric} | {value} |"))
            .collect::<Vec<_>>()
            .join("\n"),
    ]
    .join("\n");
    runtime
        .append_summary(&summary)
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub(crate) fn run_cli() -> ExitCode {
    let runtime = Runtime::process();
    match maintain(&runtime) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let mode = runtime.output_mode();
            eprintln!(
                "{}  Cloudflare R2 Cache Maintenance\n  {error}",
                paint(mode, Tone::Fail, "FAIL")
            );
            if mode.is_github() {
                eprintln!(
                    "::error title=R2 Cache Maintenance::{}",
                    error.replace('\n', "%0A")
                );
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
pub(crate) fn classify_object_for_tests(
    key: &str,
    head: &ObjectHead,
    hashes: &WorkspaceHashes,
    main_hashes: &MainHashes,
    now: i64,
) -> MaintenanceDecision {
    classify_object(key, head, hashes, main_hashes, now)
}

#[cfg(test)]
pub(crate) fn run_pool_for_tests(
    store: &Arc<dyn ObjectStore>,
    objects: &[ListedObject],
    hashes: &WorkspaceHashes,
    main_hashes: &MainHashes,
) -> Result<PoolOutcome, String> {
    run_pool(store, objects, hashes, main_hashes)
}

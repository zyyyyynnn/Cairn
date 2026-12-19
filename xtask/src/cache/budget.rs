// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::env::{Runtime, format_mib};
use super::profile::R2_PREFIX;
use super::store::{ListedObject, ObjectStore, parse_last_modified_ms};
use crate::cache_slots::KEEP_ALIVE_PR_SLOTS;
use std::collections::HashSet;

const SCCACHE_PREFIX: &str = "sccache/";
pub(super) const WRITE_LIMIT_BYTES: u64 = 8_000_000_000;
pub(super) const GC_TARGET_BYTES: u64 = 7_500_000_000;
const SCCACHE_MAX_AGE_MS: i64 = 14 * 24 * 60 * 60 * 1000;

pub(super) fn registered_main_slot(slot: &str) -> bool {
    let pr_equivalent = slot.strip_suffix("-main").map(|name| format!("{name}-pr"));
    KEEP_ALIVE_PR_SLOTS.contains(&pr_equivalent.as_deref().unwrap_or(slot))
        && !slot.ends_with("-pr")
}

#[derive(Default)]
pub(super) struct Inventory {
    pub(super) archives: Vec<ListedObject>,
    pub(super) compiler: Vec<ListedObject>,
    pub(super) legacy: Vec<ListedObject>,
    pub(super) unknown_count: usize,
    pub(super) unknown_bytes: u64,
    pub(super) total_bytes: u64,
}

impl Inventory {
    pub(super) fn from_objects(objects: Vec<ListedObject>) -> Self {
        let prefix = format!("{R2_PREFIX}/");
        let mut inventory = Self::default();
        for object in objects {
            inventory.total_bytes += object.size;
            if object.key.starts_with(&prefix) {
                inventory.archives.push(object);
            } else if object.key.starts_with(SCCACHE_PREFIX) {
                inventory.compiler.push(object);
            } else if object.key.starts_with("cairn/") || object.key.starts_with("cairn-pr/") {
                inventory.legacy.push(object);
            } else {
                inventory.unknown_count += 1;
                inventory.unknown_bytes += object.size;
            }
        }
        inventory
    }

    fn report(&self) {
        let bytes = |objects: &[ListedObject]| objects.iter().map(|o| o.size).sum::<u64>();
        let main = format!("{R2_PREFIX}/target/main/");
        let pr = format!("{R2_PREFIX}/target/pr/");
        let mut main_bytes = 0;
        let mut pr_bytes = 0;
        let mut unregistered = 0;
        for object in &self.archives {
            if let Some(name) = object.key.strip_prefix(&main) {
                main_bytes += object.size;
                if !name
                    .strip_suffix(".tar.zst")
                    .is_some_and(registered_main_slot)
                {
                    unregistered += object.size;
                }
            } else if let Some(name) = object.key.strip_prefix(&pr) {
                pr_bytes += object.size;
                if !name
                    .strip_suffix(".tar.zst")
                    .is_some_and(|slot| KEEP_ALIVE_PR_SLOTS.contains(&slot))
                {
                    unregistered += object.size;
                }
            }
        }
        println!(
            "R2 inventory: ci-cache {} (main targets {}, PR targets {}, outside renewal slots {}), sccache {} ({} objects), legacy {}, other {}",
            format_mib(bytes(&self.archives)),
            format_mib(main_bytes),
            format_mib(pr_bytes),
            format_mib(unregistered),
            format_mib(bytes(&self.compiler)),
            self.compiler.len(),
            format_mib(bytes(&self.legacy)),
            format_mib(self.unknown_bytes)
        );
    }
}

pub(super) fn compiler_cache_mode(
    listing: Result<Vec<ListedObject>, String>,
    runtime: &Runtime,
) -> &'static str {
    let inventory = match listing {
        Ok(objects) => Inventory::from_objects(objects),
        Err(error) => {
            runtime.warn(&format!(
                "R2 inventory unavailable, sccache is read-only: {error}"
            ));
            return "READ_ONLY";
        }
    };
    inventory.report();
    let bytes = inventory.total_bytes;
    let mode = if bytes < WRITE_LIMIT_BYTES {
        "READ_WRITE"
    } else {
        "READ_ONLY"
    };
    println!(
        "R2 storage: {} of {} write threshold, sccache {mode}",
        format_mib(bytes),
        format_mib(WRITE_LIMIT_BYTES)
    );
    mode
}

pub(crate) struct SccachePruneOutcome {
    pub(crate) pruned: usize,
    pub(crate) pruned_bytes: u64,
    pub(crate) remaining_bytes: u64,
}

pub(super) fn prune_sccache(
    store: &dyn ObjectStore,
    objects: &[ListedObject],
    protected_bytes: u64,
    now: i64,
) -> Result<SccachePruneOutcome, String> {
    let mut to_delete = Vec::new();
    let available = GC_TARGET_BYTES.saturating_sub(protected_bytes);
    let mut survivors = Vec::new();
    for object in objects {
        if !object.key.starts_with(SCCACHE_PREFIX) {
            return Err("Refusing to prune outside sccache/".to_owned());
        }
        let modified = parse_last_modified_ms(&object.last_modified);
        if modified > 0 && now - modified > SCCACHE_MAX_AGE_MS {
            to_delete.push(object);
        } else {
            survivors.push((modified, object));
        }
    }
    let mut remaining_bytes = survivors.iter().map(|(_, object)| object.size).sum::<u64>();
    survivors.sort_by_key(|(modified, _)| *modified);
    for (_, object) in survivors {
        if remaining_bytes <= available {
            break;
        }
        to_delete.push(object);
        remaining_bytes -= object.size;
    }
    let mut pruned = 0usize;
    let mut pruned_bytes = 0u64;
    let mut failures = Vec::new();
    for (batch_index, batch) in to_delete.chunks(1000).enumerate() {
        let batch_label = format!("batch {}", batch_index + 1);
        let keys = batch
            .iter()
            .map(|object| object.key.clone())
            .collect::<Vec<_>>();
        match store.delete_objects(&keys) {
            Ok(result) => {
                let deleted = result.deleted_keys.iter().cloned().collect::<HashSet<_>>();
                pruned += deleted.len();
                pruned_bytes += batch
                    .iter()
                    .filter(|object| deleted.contains(&object.key))
                    .map(|object| object.size)
                    .sum::<u64>();
                for failure in result.failures {
                    failures.push(format!("{batch_label}: {}: {}", failure.key, failure.code));
                }
            }
            Err(error) => failures.push(format!("{batch_label}: {error}")),
        }
    }
    if !failures.is_empty() {
        return Err(format!("sccache prune failures: {}", failures.join("; ")));
    }
    Ok(SccachePruneOutcome {
        pruned,
        pruned_bytes,
        remaining_bytes,
    })
}

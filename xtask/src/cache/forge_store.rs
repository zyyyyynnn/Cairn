// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::budget::{GC_TARGET_BYTES, WRITE_LIMIT_BYTES};
use super::r2::R2Client;
use super::store::{ListedObject, ObjectStore};

fn plan(mut inventory: Vec<ListedObject>, purge: bool) -> Vec<ListedObject> {
    let mut total: u64 = inventory.iter().map(|item| item.size).sum();
    if !purge && total < WRITE_LIMIT_BYTES {
        return Vec::new();
    }
    inventory.retain(|item| item.key.starts_with("forge/"));
    inventory.sort_unstable_by(|a, b| a.last_modified.cmp(&b.last_modified));
    let mut selected = Vec::new();
    for item in inventory {
        if !purge && total <= GC_TARGET_BYTES {
            break;
        }
        total -= item.size;
        selected.push(item);
    }
    selected
}

pub(crate) fn maintain(purge: bool, dry_run: bool) -> Result<(), String> {
    let config = |name: &str| std::env::var(name).map_err(|err| format!("{name}: {err}"));
    let client = R2Client::new(
        &config("FORGE_STORE_S3_ENDPOINT")?,
        &config("FORGE_STORE_S3_BUCKET")?,
        &config("FORGE_STORE_S3_ACCESS_KEY_ID")?,
        &config("FORGE_STORE_S3_SECRET_ACCESS_KEY")?,
    )?;
    let inventory = client.list_objects("")?;
    let total: u64 = inventory.iter().map(|item| item.size).sum();
    let selected = plan(inventory, purge);
    let bytes: u64 = selected.iter().map(|item| item.size).sum();
    println!(
        "Bucket: {total} bytes. Selected under forge/: {} objects, {bytes} bytes.",
        selected.len()
    );
    if !dry_run {
        for chunk in selected.chunks(1000) {
            let keys: Vec<_> = chunk.iter().map(|item| item.key.clone()).collect();
            let result = client.delete_objects(&keys)?;
            if !result.failures.is_empty() || result.deleted_keys.len() != keys.len() {
                return Err(format!(
                    "R2 removed {} of {} selected objects",
                    result.deleted_keys.len(),
                    keys.len()
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_bucket_counts_but_only_forge_objects_can_be_deleted() {
        let item = |key: &str, day: &str, size| ListedObject {
            key: key.to_owned(),
            last_modified: day.to_owned(),
            size,
        };
        let inventory = vec![
            item("ci-cache/other", "01", 6_000_000_000),
            item("forge/new", "03", 1_000_000_000),
            item("forge/old", "02", 1_000_000_000),
            item("forge-backup/other", "01", 1),
        ];
        assert!(plan(inventory[..2].to_vec(), false).is_empty());
        let gc = plan(inventory.clone(), false);
        assert_eq!(gc.len(), 1);
        assert_eq!(gc[0].key, "forge/old");
        let all = plan(inventory, true);
        assert_eq!(
            all.iter().map(|item| item.key.as_str()).collect::<Vec<_>>(),
            ["forge/old", "forge/new"]
        );
    }
}

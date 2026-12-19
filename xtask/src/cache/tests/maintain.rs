// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::cache::budget::{
    GC_TARGET_BYTES, WRITE_LIMIT_BYTES, compiler_cache_mode, prune_sccache,
};
fn maintain_hashes(root: &Path) -> crate::cache::profile::WorkspaceHashes {
    write_file(root, "rust-toolchain.toml", "channel = \"1.100.1\"\n");
    write_file(root, "Cargo.lock", "lock");
    write_file(root, ".cargo/config.toml", "config");
    write_file(root, "desktop/nsh.lock", "modules");
    write_file(root, "crates/cairn-host/Cargo.toml", "host");
    write_file(root, "scripts/install-forge.ps1", "forge");
    write_file(root, ".github/nsh-fixture-cargo.toml", "tuning");
    compute_workspace_hashes(root)
}

fn object_head(meta: &[(&str, &str)], size: u64) -> ObjectHead {
    ObjectHead {
        exists: true,
        size,
        etag: String::new(),
        last_modified: "2026-12-18T16:08:31.000Z".to_string(),
        meta: meta
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect(),
    }
}

#[test]
fn maintain_classifies_toolchain_sources_and_target_slots() {
    let temp = tempfile::tempdir().expect("tempdir");
    let hashes = maintain_hashes(temp.path());
    let config = hashes
        .config_hash_for(Some("target"))
        .expect("target config");
    let desktop_config = hashes
        .config_hash_for(Some("desktop/target"))
        .expect("desktop config");
    let verified = "tar-zstd-verified";
    let main_hashes = MainHashes {
        toolchain: Some(hashes.toolchain_hash.clone()),
        sources: Some(hashes.lock_hash.clone()),
    };
    let now = 1_700_000_000_000i64;
    let unverified = object_head(&[], 0);
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/toolchain/main/windows-x64.tar.zst",
            &unverified,
            &hashes,
            &main_hashes,
            now
        )
        .action,
        crate::cache::maintain::MaintenanceAction::Delete
    );
    let stale = object_head(
        &[("archive-format", verified), ("toolchain-hash", "stale")],
        100,
    );
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/toolchain/main/windows-x64.tar.zst",
            &stale,
            &hashes,
            &main_hashes,
            now
        )
        .reason,
        "stale toolchain"
    );
    let active_main = object_head(
        &[
            ("archive-format", verified),
            ("toolchain-hash", &hashes.toolchain_hash),
        ],
        100,
    );
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/toolchain/main/windows-x64.tar.zst",
            &active_main,
            &hashes,
            &main_hashes,
            now
        )
        .action,
        crate::cache::maintain::MaintenanceAction::Refresh
    );
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/toolchain/pr/windows-x64.tar.zst",
            &active_main,
            &hashes,
            &main_hashes,
            now
        )
        .reason,
        "duplicate of main toolchain"
    );
    let pr_hashes = MainHashes::default();
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/toolchain/pr/windows-x64.tar.zst",
            &active_main,
            &hashes,
            &pr_hashes,
            now
        )
        .action,
        crate::cache::maintain::MaintenanceAction::Keep
    );
    let source_meta = object_head(
        &[
            ("archive-format", verified),
            ("lock-hash", &hashes.lock_hash),
        ],
        100,
    );
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/sources/main/windows-x64-meta.tar.zst",
            &source_meta,
            &hashes,
            &pr_hashes,
            now
        )
        .action,
        crate::cache::maintain::MaintenanceAction::Refresh
    );
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/sources/pr/windows-x64-retired.tar.zst",
            &source_meta,
            &hashes,
            &pr_hashes,
            now
        )
        .reason,
        "retired sources archive"
    );
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/sources/pr/windows-x64-src-a.tar.zst",
            &source_meta,
            &hashes,
            &main_hashes,
            now
        )
        .reason,
        "duplicate of main sources"
    );
    let target_meta = object_head(
        &[
            ("archive-format", verified),
            ("config-hash", &config),
            ("target-dir", "target"),
            ("saved-at", "1700000000000"),
        ],
        100,
    );
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/target/main/windows-lint.tar.zst",
            &target_meta,
            &hashes,
            &pr_hashes,
            now
        )
        .action,
        crate::cache::maintain::MaintenanceAction::Refresh
    );
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/target/main/windows-forge-release.tar.zst",
            &target_meta,
            &hashes,
            &pr_hashes,
            now
        )
        .reason,
        "retired target slot"
    );
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/target/pr/windows-lint.tar.zst",
            &target_meta,
            &hashes,
            &pr_hashes,
            now
        )
        .action,
        crate::cache::maintain::MaintenanceAction::Refresh
    );
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/target/pr/other-slot.tar.zst",
            &target_meta,
            &hashes,
            &pr_hashes,
            now
        )
        .action,
        crate::cache::maintain::MaintenanceAction::Keep
    );
    let desktop_meta = object_head(
        &[
            ("archive-format", verified),
            ("config-hash", &desktop_config),
            ("target-dir", "desktop/target"),
        ],
        100,
    );
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/target/pr/windows-test-desktop-ui.tar.zst",
            &desktop_meta,
            &hashes,
            &pr_hashes,
            now
        )
        .action,
        crate::cache::maintain::MaintenanceAction::Refresh
    );
    let stale_config_meta = object_head(
        &[
            ("archive-format", verified),
            ("config-hash", &config),
            ("target-dir", "desktop/target"),
        ],
        100,
    );
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/target/main/windows-lint.tar.zst",
            &stale_config_meta,
            &hashes,
            &pr_hashes,
            now
        )
        .reason,
        "stale main config"
    );
    let mutants_recent = ObjectHead {
        last_modified: "2023-11-14T22:13:20.000Z".to_string(),
        ..object_head(
            &[
                ("archive-format", verified),
                ("config-hash", &config),
                ("target-dir", "target"),
            ],
            100,
        )
    };
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/target/main/windows-mutants.tar.zst",
            &mutants_recent,
            &hashes,
            &pr_hashes,
            now + 1_000
        )
        .action,
        crate::cache::maintain::MaintenanceAction::Keep
    );
    let mutants_old = ObjectHead {
        last_modified: "2023-11-14T22:13:20.000Z".to_string(),
        ..object_head(
            &[
                ("archive-format", verified),
                ("config-hash", &config),
                ("target-dir", "target"),
            ],
            100,
        )
    };
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/target/main/windows-mutants.tar.zst",
            &mutants_old,
            &hashes,
            &pr_hashes,
            now + 15 * 24 * 60 * 60 * 1000
        )
        .reason,
        "stale mutants target"
    );
    assert_eq!(
        classify_object_for_tests(
            "ci-cache/unknown/object",
            &target_meta,
            &hashes,
            &pr_hashes,
            now
        )
        .reason,
        "unknown key"
    );
}

#[test]
fn maintain_prunes_sccache_lru_until_budget() {
    let store = FakeStore::new();
    let now_system = SystemTime::now();
    let now = now_ms();
    let make = |name: &str, size: u64, age_days: u64| ListedObject {
        key: format!("sccache/win-x64/{name}"),
        size,
        last_modified: httpdate::fmt_http_date(now_system - Duration::from_secs(age_days * 86_400)),
    };
    let objects = vec![
        make("old", 100_000_000, 20),
        make("one", 400_000_000, 3),
        make("two", 400_000_000, 2),
        make("three", 100_000_000, 1),
    ];
    let outcome =
        prune_sccache(&store, &objects, GC_TARGET_BYTES - 500_000_000, now).expect("prune sccache");
    assert_eq!(outcome.pruned, 2);
    assert_eq!(outcome.pruned_bytes, 500_000_000);
    assert_eq!(outcome.remaining_bytes, 500_000_000);
    let calls = store.state.lock().expect("store").delete_calls.clone();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].contains(&"sccache/win-x64/old".to_string()));
    assert!(calls[0].contains(&"sccache/win-x64/one".to_string()));
}

#[test]
fn maintain_keeps_exactly_fourteen_days_and_expires_older_objects_below_budget() {
    let store = FakeStore::new();
    let now = 1_800_000_000_000;
    let listed = |name: &str, age_ms: i64| ListedObject {
        key: format!("sccache/{name}"),
        size: 10,
        last_modified: httpdate::fmt_http_date(
            UNIX_EPOCH + Duration::from_millis((now - age_ms) as u64),
        ),
    };
    let cutoff = 14 * 86_400_000;
    let objects = [listed("keep", cutoff), listed("expired", cutoff + 1000)];
    let result = prune_sccache(&store, &objects, 0, now).expect("prune");
    assert_eq!(result.remaining_bytes, 10);
    assert_eq!(
        store.state.lock().expect("store").delete_calls,
        [vec!["sccache/expired"]]
    );
}

#[test]
fn maintain_prunes_by_age_order_across_delete_batches_when_ci_uses_the_budget() {
    let store = FakeStore::new();
    let now = 1_800_000_000_000;
    let objects = (0..1001)
        .rev()
        .map(|i| ListedObject {
            key: format!("sccache/{i}"),
            size: 1,
            last_modified: httpdate::fmt_http_date(
                UNIX_EPOCH + Duration::from_secs(1_799_999_000 + i),
            ),
        })
        .collect::<Vec<_>>();
    let outcome = prune_sccache(&store, &objects, 10_000_000_000, now).expect("prune");
    assert_eq!(outcome.pruned, 1001);
    assert_eq!(outcome.remaining_bytes, 0);
    let calls = store.state.lock().expect("store").delete_calls.clone();
    assert_eq!(calls[0].len(), 1000);
    assert_eq!(calls[0][0], "sccache/0");
    assert_eq!(calls[1], ["sccache/1000"]);
}

#[test]
fn maintain_pool_refreshes_and_deletes_objects() {
    let temp = tempfile::tempdir().expect("tempdir");
    let hashes = maintain_hashes(temp.path());
    let config = hashes
        .config_hash_for(Some("target"))
        .expect("target config");
    let verified = "tar-zstd-verified";
    let meta = |archive_format: &str| {
        BTreeMap::from([
            ("archive-format".to_string(), archive_format.to_string()),
            ("config-hash".to_string(), config.clone()),
            ("target-dir".to_string(), "target".to_string()),
        ])
    };
    let store = FakeStore::new();
    let objects = vec![
        ListedObject {
            key: "ci-cache/target/main/windows-lint.tar.zst".to_string(),
            size: 10,
            last_modified: String::new(),
        },
        ListedObject {
            key: "ci-cache/target/pr/windows-test-desktop-ui.tar.zst".to_string(),
            size: 20,
            last_modified: String::new(),
        },
        ListedObject {
            key: "ci-cache/target/pr/other-slot.tar.zst".to_string(),
            size: 30,
            last_modified: String::new(),
        },
        ListedObject {
            key: "ci-cache/target/main/windows-forge-release.tar.zst".to_string(),
            size: 40,
            last_modified: String::new(),
        },
        ListedObject {
            key: "ci-cache/unknown/object".to_string(),
            size: 50,
            last_modified: String::new(),
        },
    ];
    store.insert(&objects[0].key, vec![1u8; 10], meta(verified));
    store.insert(&objects[1].key, vec![1u8; 20], meta(verified));
    store.insert(&objects[2].key, vec![1u8; 30], meta(verified));
    store.insert(&objects[3].key, vec![1u8; 40], meta(verified));
    store.insert(&objects[4].key, vec![1u8; 50], meta(verified));
    let store_arc: Arc<dyn ObjectStore> = Arc::new(store.clone());
    let outcome =
        run_pool_for_tests(&store_arc, &objects, &hashes, &MainHashes::default()).expect("pool");
    assert_eq!(outcome.refreshed, 2);
    assert_eq!(outcome.kept, 1);
    assert_eq!(outcome.deleted, 2);
    assert_eq!(outcome.deleted_bytes, 90);
    assert_eq!(outcome.remaining_bytes, 60);
    let copy_keys = store.state.lock().expect("store").copy_keys.clone();
    assert_eq!(copy_keys.len(), 2);
    assert!(store.object_keys().contains(&objects[2].key));
    assert!(!store.object_keys().contains(&objects[3].key));
}

#[test]
fn maintain_parses_iso_and_http_last_modified_dates() {
    assert_eq!(
        crate::cache::store::parse_last_modified_ms("2026-12-18T16:08:31.000Z"),
        1_797_610_111_000
    );
    let system = UNIX_EPOCH + Duration::from_millis(1_700_000_000_500);
    let formatted = httpdate::fmt_http_date(system);
    assert_eq!(
        crate::cache::store::parse_last_modified_ms(&formatted),
        1_700_000_000_000
    );
    assert_eq!(crate::cache::store::parse_last_modified_ms("not a date"), 0);
    assert_eq!(crate::cache::store::parse_last_modified_ms(""), 0);
}

#[test]
fn compiler_writes_require_room_after_counting_other_prefixes() {
    let runtime = Runtime::from_vars(&[]);
    let inventory = |extra| {
        Ok(vec![
            ListedObject {
                key: "ci-cache/target/main/engine".into(),
                size: 6_500_000_000,
                last_modified: String::new(),
            },
            ListedObject {
                key: "sccache/win-x64/artifact".into(),
                size: 1_000_000_000,
                last_modified: String::new(),
            },
            ListedObject {
                key: "unmanaged".into(),
                size: extra,
                last_modified: String::new(),
            },
        ])
    };
    assert_eq!(
        compiler_cache_mode(inventory(499_999_999), &runtime),
        "READ_WRITE"
    );
    assert_eq!(
        compiler_cache_mode(inventory(500_000_000), &runtime),
        "READ_ONLY"
    );
    assert_eq!(
        compiler_cache_mode(inventory(16_990_000_000), &runtime),
        "READ_ONLY"
    );
    assert_eq!(
        compiler_cache_mode(Err("list unavailable".into()), &runtime),
        "READ_ONLY"
    );
}

#[test]
fn budget_eviction_rejects_protected_keys_before_deleting_anything() {
    let store = FakeStore::new();
    let objects = [ListedObject {
        key: "ci-cache/target/main/windows-lint.tar.zst".into(),
        size: WRITE_LIMIT_BYTES,
        last_modified: String::new(),
    }];
    assert!(prune_sccache(&store, &objects, 0, now_ms()).is_err());
    assert!(store.state.lock().expect("store").delete_calls.is_empty());
}

#[test]
fn inventory_keeps_each_prefix_in_its_own_retention_policy() {
    let keys = [
        "ci-cache/target/main/test",
        "ci-cache/target/pr/test",
        "sccache/foo",
        "cairn/a",
        "cairn-pr/b",
        "sccache-backup/foo",
    ];
    let objects = keys
        .iter()
        .map(|key| ListedObject {
            key: (*key).into(),
            size: 17,
            last_modified: String::new(),
        })
        .collect();
    let inventory = crate::cache::budget::Inventory::from_objects(objects);
    assert_eq!(inventory.archives.len(), 2);
    assert_eq!(inventory.compiler.len(), 1);
    assert_eq!(inventory.legacy.len(), 2);
    assert_eq!(inventory.unknown_count, 1);
    assert_eq!(inventory.unknown_bytes, 17);
    assert_eq!(inventory.total_bytes, 6 * 17);
}

#[test]
fn maintenance_renews_main_and_pr_only_until_main_can_restore_the_same_graph() {
    let temp = tempfile::tempdir().expect("tempdir");
    let hashes = maintain_hashes(temp.path());
    let config = hashes.config_hash_for(Some("target")).expect("config");
    for (lock, directory, refresh_pr) in [
        (hashes.lock_hash.as_str(), "target", false),
        ("old", "target", true),
        (hashes.lock_hash.as_str(), "target/bindings", true),
    ] {
        let store = FakeStore::new();
        let metadata = |lock: &str, dir: &str| {
            BTreeMap::from([
                ("archive-format".into(), ARCHIVE_FORMAT.into()),
                ("config-hash".into(), config.clone()),
                ("target-dir".into(), dir.into()),
                ("lock-hash".into(), lock.into()),
            ])
        };
        let main = "ci-cache/target/main/windows-lint.tar.zst";
        let pr = "ci-cache/target/pr/windows-lint.tar.zst";
        let other = "ci-cache/target/main/unregistered.tar.zst";
        store.insert(main, vec![1; 3], metadata(lock, directory));
        store.insert(pr, vec![2; 5], metadata(&hashes.lock_hash, "target"));
        store.insert(other, vec![3; 7], metadata(lock, "target"));
        let objects = store.list_objects("ci-cache/").expect("list");
        let shared: Arc<dyn ObjectStore> = Arc::new(store.clone());
        let result =
            run_pool_for_tests(&shared, &objects, &hashes, &MainHashes::default()).expect("plan");
        let copies = store.state.lock().expect("store").copy_keys.clone();
        assert_eq!(copies.contains(&pr.to_owned()), refresh_pr);
        assert_eq!(copies.contains(&main.to_owned()), directory == "target");
        assert!(!copies.contains(&other.to_owned()));
        assert!(store.object_keys().contains(&pr.to_owned()));
        assert_eq!(
            result.remaining_bytes,
            if directory == "target" { 15 } else { 12 }
        );
    }
}

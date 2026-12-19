// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;
#[test]
fn source_shards_archive_metadata_and_crate_trees_into_concurrent_streams() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dest = temp.path().join("restore");
    let cargo_home = temp.path().join("cargo-home");
    let files = [
        "registry/index/index.txt",
        "registry/cache/index.crates.io-test/sample.crate",
        "registry/src/index.crates.io-test/sample-crate/src/lib.rs",
        "registry/src/index.crates.io-test/sample-crate/.github/issue.md",
        "git/db/sample/HEAD",
        "git/checkouts/sample/rev1/src/lib.rs",
    ];
    for relative in files {
        write_file(&cargo_home, relative, &format!("{relative}\n"));
    }
    let shards = source_archive_shards(&cargo_home);
    assert_eq!(
        shards.iter().map(|shard| shard.name).collect::<Vec<_>>(),
        SOURCE_ARCHIVE_SHARDS
    );
    let meta_items = &shards[0].items;
    assert!(meta_items.contains(&"registry/index".to_string()));
    assert!(meta_items.contains(&"git/db".to_string()));
    assert!(meta_items.contains(&"git/checkouts".to_string()));
    let mut data_items = shards[1..]
        .iter()
        .flat_map(|shard| shard.items.clone())
        .collect::<Vec<_>>();
    data_items.sort();
    assert_eq!(
        data_items,
        vec![
            "registry/cache/index.crates.io-test/sample.crate".to_string(),
            "registry/src/index.crates.io-test/sample-crate".to_string(),
        ]
    );
    let empty = archive_items_bytes(&cargo_home, &[], &sources_excludes()).expect("empty archive");
    assert!(!empty.is_empty());
    let excludes = sources_excludes();
    let archives = thread::scope(|scope| {
        let handles = shards
            .iter()
            .map(|shard| {
                let cargo_home = &cargo_home;
                let excludes = &excludes;
                scope.spawn(move || {
                    archive_items_bytes(cargo_home, &shard.items, excludes).expect("shard archive")
                })
            })
            .collect::<Vec<_>>();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("archive thread"))
            .collect::<Vec<_>>()
    });
    let store = FakeStore::new();
    for (index, archive) in archives.iter().enumerate() {
        store.insert(&format!("shard-{index}"), archive.clone(), BTreeMap::new());
    }
    thread::scope(|scope| {
        let handles = shards
            .iter()
            .enumerate()
            .map(|(index, _)| {
                let store = &store;
                let dest = &dest;
                let size = archives[index].len() as u64;
                let key = format!("shard-{index}");
                scope.spawn(move || {
                    extract_r2_archive(store, &key, size, dest).expect("extract shard");
                })
            })
            .collect::<Vec<_>>();
        for handle in handles {
            handle.join().expect("extract thread");
        }
    });
    assert_eq!(
        fs::read_to_string(dest.join("registry/index/index.txt")).expect("index"),
        "registry/index/index.txt\n"
    );
    assert_eq!(
        fs::read_to_string(dest.join("registry/cache/index.crates.io-test/sample.crate"))
            .expect("cache"),
        "registry/cache/index.crates.io-test/sample.crate\n"
    );
    assert_eq!(
        fs::read_to_string(dest.join("registry/src/index.crates.io-test/sample-crate/src/lib.rs"))
            .expect("lib"),
        "registry/src/index.crates.io-test/sample-crate/src/lib.rs\n"
    );
    assert!(
        !dest
            .join("registry/src/index.crates.io-test/sample-crate/.github/issue.md")
            .exists()
    );
}

#[test]
fn matching_lock_does_not_prove_all_features_were_fetched() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    for file in [
        "registry/index/index",
        "registry/cache/sample.crate",
        "registry/src/sample/src/lib.rs",
    ] {
        write_file(&home, file, "sample");
    }
    let store = FakeStore::new();
    let keys = CacheKeys::build("desktop", true);
    let env = temp.path().join("env");
    let runtime = Runtime::from_vars(&[]).with_command_files(Some(env.clone()), None);
    save_sources(&store, &keys, true, "lock", &home, "publish").unwrap();
    let shard = &keys.sources_pr[0];
    store
        .state
        .lock()
        .unwrap()
        .objects
        .get_mut(shard)
        .unwrap()
        .meta
        .remove("source-scope");
    let restored = restore_sources(
        &store,
        &keys,
        true,
        "lock",
        &temp.path().join("first"),
        &runtime,
    )
    .unwrap();
    assert!(restored.hit && !restored.exact);
    assert!(!env.exists());
    save_sources(&store, &keys, true, "lock", &home, "incomplete").unwrap();
    assert!(
        !store.state.lock().unwrap().objects[shard]
            .meta
            .contains_key("source-scope")
    );
    let saved = save_sources(&store, &keys, true, "lock", &home, "publish").unwrap();
    assert!(saved.starts_with("uploaded "), "{saved}");
    let repaired = restore_sources(
        &store,
        &keys,
        true,
        "lock",
        &temp.path().join("second"),
        &runtime,
    )
    .unwrap();
    assert!(repaired.exact);
    assert_eq!(
        fs::read_to_string(env).unwrap().trim(),
        "CARGO_NET_OFFLINE=true"
    );
}

#[test]
fn source_shard_restore_clears_partial_state_and_save_replaces_corrupt_shards() {
    let temp = tempfile::tempdir().expect("tempdir");
    let cargo_home = temp.path().join("cargo");
    let files = [
        "registry/index/index.txt",
        "registry/cache/index.crates.io-test/sample.crate",
        "registry/src/index.crates.io-test/sample-crate/src/lib.rs",
    ];
    for relative in files {
        write_file(&cargo_home, relative, &format!("{relative}\n"));
    }
    let store = FakeStore::new();
    let keys = CacheKeys::build("probe-slot", true);
    let runtime = Runtime::from_vars(&[]);
    let saved =
        save_sources(&store, &keys, true, "lock", &cargo_home, "publish").expect("save sources");
    assert!(saved.starts_with("uploaded "), "{saved}");
    assert_eq!(store.object_keys().len(), 3);
    store.state.lock().expect("store lock").head_keys.clear();
    let restored_home = temp.path().join("restored");
    let restored = restore_sources(&store, &keys, true, "lock", &restored_home, &runtime)
        .expect("restore sources");
    assert!(restored.hit);
    assert!(restored.exact);
    let mut probes = store.state.lock().expect("store lock").head_keys.clone();
    probes.sort();
    let mut expected = keys.sources_pr.clone();
    expected.sort();
    assert_eq!(probes, expected);
    assert_eq!(
        fs::read_to_string(restored_home.join(files[2])).expect("restored lib"),
        format!("{}\n", files[2])
    );
    store.corrupt(&keys.sources_write[1], b"corrupt zstd shard");
    let corrupt_home = temp.path().join("corrupt-restore");
    let corrupt = restore_sources(&store, &keys, true, "lock", &corrupt_home, &runtime)
        .expect("restore corrupt");
    assert!(!corrupt.hit);
    assert!(corrupt.corrupt);
    assert!(!corrupt_home.join("registry").exists());
    copy_tree(&cargo_home, &corrupt_home);
    let healed_save =
        save_sources(&store, &keys, true, "lock", &corrupt_home, "repair").expect("heal sources");
    assert!(healed_save.starts_with("uploaded "), "{healed_save}");
    let healed_home = temp.path().join("healed-restore");
    let healed = restore_sources(&store, &keys, true, "lock", &healed_home, &runtime)
        .expect("healed restore");
    assert!(healed.hit);
    assert!(healed.exact);
    assert_eq!(
        fs::read_to_string(healed_home.join(files[2])).expect("healed lib"),
        format!("{}\n", files[2])
    );
    let mut main_keys = keys.clone();
    main_keys.sources_write = main_keys.sources_main.clone();
    let main_save = save_sources(&store, &main_keys, false, "lock", &cargo_home, "publish")
        .expect("save main sources");
    assert!(main_save.starts_with("uploaded "), "{main_save}");
    store.corrupt(&keys.sources_write[0], b"corrupt pr meta shard");
    let fallback_home = temp.path().join("fallback-restore");
    let fallback = restore_sources(&store, &keys, true, "lock", &fallback_home, &runtime)
        .expect("fallback restore");
    assert!(fallback.hit);
    assert!(fallback.exact);
    assert!(fallback.corrupt);
    assert_eq!(fallback.tier, "main");
    assert_eq!(
        fs::read_to_string(fallback_home.join(files[2])).expect("fallback lib"),
        format!("{}\n", files[2])
    );
    let repaired_save = save_sources(&store, &keys, true, "lock", &fallback_home, "repair")
        .expect("repair pr sources");
    assert!(repaired_save.starts_with("uploaded "), "{repaired_save}");
    let repaired_home = temp.path().join("repaired-restore");
    let repaired = restore_sources(&store, &keys, true, "lock", &repaired_home, &runtime)
        .expect("repaired restore");
    assert!(repaired.hit);
    assert_eq!(repaired.tier, "pr");
    assert!(!repaired.corrupt);
}

#[test]
fn source_restore_falls_back_to_latest_saved_non_exact_tier() {
    let temp = tempfile::tempdir().expect("tempdir");
    let main_home = temp.path().join("main-home");
    let pr_home = temp.path().join("pr-home");
    for (home, marker) in [(&main_home, "main\n"), (&pr_home, "pr\n")] {
        write_file(home, "registry/index/index.txt", marker);
        write_file(
            home,
            "registry/cache/index.crates.io-test/sample.crate",
            marker,
        );
        write_file(
            home,
            "registry/src/index.crates.io-test/sample-crate/src/lib.rs",
            marker,
        );
    }
    let build_archives = |home: &Path| {
        source_archive_shards(home)
            .iter()
            .map(|shard| {
                archive_items_bytes(home, &shard.items, &sources_excludes()).expect("shard")
            })
            .collect::<Vec<_>>()
    };
    let main_archives = build_archives(&main_home);
    let pr_archives = build_archives(&pr_home);
    let store = FakeStore::new();
    let keys = CacheKeys::build("probe-slot", true);
    for index in 0..3 {
        store.insert(
            &keys.sources_main[index],
            main_archives[index].clone(),
            BTreeMap::from([
                ("archive-format".to_string(), ARCHIVE_FORMAT.to_string()),
                ("lock-hash".to_string(), "old-main".to_string()),
                ("saved-at".to_string(), "100".to_string()),
            ]),
        );
        store.insert(
            &keys.sources_pr[index],
            pr_archives[index].clone(),
            BTreeMap::from([
                ("archive-format".to_string(), ARCHIVE_FORMAT.to_string()),
                ("lock-hash".to_string(), "old-pr".to_string()),
                ("saved-at".to_string(), "200".to_string()),
            ]),
        );
    }
    let runtime = Runtime::from_vars(&[]);
    let dest = temp.path().join("dest");
    let result = restore_sources(&store, &keys, true, "new-lock", &dest, &runtime)
        .expect("restore fallback");
    assert!(result.hit);
    assert!(!result.exact);
    assert_eq!(result.tier, "pr");
    assert!(result.status.contains("pr/fallback"), "{}", result.status);
    assert_eq!(
        fs::read_to_string(dest.join("registry/index/index.txt")).expect("index"),
        "pr\n"
    );
}

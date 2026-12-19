// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;
#[test]
fn desktop_fixture_archives_contain_dev_host_and_generated_workspace() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dest = temp.path().join("restore");
    let fixture = [
        ("desktop/target/debug/nsh-app-windows-host.exe", "host-bin"),
        ("desktop/target/debug/nsh-app-windows-host.pdb", "host-pdb"),
        ("desktop/target/debug/incremental/obj.o", "inc-1"),
        ("desktop/target/describe/nsh-app-describe.exe", "desc-bin"),
        ("desktop/target/release/nsh-app.exe", "rel-bin"),
        ("desktop/target/runner/nsh-app.exe", "runner-bin"),
        ("desktop/target/web/app.wasm", "web-bin"),
        ("desktop/target/web-dev/app.wasm", "web-dev-bin"),
        ("desktop/target/.rustc_info.json", "{}"),
        ("desktop/.nsh/rust/Cargo.lock", "lock-data"),
    ];
    for (relative, content) in fixture {
        write_file(temp.path(), relative, content);
    }
    let excludes = build_target_excludes("desktop/target", &[], false).expect("excludes");
    round_trip(
        temp.path(),
        &dest,
        &["desktop/target", "desktop/.nsh/rust"],
        &excludes,
    );
    assert_eq!(
        list_files(&dest),
        vec![
            "desktop/.nsh/rust/Cargo.lock".to_string(),
            "desktop/target/debug/nsh-app-windows-host.exe".to_string(),
        ]
    );
}

#[test]
fn cargo_dep_info_and_forge_fingerprint_scans_keep_archive_until_binary_changes() {
    let temp = tempfile::tempdir().expect("tempdir");
    let workspace = temp.path();
    let build_start_ms = now_ms() - 10_000;
    fs::create_dir_all(workspace.join("target/release/build")).expect("build dir");
    write_file(workspace, "target/release/CairnSetup.d", "dep-info");
    write_file(workspace, "target/release/.forge-fp-scan", "startup scan");
    write_file(workspace, "xtask/main.rs", "fn main() {}");
    let store = FakeStore::new();
    let keys = CacheKeys::build("fixture", true);
    let options = SaveTargetOptions {
        keys: &keys,
        is_pr: true,
        workspace,
        target_dir: "target",
        extra_target_paths: &[],
        build_start_ms,
        config_hash: "profile",
        lock_hash: "lock",
        from_fallback: false,
        restored_tier: "pr",
        restored_lock_hash: "lock",
        restored_ws_hash: "previous-workspace",
        restored_config_hash: "profile",
    };
    assert_eq!(
        save_target(&store, options).expect("unchanged"),
        "skip (unchanged)"
    );
    assert!(store.upload_keys().is_empty());
    write_file(workspace, "target/release/CairnSetup.exe", "linked");
    let options = SaveTargetOptions {
        keys: &keys,
        is_pr: true,
        workspace,
        target_dir: "target",
        extra_target_paths: &[],
        build_start_ms,
        config_hash: "profile",
        lock_hash: "lock",
        from_fallback: false,
        restored_tier: "pr",
        restored_lock_hash: "lock",
        restored_ws_hash: "previous-workspace",
        restored_config_hash: "profile",
    };
    save_target(&store, options).expect("changed binary");
    assert_eq!(store.upload_keys(), vec![keys.target_write.clone()]);
}

#[test]
fn target_archives_exclude_local_forge_tree_while_keeping_cargo_outputs() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let dest = root.join("restore");
    write_file(root, "target/debug/deps/keep.rlib", "keep");
    write_file(root, "target/forge/store/unit", "store");
    write_file(root, "target/forge/target/debug/xtask.exe", "xtask");
    let excludes = build_target_excludes("target", &[], false).expect("excludes");
    assert!(excludes.contains(&"target/forge".to_string()));
    let with_forge = build_target_excludes("target", &[], true).expect("excludes");
    assert!(!with_forge.contains(&"target/forge".to_string()));
    round_trip(root, &dest, &["target"], &excludes);
    assert_eq!(
        list_files(&dest),
        vec!["target/debug/deps/keep.rlib".to_string()]
    );
}

#[test]
fn extra_target_paths_share_target_archive_excludes() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let dest = root.join("restore");
    for relative in [
        "desktop/target/debug/keep.dll",
        "desktop/target/release/drop.exe",
        "desktop/target/describe/drop.exe",
        "target/debug/keep.rlib",
        "target/debug/incremental/object.o",
        "target/debug/forge/store/unit",
        "target/debug/doc/index.html",
        "target/debug/.rustc_info.json",
        "desktop/.nsh/rust/Cargo.lock",
    ] {
        write_file(root, relative, relative);
    }
    let extra = vec!["target/debug".to_string(), "desktop/.nsh/rust".to_string()];
    let excludes = build_target_excludes("desktop/target", &extra, false).expect("excludes");
    assert!(excludes.contains(&"target/debug/incremental".to_string()));
    assert!(excludes.contains(&"target/debug/forge".to_string()));
    assert!(excludes.contains(&"target/debug/doc".to_string()));
    assert!(excludes.contains(&"target/debug/.rustc_info.json".to_string()));
    let mut items = vec!["desktop/target".to_string()];
    items.extend(extra);
    let bytes = archive_items_bytes(root, &items, &excludes).expect("archive");
    extract_tar_zstd(&mut Cursor::new(bytes), &dest).expect("extract");
    assert_eq!(
        list_files(&dest),
        vec![
            "desktop/.nsh/rust/Cargo.lock".to_string(),
            "desktop/target/debug/keep.dll".to_string(),
            "target/debug/keep.rlib".to_string(),
        ]
    );
}

#[test]
fn target_writes_detection_ignores_lock_pdb_incremental_and_doc_files() {
    let temp = tempfile::tempdir().expect("tempdir");
    let target_dir = temp.path().join("desktop/target");
    let artifact = target_dir.join("debug/build/demo/abc123/out/libdemo.rmeta");
    let lock_file = target_dir.join("debug/.cargo-build-lock");
    let pdb_file = target_dir.join("debug/demo.pdb");
    let inc_file = target_dir.join("debug/incremental/dep.o");
    let doc_fingerprint = target_dir.join("debug/build/demo/doc123/fingerprint");
    let doc_files = [
        doc_fingerprint.join("doc-lib-demo"),
        doc_fingerprint.join("doc-lib-demo.json"),
        doc_fingerprint.join("invoked.timestamp"),
        target_dir.join(".rustdoc_fingerprint.json"),
    ];
    for file in std::iter::once(&artifact)
        .chain([&lock_file, &pdb_file, &inc_file])
        .chain(doc_files.iter())
    {
        write_relative_file(file, "bytes");
    }
    let build_start_ms = now_ms() - 10_000;
    let old_time = build_start_ms - 5_000;
    for file in std::iter::once(&artifact)
        .chain([&lock_file, &pdb_file, &inc_file])
        .chain(doc_files.iter())
    {
        set_mtime_ms(file, old_time);
    }
    assert!(!has_target_writes_since(&target_dir, build_start_ms));
    let fresh_now = now_ms();
    for file in [&lock_file, &pdb_file, &inc_file]
        .into_iter()
        .chain(doc_files.iter())
    {
        set_mtime_ms(file, fresh_now);
    }
    assert!(!has_target_writes_since(&target_dir, build_start_ms));
    set_mtime_ms(&artifact, fresh_now);
    assert!(has_target_writes_since(&target_dir, build_start_ms));
}

fn write_relative_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent");
    }
    fs::write(path, content).expect("write file");
}

#[test]
fn restore_target_prefers_exact_lock_and_falls_back_to_sibling_slot() {
    let temp = tempfile::tempdir().expect("tempdir");
    let build_root = temp.path().join("build");
    write_file(&build_root, "target/debug/file.txt", "payload");
    let archive = archive_items_bytes(&build_root, &["target".to_string()], &target_excludes())
        .expect("target archive");
    let store = FakeStore::new();
    store.insert(
        "ci-cache/target/main/fallback-slot.tar.zst",
        archive.clone(),
        BTreeMap::from([
            ("archive-format".to_string(), ARCHIVE_FORMAT.to_string()),
            ("config-hash".to_string(), "cfg".to_string()),
            ("lock-hash".to_string(), "old-lock".to_string()),
            ("ws-hash".to_string(), "ws".to_string()),
            ("target-dir".to_string(), "target".to_string()),
            ("saved-at".to_string(), "200".to_string()),
        ]),
    );
    let runtime = Runtime::from_vars(&[]);
    let fallback_slots = vec!["fallback-slot".to_string()];
    let workspace = temp.path().join("workspace-fallback");
    fs::create_dir_all(&workspace).expect("workspace");
    let result = restore_target(
        &store,
        TargetRestoreOptions {
            slot: "primary",
            fallback_slots: &fallback_slots,
            is_pr: false,
            config_hash: "cfg",
            lock_hash: "lock",
            workspace: &workspace,
            target_dir: "target",
            extra_target_paths: &[],
        },
        &runtime,
    )
    .expect("restore fallback");
    assert!(result.hit);
    assert!(result.from_fallback);
    assert!(
        result.status.contains("sibling:fallback-slot"),
        "{}",
        result.status
    );
    assert_eq!(
        fs::read_to_string(workspace.join("target/debug/file.txt")).expect("restored target"),
        "payload"
    );
    store.insert(
        "ci-cache/target/main/primary.tar.zst",
        archive,
        BTreeMap::from([
            ("archive-format".to_string(), ARCHIVE_FORMAT.to_string()),
            ("config-hash".to_string(), "cfg".to_string()),
            ("lock-hash".to_string(), "lock".to_string()),
            ("ws-hash".to_string(), "ws".to_string()),
            ("target-dir".to_string(), "target".to_string()),
            ("saved-at".to_string(), "100".to_string()),
        ]),
    );
    let workspace = temp.path().join("workspace-exact");
    fs::create_dir_all(&workspace).expect("workspace");
    let result = restore_target(
        &store,
        TargetRestoreOptions {
            slot: "primary",
            fallback_slots: &fallback_slots,
            is_pr: false,
            config_hash: "cfg",
            lock_hash: "lock",
            workspace: &workspace,
            target_dir: "target",
            extra_target_paths: &[],
        },
        &runtime,
    )
    .expect("restore exact");
    assert!(result.hit);
    assert!(!result.from_fallback);
    assert!(result.status.contains("main/exact"), "{}", result.status);
}

#[test]
fn restore_target_cleans_partial_directory_on_corrupt_archive() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = FakeStore::new();
    store.insert(
        "ci-cache/target/main/primary.tar.zst",
        b"corrupt archive".to_vec(),
        BTreeMap::from([
            ("archive-format".to_string(), ARCHIVE_FORMAT.to_string()),
            ("config-hash".to_string(), "cfg".to_string()),
            ("lock-hash".to_string(), "lock".to_string()),
            ("target-dir".to_string(), "target".to_string()),
        ]),
    );
    let workspace = temp.path().join("workspace");
    write_file(&workspace, "target/debug/partial.txt", "stale");
    write_file(&workspace, "extra/path/file.txt", "stale");
    let extra = vec!["extra/path".to_string()];
    let runtime = Runtime::from_vars(&[]);
    let result = restore_target(
        &store,
        TargetRestoreOptions {
            slot: "primary",
            fallback_slots: &[],
            is_pr: false,
            config_hash: "cfg",
            lock_hash: "lock",
            workspace: &workspace,
            target_dir: "target",
            extra_target_paths: &extra,
        },
        &runtime,
    )
    .expect("corrupt restore returns error status");
    assert!(!result.hit);
    assert!(
        result.status.contains("error (clean target)"),
        "{}",
        result.status
    );
    assert!(!workspace.join("target").exists());
    assert!(!workspace.join("extra/path").exists());
}

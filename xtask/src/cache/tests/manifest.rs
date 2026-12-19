// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;
#[test]
fn nsh_target_helpers_reuse_hosts_track_fingerprints_and_ship_hosts() {
    for (target_dir, generated, host_profile) in [
        ("desktop/target", "desktop/.nsh/rust", "debug"),
        ("target/bindings", "desktop/.nsh/rust-describe", "describe"),
    ] {
        nsh_reuses_hosts_across_relinks(target_dir, generated, host_profile);
        nsh_tracks_host_fingerprints(target_dir, generated);
        nsh_ships_hosts_without_intermediate_trees(target_dir, generated, host_profile);
    }
}

fn nsh_reuses_hosts_across_relinks(target_dir: &str, generated: &str, host_profile: &str) {
    let temp = tempfile::tempdir().expect("tempdir");
    let workspace = temp.path();
    let build_start_ms = now_ms() - 60_000;
    write_file(workspace, &format!("{generated}/Cargo.lock"), "original");
    let scanned = write_workspace_manifest(
        workspace,
        Some(build_start_ms),
        Some(now_ms()),
        Some("lock"),
        target_dir,
    )
    .expect("manifest");
    write_file(
        workspace,
        &format!("{target_dir}/{host_profile}/build/host/out/host.exe"),
        "relinked",
    );
    write_file(workspace, "desktop/App.tsx", "new view");
    let keys = CacheKeys::build("fixture", true);
    let store = FakeStore::new();
    let extra_target_paths = vec![generated.to_string()];
    let options = SaveTargetOptions {
        keys: &keys,
        is_pr: true,
        workspace,
        target_dir,
        extra_target_paths: &extra_target_paths,
        build_start_ms,
        config_hash: "profile",
        lock_hash: "lock",
        from_fallback: false,
        restored_tier: "pr",
        restored_lock_hash: "lock",
        restored_ws_hash: &scanned.workspace_src_hash,
        restored_config_hash: "profile",
    };
    assert_eq!(
        save_target(&store, options).expect("unchanged"),
        "skip (unchanged)"
    );
    assert!(store.upload_keys().is_empty());
    write_file(workspace, &format!("{generated}/Cargo.lock"), "updated");
    let extra_target_paths = vec![generated.to_string()];
    let options = SaveTargetOptions {
        keys: &keys,
        is_pr: true,
        workspace,
        target_dir,
        extra_target_paths: &extra_target_paths,
        build_start_ms,
        config_hash: "profile",
        lock_hash: "lock",
        from_fallback: false,
        restored_tier: "pr",
        restored_lock_hash: "lock",
        restored_ws_hash: &scanned.workspace_src_hash,
        restored_config_hash: "profile",
    };
    save_target(&store, options).expect("lock refreshed");
    assert_eq!(store.upload_keys(), vec![keys.target_write.clone()]);
    write_file(workspace, &format!("{generated}/Cargo.lock"), "original");
    write_file(workspace, "desktop/ext/lib.rs", "fn changed() {}");
    let options = SaveTargetOptions {
        keys: &keys,
        is_pr: true,
        workspace,
        target_dir,
        extra_target_paths: &extra_target_paths,
        build_start_ms,
        config_hash: "profile",
        lock_hash: "lock",
        from_fallback: false,
        restored_tier: "pr",
        restored_lock_hash: "lock",
        restored_ws_hash: &scanned.workspace_src_hash,
        restored_config_hash: "profile",
    };
    save_target(&store, options).expect("native input refreshed");
    assert_eq!(store.upload_keys().len(), 2);
}

fn nsh_tracks_host_fingerprints(target_dir: &str, generated: &str) {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let record = format!("{generated}/.built/describe.json");
    let snapshot = || {
        write_workspace_manifest(root, None, None, None, target_dir)
            .expect("snapshot")
            .workspace_src_hash
    };
    let unresolved = snapshot();
    write_file(
        root,
        &record,
        "{\"fingerprint\":\"cold\",\"hash\":\"h1\",\"stamp\":\"cold\"}",
    );
    let resolved = snapshot();
    assert_ne!(unresolved, resolved);
    write_file(
        root,
        &record,
        "{\"fingerprint\":\"cold\",\"hash\":\"h1\",\"stamp\":\"restored\"}",
    );
    assert_eq!(snapshot(), resolved);
    write_file(
        root,
        &record,
        "{\"fingerprint\":\"rebuild\",\"hash\":\"h1\",\"stamp\":\"restored\"}",
    );
    let rebuilt = snapshot();
    assert_ne!(rebuilt, resolved);
    write_file(root, &record, "{\"digest\":\"h2\",\"stamp\":\"restored\"}");
    assert_ne!(snapshot(), rebuilt);
    write_file(root, &record, "{broken manifest");
    let unreadable = snapshot();
    write_file(root, &record, "{different broken manifest");
    assert_ne!(snapshot(), unreadable);
}

fn nsh_ships_hosts_without_intermediate_trees(
    target_dir: &str,
    generated: &str,
    host_profile: &str,
) {
    let temp = tempfile::tempdir().expect("tempdir");
    let workspace = temp.path();
    let host = format!("{target_dir}/{host_profile}");
    let mut keep = vec![
        format!("{host}/nsh-app-describe.exe"),
        format!("{generated}/.built/describe.json"),
    ];
    if host_profile == "describe" {
        keep.push(format!(
            "{target_dir}/debug/build/native/hash/out/check.rmeta"
        ));
    } else {
        keep.push(format!("{host}/nsh-app-test.exe"));
        keep.push(format!("{host}/nsh-app-windows-host.exe"));
    }
    for file in keep.iter().cloned().chain([
        format!("{host}/build/nsh/hash/out/large.rlib"),
        format!("{host}/deps/large.rmeta"),
    ]) {
        write_file(workspace, &file, &file);
    }
    let excludes = build_target_excludes(target_dir, &[], false).expect("excludes");
    let dest = workspace.join("restored");
    let bytes = archive_items_bytes(
        workspace,
        &[target_dir.to_string(), generated.to_string()],
        &excludes,
    )
    .expect("archive");
    extract_tar_zstd(&mut Cursor::new(bytes), &dest).expect("extract");
    keep.sort();
    assert_eq!(list_files(&dest), keep);
}

#[test]
fn clean_checkout_reuses_embedded_ui_bundles_until_edits_additions_or_deletions() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let build_start_ms = now_ms() - 60_000;
    let files = [
        "crates/cairn-host/build.rs",
        "desktop/Setup.tsx",
        "desktop/src/setup.tsx",
        "desktop/theme.json",
    ];
    for relative in files {
        write_file(root, relative, "original");
    }
    let saved =
        write_workspace_manifest(root, Some(build_start_ms), Some(now_ms()), None, "target")
            .expect("manifest");
    write_file(root, "desktop/.nsh/rust/Cargo.toml", "generated");
    let restored = restore_workspace_mtimes(root, "target").expect("restore");
    assert_eq!(restored.workspace_src_hash, saved.workspace_src_hash);
    for relative in files.into_iter().chain(["desktop/src"]) {
        assert!(
            mtime_ms(&root.join(relative)) < build_start_ms,
            "{relative}"
        );
    }
    write_workspace_manifest(
        root,
        Some(build_start_ms + 30_000),
        Some(now_ms()),
        None,
        "target",
    )
    .expect("later manifest");
    let src = root.join("desktop/src");
    set_mtime_ms(&src, now_ms());
    restore_workspace_mtimes(root, "target").expect("restore later");
    assert!(
        mtime_ms(&src) < build_start_ms,
        "a later archive still contains the original bundle"
    );
    let host = root.join("crates/cairn-host/build.rs");
    for change in [0, 1, 2] {
        write_workspace_manifest(root, Some(build_start_ms), Some(now_ms()), None, "target")
            .expect("manifest before change");
        match change {
            0 => write_file(root, "desktop/src/setup.tsx", "modified"),
            1 => write_file(root, "desktop/src/new.tsx", "new"),
            _ => fs::remove_file(root.join("desktop/src/setup.tsx")).expect("delete"),
        }
        restore_workspace_mtimes(root, "target").expect("restore after change");
        assert!(mtime_ms(&host) > build_start_ms, "change {change}");
    }
}

#[test]
fn dependency_downloads_follow_the_inputs_of_each_nsh_build() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let targets = ["target", "desktop/target", "target/bindings"];
    let changed = || {
        targets.map(|target| {
            restore_workspace_mtimes(root, target)
                .unwrap()
                .nsh_inputs_changed
        })
    };
    for target in targets {
        write_workspace_manifest(root, Some(now_ms()), Some(now_ms()), None, target).unwrap();
    }
    write_file(root, "xtask/src/desktop_runner.rs", "runner");
    assert_eq!(changed(), [false, false, false]);
    write_file(root, "Cargo.toml", "manifest");
    assert_eq!(changed(), [false, true, true]);
    write_file(root, "desktop/src/app.tsx", "view");
    assert_eq!(changed(), [true, true, true]);
    for target in targets {
        write_workspace_manifest(root, Some(now_ms()), Some(now_ms()), None, target).unwrap();
    }
    fs::remove_file(root.join("desktop/src/app.tsx")).unwrap();
    assert_eq!(changed(), [true, false, false]);
    write_file(root, "desktop/ext/native/src/lib.rs", "binding");
    assert_eq!(changed(), [true, true, true]);
}

#[test]
fn editing_only_desktop_app_tsx_preserves_setup_inputs_mtimes() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let build_start_ms = now_ms() - 60_000;
    let files = [
        "crates/cairn-host/build.rs",
        "desktop/App.tsx",
        "desktop/Setup.tsx",
        "desktop/src/shared.ts",
    ];
    for relative in files {
        write_file(root, relative, "original");
    }
    write_workspace_manifest(root, Some(build_start_ms), Some(now_ms()), None, "target")
        .expect("manifest");
    write_file(root, "desktop/App.tsx", "app-only edit");
    restore_workspace_mtimes(root, "target").expect("restore");
    assert!(mtime_ms(&root.join("desktop/App.tsx")) > build_start_ms);
    for relative in [
        "crates/cairn-host/build.rs",
        "desktop/Setup.tsx",
        "desktop/src/shared.ts",
        "desktop/src",
    ] {
        assert!(
            mtime_ms(&root.join(relative)) < build_start_ms,
            "{relative}"
        );
    }
}

#[test]
fn only_desktop_ui_cache_restores_xtask_inputs_including_icon() {
    let temp = tempfile::tempdir().expect("tempdir");
    let workspace = temp.path();
    let ui = "desktop/target";
    let bindings = "target/bindings";
    let build_start_ms = now_ms() - 60_000;
    let inputs = [
        "xtask/src/desktop_runner.rs",
        "xtask/build.rs",
        "assets/icons/cairn.ico",
    ];
    let snapshot = |target_dir: &str| {
        write_workspace_manifest(
            workspace,
            Some(build_start_ms),
            Some(now_ms()),
            None,
            target_dir,
        )
        .expect("snapshot")
        .workspace_src_hash
    };
    let before = snapshot(bindings);
    for file in inputs {
        write_file(workspace, file, "original");
    }
    assert_eq!(snapshot(bindings), before);
    let initial = snapshot(ui);
    let restored = restore_workspace_mtimes(workspace, ui).expect("restore");
    assert_eq!(restored.restored, inputs.len());
    for file in inputs {
        assert!(mtime_ms(&workspace.join(file)) < build_start_ms, "{file}");
    }
    let full = snapshot("target");
    write_file(workspace, "xtask/src/cache.rs", "cache entry");
    write_file(
        workspace,
        "xtask/src/cache/restore.rs",
        "cache implementation",
    );
    assert_eq!(snapshot(ui), initial);
    assert_ne!(snapshot("target"), full);
    write_file(workspace, inputs[0], "changed runner");
    assert_ne!(snapshot(ui), initial);
}

#[test]
fn workspace_manifest_in_desktop_target_tracks_and_restores_ext_and_nsh_mtimes() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let ext_file = root.join("desktop/ext/cairn-native/src/lib.rs");
    let nsh_json = root.join("desktop/nsh.json");
    let nsh_lock = root.join("desktop/nsh.lock");
    write_file(
        root,
        "desktop/ext/cairn-native/src/lib.rs",
        "pub fn hi() {}\n",
    );
    write_file(root, "desktop/nsh.json", "{\"name\":\"Cairn\"}\n");
    write_file(root, "desktop/nsh.lock", "lock\n");
    let build_start_ms = now_ms() - 60_000;
    let old_time = build_start_ms - 10_000;
    for file in [&ext_file, &nsh_json, &nsh_lock] {
        set_mtime_ms(file, old_time);
    }
    write_workspace_manifest(
        root,
        Some(build_start_ms),
        Some(build_start_ms + 5_000),
        Some("abc123"),
        "desktop/target",
    )
    .expect("manifest");
    assert!(
        root.join("desktop/target/.cairn-src-manifest.json")
            .exists()
    );
    let fresh_now = now_ms();
    for file in [&ext_file, &nsh_json, &nsh_lock] {
        set_mtime_ms(file, fresh_now);
    }
    let restored = restore_workspace_mtimes(root, "desktop/target").expect("restore");
    assert!(restored.skipped_reason.is_empty());
    assert_eq!(restored.restored, 3);
    assert_eq!(restored.modified, 0);
    assert!(mtime_ms(&ext_file) <= build_start_ms - 5_000);
}

#[test]
fn manifest_restore_skips_on_clippy_change_clock_skew_and_unreadable_manifest() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    write_file(root, "Cargo.toml", "workspace");
    write_file(root, "clippy.toml", "old");
    let build_start = now_ms() - 60_000;
    write_workspace_manifest(root, Some(build_start), Some(now_ms()), None, "target")
        .expect("manifest");
    write_file(root, "clippy.toml", "new");
    let changed = restore_workspace_mtimes(root, "target").expect("sed");
    assert_eq!(changed.skipped_reason, "clippy.toml changed");
    assert!(changed.modified > 0);
    write_workspace_manifest(
        root,
        Some(build_start),
        Some(now_ms() + 60_000),
        None,
        "target",
    )
    .expect("future manifest");
    let skewed = restore_workspace_mtimes(root, "target").expect("skew");
    assert_eq!(skewed.skipped_reason, "clock skew detected");
    fs::remove_file(root.join("target/.cairn-src-manifest.json")).expect("remove manifest");
    let absent = restore_workspace_mtimes(root, "target").expect("absent");
    assert_eq!(absent.skipped_reason, "manifest absent");
    assert_eq!(absent.modified, 0);
    write_file(root, "target/.cairn-src-manifest.json", "{broken");
    let unreadable = restore_workspace_mtimes(root, "target").expect("unreadable");
    assert_eq!(unreadable.skipped_reason, "manifest unreadable");
    assert_eq!(unreadable.modified, 0);
}

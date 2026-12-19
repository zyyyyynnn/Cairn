// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;
#[test]
fn workspace_relative_cache_paths_normalize_slashes_and_reject_escapes() {
    assert_eq!(
        normalize_workspace_rel_path("desktop\\target/", "target").expect("normalize"),
        "desktop/target"
    );
    assert_eq!(
        normalize_workspace_rel_path("", "target").expect("fallback"),
        "target"
    );
    assert_eq!(
        parse_workspace_rel_paths(
            "desktop/.nsh/rust, desktop/target, desktop/.nsh/rust",
            "desktop/target"
        )
        .expect("parse"),
        vec!["desktop/.nsh/rust".to_string()]
    );
    assert!(
        normalize_workspace_rel_path("../outside", "target")
            .expect_err("escape")
            .contains("stay inside workspace")
    );
    assert!(
        normalize_workspace_rel_path("C:\\Windows\\System32", "target")
            .expect_err("absolute")
            .contains("workspace-relative")
    );
}

#[test]
fn backend_upgrades_retire_only_incompatible_target_archives() {
    let temp = tempfile::tempdir().expect("tempdir");
    write_file(temp.path(), "scripts/install-forge.ps1", "old");
    write_file(temp.path(), "crates/cairn-host/Cargo.toml", "old");
    let before = compute_workspace_hashes(temp.path());
    write_file(temp.path(), "scripts/install-forge.ps1", "new backend");
    let compiler = compute_workspace_hashes(temp.path());
    assert_ne!(
        before.config_hash_for(Some("target")),
        compiler.config_hash_for(Some("target"))
    );
    assert_eq!(
        before.config_hash_for(Some("desktop/target")),
        compiler.config_hash_for(Some("desktop/target"))
    );
    write_file(
        temp.path(),
        "crates/cairn-host/Cargo.toml",
        "new NSH release",
    );
    let runtime = compute_workspace_hashes(temp.path());
    assert_ne!(
        compiler.config_hash_for(Some("desktop/target")),
        runtime.config_hash_for(Some("desktop/target"))
    );
}

#[test]
fn nsh_module_changes_affect_both_desktop_caches_while_fixture_tuning_affects_only_ui() {
    let temp = tempfile::tempdir().expect("tempdir");
    write_file(
        temp.path(),
        ".github/nsh-fixture-cargo.toml",
        "opt-level = 3",
    );
    write_file(temp.path(), "desktop/nsh.lock", "v1");
    let before = compute_workspace_hashes(temp.path());
    write_file(
        temp.path(),
        ".github/nsh-fixture-cargo.toml",
        "opt-level = 0",
    );
    let tuned = compute_workspace_hashes(temp.path());
    write_file(temp.path(), "desktop/nsh.lock", "new local module");
    let updated = compute_workspace_hashes(temp.path());
    assert_ne!(
        before.config_hash_for(Some("desktop/target")),
        tuned.config_hash_for(Some("desktop/target"))
    );
    assert_ne!(
        tuned.config_hash_for(Some("desktop/target")),
        updated.config_hash_for(Some("desktop/target"))
    );
    assert_eq!(
        before.config_hash_for(Some("target/bindings")),
        tuned.config_hash_for(Some("target/bindings"))
    );
    assert_ne!(
        tuned.config_hash_for(Some("target/bindings")),
        updated.config_hash_for(Some("target/bindings"))
    );
    assert_eq!(
        before.config_hash_for(Some("target")),
        updated.config_hash_for(Some("target"))
    );
    assert_eq!(
        before.config_hash_for(None),
        before.config_hash_for(Some("target"))
    );
    assert_eq!(before.config_hash_for(Some("../outside")), None);
    assert_eq!(before.config_hash_for(Some("C:\\Windows\\System32")), None);
}

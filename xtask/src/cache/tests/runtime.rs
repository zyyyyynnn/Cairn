// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;
#[test]
fn runtime_command_files_escape_multiline_values_and_round_trip_state() {
    let temp = tempfile::tempdir().expect("tempdir");
    let env_path = temp.path().join("env.txt");
    let summary_path = temp.path().join("summary.md");
    let runtime = Runtime::from_vars(&[])
        .with_command_files(Some(env_path.clone()), Some(summary_path.clone()));
    runtime
        .export_state("note", "line one\nline two")
        .expect("export state");
    runtime.export_env("PLAIN", "value").expect("export env");
    runtime
        .append_summary("## Summary")
        .expect("append summary");
    let env_text = fs::read_to_string(&env_path).expect("env file");
    assert!(
        env_text.contains("CAIRN_CACHE_STATE_NOTE<<EOF_"),
        "{env_text}"
    );
    assert!(env_text.contains("line one\nline two\n"), "{env_text}");
    assert!(env_text.contains("PLAIN=value\n"), "{env_text}");
    assert_eq!(
        fs::read_to_string(&summary_path).expect("summary"),
        "## Summary\n"
    );
    let loaded = Runtime::from_vars(&[
        ("CAIRN_CACHE_STATE_SLOT", "current-slot"),
        ("STATE_slot", "legacy-slot"),
    ]);
    assert_eq!(loaded.state("slot", "fallback"), "current-slot");
    let legacy = Runtime::from_vars(&[("STATE_slot", "ignored-slot")]);
    assert_eq!(legacy.state("slot", "fallback"), "fallback");
    let empty = Runtime::from_vars(&[]);
    assert_eq!(empty.state("slot", "fallback"), "fallback");
}

#[test]
fn restore_without_r2_inputs_aborts_without_writing_state() {
    let temp = tempfile::tempdir().expect("tempdir");
    let env_path = temp.path().join("env.txt");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("workspace");
    let runtime = Runtime::from_vars(&[
        ("GITHUB_WORKSPACE", workspace.to_str().expect("utf8")),
        ("CAIRN_CACHE_SHARED_KEY", "windows-lint"),
    ])
    .with_command_files(Some(env_path.clone()), None);
    let error = restore_main(&runtime).expect_err("missing credentials must abort");
    assert!(
        error.contains("Missing required R2 cache inputs"),
        "{error}"
    );
    assert!(!env_path.exists());
}

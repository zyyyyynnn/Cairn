// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;
#[test]
fn archive_rejects_items_with_newlines() {
    let temp = tempfile::tempdir().expect("tempdir");
    let error = archive_items_bytes(temp.path(), &["bad\nitem".to_string()], &[])
        .expect_err("newline must be rejected");
    assert!(error.message().contains("newline"), "{error}");
}

#[test]
fn resolved_archive_restores_non_ascii_names_with_sources_and_target_excludes() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dest = temp.path().join("restore");
    write_fixture(temp.path());
    let mut excludes = sources_excludes();
    excludes.extend(target_excludes());
    round_trip(
        temp.path(),
        &dest,
        &["registry/src", "git/checkouts", "target"],
        &excludes,
    );
    assert_round_trip(&dest);
}

#[test]
fn extract_rejects_corrupt_zstd_stream() {
    let temp = tempfile::tempdir().expect("tempdir");
    let error = extract_tar_zstd(&mut Cursor::new(b"corrupt zstd".to_vec()), temp.path())
        .expect_err("corrupt archive must fail");
    assert!(error.message().to_ascii_lowercase().contains("zstd") || !error.message().is_empty());
}

#[test]
fn archive_missing_item_is_an_archive_error() {
    let temp = tempfile::tempdir().expect("tempdir");
    let error = archive_items_bytes(temp.path(), &["no-such-item".to_string()], &[])
        .expect_err("missing item must fail");
    assert!(error.message().contains("no-such-item"), "{error}");
}

#[test]
fn empty_archive_is_a_valid_non_empty_tar_stream() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dest = temp.path().join("restore");
    let bytes = archive_items_bytes(temp.path(), &[], &[]).expect("empty archive");
    assert!(!bytes.is_empty());
    extract_tar_zstd(&mut Cursor::new(bytes), &dest).expect("empty archive extracts");
    assert!(list_files(&dest).is_empty());
}

#[test]
fn exclusion_globs_cover_sources_target_and_forge_patterns() {
    assert!(is_excluded(
        "registry/src/index.crates.io-test/sample-crate/.github",
        &sources_excludes()
    ));
    assert!(is_excluded(
        "git/checkouts/sample/rev1/.github",
        &sources_excludes()
    ));
    let excludes = target_excludes();
    assert!(is_excluded("target/debug/deps/sample.pdb", &excludes));
    assert!(is_excluded("target/debug/incremental", &excludes));
    assert!(is_excluded(
        "target/x86_64-pc-windows-msvc/debug/incremental",
        &excludes
    ));
    assert!(!is_excluded("target/debug/deps/libsample.rlib", &excludes));
}

#[test]
fn archive_filters_match_whole_paths_and_nested_wildcards() {
    let patterns = [
        "*.pdb",
        "target/*/incremental",
        "registry/src/*/*/.github",
        "bin/?.d",
    ]
    .map(String::from);
    for name in [
        "x.pdb",
        "target/x/debug/incremental",
        "registry/src/index/foo/.github",
        "bin/a.d",
    ] {
        assert!(
            crate::cache::archive::is_excluded(name, &patterns),
            "{name}"
        );
    }
    for name in [
        "x.pdb.bak",
        "target/debug/incremental-keep",
        "registry/src/index/.github",
        "bin/ab.d",
    ] {
        assert!(
            !crate::cache::archive::is_excluded(name, &patterns),
            "{name}"
        );
    }
}

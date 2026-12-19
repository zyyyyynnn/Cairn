// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;
#[test]
fn upload_surfaces_tar_failure_before_commit_as_archive_error() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = FakeStore::new();
    let error = upload_r2_archive(
        &store,
        "ci-cache/sources/pr/windows-x64.tar.zst",
        temp.path(),
        &["no-such-item".to_string()],
        &[],
        &BTreeMap::new(),
    )
    .expect_err("tar failure must surface");
    assert!(matches!(error, UploadError::Archive(_)), "{error:?}");
    assert!(store.object_keys().is_empty());
}

#[test]
fn remote_upload_failure_stays_remote_error() {
    let temp = tempfile::tempdir().expect("tempdir");
    write_fixture(temp.path());
    let store = FakeStore::new();
    store.set_remote_error("connect ETIMEDOUT");
    let error = upload_r2_archive(
        &store,
        "ci-cache/sources/pr/windows-x64.tar.zst",
        temp.path(),
        &["registry/src".to_string()],
        &[],
        &BTreeMap::new(),
    )
    .expect_err("remote failure must surface");
    assert!(matches!(error, UploadError::Remote(_)), "{error:?}");
    assert!(error.message().contains("ETIMEDOUT"), "{error}");
}

#[test]
fn save_failure_classification_separates_archive_failures_from_remote_failures() {
    let archive_error = UploadError::Archive(ArchiveError::new("tar archive exited with code=1"));
    assert_eq!(
        classify_save_failure(&archive_error, true),
        crate::cache::save::SaveFailureClass::ArchiveFail
    );
    assert_eq!(
        classify_save_failure(&archive_error, false),
        crate::cache::save::SaveFailureClass::ArchiveWarn
    );
    let remote = UploadError::Remote("connect ETIMEDOUT".to_string());
    assert_eq!(
        classify_save_failure(&remote, true),
        crate::cache::save::SaveFailureClass::Warn
    );
}

#[test]
fn archive_error_policy_parses_false_values() {
    for (value, expected) in [
        ("true", true),
        ("1", true),
        ("false", false),
        ("FALSE", false),
        ("0", false),
        ("no", false),
    ] {
        let runtime = Runtime::from_vars(&[("CAIRN_CACHE_FAIL_ON_ARCHIVE_ERROR", value)]);
        assert_eq!(archive_error_input_enabled(&runtime), expected, "{value}");
    }
    let default = Runtime::from_vars(&[]);
    assert!(archive_error_input_enabled(&default));
}

#[test]
fn extract_r2_archive_restores_zstd_stream_through_fake_store() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dest = temp.path().join("restore");
    write_fixture(temp.path());
    let bytes = archive_items_bytes(
        temp.path(),
        &["registry/src".to_string()],
        &sources_excludes(),
    )
    .expect("archive");
    let store = FakeStore::new();
    let key = "ci-cache/sources/pr/windows-x64.tar.zst";
    store.insert(key, bytes.clone(), BTreeMap::new());
    extract_r2_archive(&store, key, bytes.len() as u64, &dest).expect("extract");
    assert_eq!(
        fs::read_to_string(
            dest.join("registry/src/index.crates.io-test/sample-crate/src")
                .join(EMOJI_RS)
        )
        .expect("emoji file"),
        "pub fn emoji() {}\n"
    );
}

#[test]
fn sigv4_signing_formats_paths_queries_and_headers() {
    let headers = BTreeMap::from([("x-amz-meta-lock-hash".to_string(), "abc".to_string())]);
    let (path, signed_headers) = canonical_request_for_test(
        "https://example.r2.cloudflarestorage.com/",
        "my bucket",
        "AKID",
        "SECRET",
        SignRequest {
            method: "GET",
            key: "target/pr/windows-lint.tar.zst",
            query: &[("partNumber", "2"), ("uploadId", "a b")],
            headers: &headers,
            body: b"",
            now: fixed_time(1_700_000_000),
        },
    );
    assert_eq!(
        path,
        "/my%20bucket/target/pr/windows-lint.tar.zst?partNumber=2&uploadId=a%20b"
    );
    assert_eq!(signed_headers["x-amz-date"], "20231114T221320Z");
    assert_eq!(
        signed_headers["x-amz-content-sha256"],
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    let authorization = &signed_headers["authorization"];
    assert!(
        authorization.contains("Credential=AKID/20231114/auto/s3/aws4_request"),
        "{authorization}"
    );
    assert!(
        authorization
            .contains("SignedHeaders=host;x-amz-content-sha256;x-amz-date;x-amz-meta-lock-hash"),
        "{authorization}"
    );
    let digest = hmac_sha256_for_tests(b"Jefe", b"what do ya want for nothing?");
    assert_eq!(
        crate::cache::profile::hex_lower(&digest),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    );
}

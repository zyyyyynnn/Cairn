// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::worker_process::parse_batch_summary;
use super::*;

#[test]
fn a_valid_worker_summary_keeps_its_processed_and_failed_counts() {
    let summary = parse_batch_summary("{\"processed\":3,\"failed\":1}\n").expect("valid summary");
    assert_eq!(
        summary,
        WorkerBatchSummary {
            processed: 3,
            failed: 1,
        }
    );
    assert!(summary.is_partial(), "skipped files stay visible");

    let complete = parse_batch_summary("{\"processed\":3,\"failed\":0}").expect("valid summary");
    assert!(!complete.is_partial());
}

#[test]
fn malformed_missing_or_partial_worker_summaries_are_rejected() {
    for stdout in [
        "",
        "not-json",
        "{}",
        "{\"processed\":4}",
        "{\"failed\":0}",
        "{\"processed\":\"4\",\"failed\":0}",
    ] {
        let error = parse_batch_summary(stdout)
            .expect_err("malformed worker stdout must not be accepted as a batch summary");
        assert!(
            error.contains("batch summary"),
            "the rejection must name the contract: {error}"
        );
    }
}

#[cfg(windows)]
fn engine_around(worker: &Path, temp: &tempfile::TempDir) -> MultiVolumeEngine {
    MultiVolumeEngine::with_paths(
        &temp.path().join("index"),
        &temp.path().join("content"),
        &temp.path().join("service.toml"),
        vec![],
        ServiceConfig::default(),
    )
    .with_worker_provider(Arc::new(crate::sync_engine::FixedWorkerProvider(
        worker.to_path_buf(),
    )))
}

#[cfg(windows)]
fn fake_worker(temp: &tempfile::TempDir, name: &str, body: &str) -> PathBuf {
    let path = temp.path().join(name);
    std::fs::write(&path, format!("@echo off\r\n{body}\r\n")).expect("write fake worker");
    path
}

#[cfg(windows)]
#[test]
fn worker_partial_failure_reports_its_counts_instead_of_a_bare_success() {
    let temp = tempfile::tempdir().expect("tempdir");
    let worker = fake_worker(&temp, "partial.cmd", "echo {\"processed\":5,\"failed\":2}");
    let engine = engine_around(&worker, &temp);
    let tasks: Vec<_> = (0..7)
        .map(|index| ContentIndexTask {
            volume_id: 2,
            frn: 100 + index,
            size: 1,
            modified_ts: 1,
            path: format!(r"C:\docs\file-{index}.txt"),
        })
        .collect();

    match engine.run_worker_batch(&tasks, &[], false) {
        BatchOutcome::Completed(summary) => assert_eq!(
            summary,
            WorkerBatchSummary {
                processed: 5,
                failed: 2,
            }
        ),
        other => panic!("expected a partial completion, got {other:?}"),
    }
}

#[cfg(windows)]
#[test]
fn worker_all_skipped_tasks_complete_with_exact_counts() {
    let temp = tempfile::tempdir().expect("tempdir");
    let worker = fake_worker(
        &temp,
        "all-skipped.cmd",
        "echo {\"processed\":0,\"failed\":2}",
    );
    let engine = engine_around(&worker, &temp);
    let tasks: Vec<_> = (0..2)
        .map(|index| ContentIndexTask {
            volume_id: 2,
            frn: 100 + index,
            size: 1,
            modified_ts: 1,
            path: format!(r"C:\docs\locked-{index}.txt"),
        })
        .collect();

    match engine.run_worker_batch(&tasks, &[], false) {
        BatchOutcome::Completed(summary) => assert_eq!(
            summary,
            WorkerBatchSummary {
                processed: 0,
                failed: 2,
            }
        ),
        other => panic!("all skipped tasks are a completed batch, got {other:?}"),
    }
}

#[cfg(windows)]
#[test]
fn worker_summary_must_account_for_every_input_task() {
    let temp = tempfile::tempdir().expect("tempdir");
    let task = ContentIndexTask {
        volume_id: 2,
        frn: 100,
        size: 1,
        modified_ts: 1,
        path: r"C:\docs\file.txt".to_string(),
    };

    for (name, summary) in [
        ("too-few.cmd", r#"{"processed":0,"failed":0}"#),
        ("too-many.cmd", r#"{"processed":2,"failed":0}"#),
        (
            "overflow.cmd",
            r#"{"processed":18446744073709551615,"failed":1}"#,
        ),
    ] {
        let worker = fake_worker(&temp, name, &format!("echo {summary}"));
        let engine = engine_around(&worker, &temp);
        match engine.run_worker_batch(std::slice::from_ref(&task), &[], false) {
            BatchOutcome::Failed(failure) => {
                assert!(
                    failure.message.contains("accounts for"),
                    "{}",
                    failure.message
                );
            }
            other => panic!("{name} must reject an inconsistent batch summary, got {other:?}"),
        }
    }
}

#[cfg(windows)]
#[test]
fn malformed_or_missing_worker_output_is_a_failure_not_a_success() {
    let temp = tempfile::tempdir().expect("tempdir");

    let malformed = fake_worker(&temp, "malformed.cmd", "echo not-json");
    let engine = engine_around(&malformed, &temp);
    match engine.run_worker_batch(&[], &[], false) {
        BatchOutcome::Failed(failure) => {
            assert!(!failure.transient, "{}", failure.message);
            assert!(
                failure.message.contains("batch summary"),
                "{}",
                failure.message
            );
        }
        other => panic!("malformed worker output must fail the batch, got {other:?}"),
    }

    let silent = fake_worker(&temp, "silent.cmd", "exit /b 0");
    let engine = engine_around(&silent, &temp);
    match engine.run_worker_batch(&[], &[], false) {
        BatchOutcome::Failed(failure) => assert!(
            failure.message.contains("batch summary"),
            "{}",
            failure.message
        ),
        other => panic!("missing worker output must fail the batch, got {other:?}"),
    }
}

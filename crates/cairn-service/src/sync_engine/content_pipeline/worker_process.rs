// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Runs one content batch in a worker subprocess. The worker's stdout is parsed strictly: a
//! malformed or silent summary fails the batch instead of counting it as empty success.

use super::BatchOutcome;
use crate::sync_engine::MultiVolumeEngine;
use crate::sync_engine::worker_runner::{
    TempFileGuard, WorkerProcessOutcome, next_batch_seq, run_bounded_worker, write_jsonl,
};
use cairn_protocol::status::{ContentIndexTask, WorkerBatchSummary};
use cairn_protocol::worker_cli::{
    ARG_BATCH, ARG_CLEAR, ARG_DELETE_BATCH, ARG_INDEX_DIR, ARG_MAX_BYTES,
};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const CONTENT_WORKER_TIMEOUT: Duration = Duration::from_secs(300);

pub(super) fn parse_batch_summary(stdout: &str) -> Result<WorkerBatchSummary, String> {
    serde_json::from_str(stdout.trim()).map_err(|err| {
        format!(
            "CairnWorker stdout is not a batch summary ({err}); received {} bytes",
            stdout.len()
        )
    })
}

pub(super) trait WorkerProcessPort {
    fn run_batch(
        &self,
        tasks: &[ContentIndexTask],
        deletions: &[(u64, u64)],
        clear: bool,
    ) -> BatchOutcome;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkerRunMode {
    Batch,
    Clear,
}

pub(super) struct SubprocessWorkerPort<'a> {
    engine: &'a MultiVolumeEngine,
    mode: WorkerRunMode,
}

impl<'a> SubprocessWorkerPort<'a> {
    pub(super) fn new(engine: &'a MultiVolumeEngine) -> Self {
        Self {
            engine,
            mode: WorkerRunMode::Batch,
        }
    }

    pub(super) fn for_clear(engine: &'a MultiVolumeEngine) -> Self {
        Self {
            engine,
            mode: WorkerRunMode::Clear,
        }
    }
}

impl WorkerProcessPort for SubprocessWorkerPort<'_> {
    fn run_batch(
        &self,
        tasks: &[ContentIndexTask],
        deletions: &[(u64, u64)],
        clear: bool,
    ) -> BatchOutcome {
        let (cancel, shutdown) = match self.mode {
            WorkerRunMode::Batch => (
                self.engine.content_pipeline.cancel_flag(),
                self.engine.content_pipeline.shutdown_flag(),
            ),
            WorkerRunMode::Clear => (
                self.engine.content_pipeline.shutdown_flag(),
                self.engine.content_pipeline.shutdown_flag(),
            ),
        };
        self.engine
            .run_worker_process(tasks, deletions, clear, cancel, shutdown)
    }
}

impl MultiVolumeEngine {
    pub(crate) fn worker_path(&self) -> Result<PathBuf, String> {
        self.worker_provider.locate()
    }

    pub(super) fn run_worker_batch(
        &self,
        tasks: &[ContentIndexTask],
        deletions: &[(u64, u64)],
        clear: bool,
    ) -> BatchOutcome {
        self.run_worker_batch_with(&SubprocessWorkerPort::new(self), tasks, deletions, clear)
    }

    fn wait_before_worker_retry(&self, clear: bool) -> bool {
        let cancelled = |engine: &Self| {
            engine
                .content_pipeline
                .shutdown_flag()
                .load(Ordering::SeqCst)
                || (!clear && engine.content_pipeline.cancel_flag().load(Ordering::SeqCst))
        };
        for _ in 0..25 {
            if cancelled(self) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        !cancelled(self)
    }

    pub(super) fn run_worker_batch_with(
        &self,
        port: &dyn WorkerProcessPort,
        tasks: &[ContentIndexTask],
        deletions: &[(u64, u64)],
        clear: bool,
    ) -> BatchOutcome {
        let first = port.run_batch(tasks, deletions, clear);
        let err = match &first {
            BatchOutcome::Failed(failure) if failure.transient => failure.message.clone(),
            _ => return first,
        };
        tracing::warn!(
            "CairnWorker hit a transient sharing error; releasing the searcher and retrying once: {err}"
        );
        self.drop_content_searcher();
        if !self.wait_before_worker_retry(clear) {
            return BatchOutcome::Cancelled;
        }
        port.run_batch(tasks, deletions, clear)
    }

    fn run_worker_process(
        &self,
        tasks: &[ContentIndexTask],
        deletions: &[(u64, u64)],
        clear: bool,
        cancel: &AtomicBool,
        shutdown: &AtomicBool,
    ) -> BatchOutcome {
        let worker = match self.worker_path() {
            Ok(path) => path,
            Err(err) => return BatchOutcome::failed(err),
        };
        let content_dir = self.content_pipeline.dir();
        if let Err(err) = std::fs::create_dir_all(content_dir) {
            return BatchOutcome::failed(format!(
                "could not create content directory {}: {err}",
                content_dir.display()
            ));
        }

        let seq = next_batch_seq();
        let batch_path = content_dir.join(format!("batch-{}-{seq}.jsonl", std::process::id()));
        let delete_path = (!deletions.is_empty())
            .then(|| content_dir.join(format!("deletes-{}-{seq}.jsonl", std::process::id())));
        let cleanup_paths: Vec<PathBuf> = std::iter::once(batch_path.clone())
            .chain(delete_path.clone())
            .collect();
        let _cleanup = TempFileGuard::new(cleanup_paths);

        if let Err(err) = write_jsonl(&batch_path, tasks) {
            return BatchOutcome::failed(err);
        }
        if let Some(path) = &delete_path
            && let Err(err) = write_jsonl(path, deletions)
        {
            return BatchOutcome::failed(err);
        }

        let cfg = self.get_config();
        let mut args = vec![
            OsString::from(ARG_INDEX_DIR),
            content_dir.as_os_str().to_os_string(),
            OsString::from(ARG_BATCH),
            batch_path.into_os_string(),
            OsString::from(ARG_MAX_BYTES),
            OsString::from(cfg.content_index_max_bytes.to_string()),
        ];
        if let Some(path) = delete_path {
            args.push(OsString::from(ARG_DELETE_BATCH));
            args.push(path.into_os_string());
        }
        if clear {
            args.push(OsString::from(ARG_CLEAR));
        }

        match run_bounded_worker(
            &worker,
            &args,
            CONTENT_WORKER_TIMEOUT,
            Duration::from_millis(100),
            cancel,
            Some(shutdown),
        ) {
            WorkerProcessOutcome::Completed { stdout, stderr } => {
                match parse_batch_summary(&stdout) {
                    Ok(summary) => {
                        let expected = u64::try_from(tasks.len()).unwrap_or(u64::MAX);
                        if summary.processed.checked_add(summary.failed) != Some(expected) {
                            return BatchOutcome::failed(format!(
                                "CairnWorker batch summary accounts for {} of {expected} tasks",
                                summary.processed.saturating_add(summary.failed)
                            ));
                        }
                        if summary.is_partial() {
                            tracing::warn!(
                                processed = summary.processed,
                                failed = summary.failed,
                                "CairnWorker skipped content files: {}",
                                stderr.trim()
                            );
                        }
                        BatchOutcome::Completed(summary)
                    }
                    Err(err) => BatchOutcome::failed(err),
                }
            }
            WorkerProcessOutcome::Cancelled => BatchOutcome::Cancelled,
            WorkerProcessOutcome::TimedOut { .. } => BatchOutcome::failed("CairnWorker timed out"),
            WorkerProcessOutcome::IsolationFailed { reason } => BatchOutcome::failed(reason),
            WorkerProcessOutcome::Failed { exit_code, reason } => match exit_code {
                Some(_) => BatchOutcome::worker_failed(reason, exit_code),
                None => BatchOutcome::failed(reason),
            },
        }
    }
}

pub(super) fn worker_exit_is_transient(exit_code: Option<i32>) -> bool {
    matches!(
        exit_code,
        Some(code)
            if code == i32::from(cairn_protocol::worker_exit::ACCESS_DENIED)
                || code == i32::from(cairn_protocol::worker_exit::SHARING_VIOLATION)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Instant;

    #[test]
    fn retry_wait_returns_early_when_cancelled_mid_wait() {
        let temp = tempfile::tempdir().expect("tempdir");
        let engine = Arc::new(MultiVolumeEngine::with_index_dir_and_drives(
            temp.path(),
            vec![],
        ));
        let setter_engine = Arc::clone(&engine);
        let started = Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            setter_engine.content_pipeline.mark_cancelled();
        });
        assert!(!engine.wait_before_worker_retry(false));
        assert!(started.elapsed() < Duration::from_millis(250));
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Bounded low-priority subprocess runner shared by content and property extraction pipelines.
//!
//! The host spawns `CairnWorker.exe` with `BELOW_NORMAL_PRIORITY_CLASS`, while the worker
//! itself enters `PROCESS_MODE_BACKGROUND_BEGIN` on startup. On Windows the worker is created
//! suspended under a restricted token derived from the service token with every privilege except
//! SeChangeNotifyPrivilege removed, assigned to the kill-on-close Job Object, and only then
//! resumed; failure of any isolation step ends the run without an unrestricted fallback. Runs
//! are bounded by wall-clock timeouts, cooperative cancellation, and 64 KiB capped pipe drains.

use cairn_protocol::worker_cli::{ARG_BATCH, ARG_EXTRACT_PROPERTIES, ARG_OUT, PropertyOutputLine};
use cairn_protocol::{PropertyExtractResult, PropertyExtractTask};
use std::collections::HashSet;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const MAX_CAPTURED_PIPE_BYTES: u64 = 64 * 1024;
static BATCH_COUNTER: AtomicU64 = AtomicU64::new(1);

fn is_cancelled(cancel: &AtomicBool, shutdown: Option<&AtomicBool>) -> bool {
    cancel.load(Ordering::SeqCst) || shutdown.is_some_and(|flag| flag.load(Ordering::SeqCst))
}

mod launch;

use launch::RunningProcess;
#[cfg(windows)]
use launch::launch_worker_isolated;
pub(super) fn cleanup_stale_property_work_files(work_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(work_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let is_prop_scratch = (name.starts_with("prop-batch-") || name.starts_with("prop-out-"))
            && name.ends_with(".jsonl");
        if is_prop_scratch {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub(super) fn next_batch_seq() -> u64 {
    BATCH_COUNTER.fetch_add(1, Ordering::Relaxed)
}

pub(super) struct TempFileGuard {
    paths: Vec<PathBuf>,
}

impl TempFileGuard {
    pub(super) fn new(paths: Vec<PathBuf>) -> Self {
        Self { paths }
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        for path in &self.paths {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum WorkerProcessOutcome {
    Completed {
        stdout: String,
        stderr: String,
    },
    TimedOut {
        reason: String,
    },
    Cancelled,
    Failed {
        exit_code: Option<i32>,
        reason: String,
    },
    IsolationFailed {
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropertyIsolationOutcome {
    Completed(Vec<PropertyExtractResult>),
    TimedOut {
        reason: String,
    },
    Cancelled,
    WorkerFailed {
        exit_code: Option<i32>,
        reason: String,
    },
    IsolationFailed {
        reason: String,
    },
}

struct RunningWorker {
    process: RunningProcess,
    stdout: Option<Box<dyn Read + Send>>,
    stderr: Option<Box<dyn Read + Send>>,
}

impl RunningWorker {
    fn terminate(&mut self) {
        self.process.terminate();
    }

    fn finish_after_exit(self) {
        self.process.finish_after_exit();
    }
}

#[cfg(not(windows))]
fn launch_worker_plain(
    program: &Path,
    args: &[OsString],
) -> Result<RunningWorker, WorkerProcessOutcome> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|err| WorkerProcessOutcome::Failed {
            exit_code: None,
            reason: format!("could not start {}: {err}", program.display()),
        })?;
    Ok(RunningWorker {
        stdout: child
            .stdout
            .take()
            .map(|stdout| Box::new(stdout) as Box<dyn Read + Send>),
        stderr: child
            .stderr
            .take()
            .map(|stderr| Box::new(stderr) as Box<dyn Read + Send>),
        process: RunningProcess::Child(child),
    })
}

pub(super) fn run_bounded_worker(
    program: &Path,
    args: &[OsString],
    timeout: Duration,
    poll_interval: Duration,
    cancel: &AtomicBool,
    shutdown: Option<&AtomicBool>,
) -> WorkerProcessOutcome {
    if is_cancelled(cancel, shutdown) {
        return WorkerProcessOutcome::Cancelled;
    }

    #[cfg(windows)]
    let mut running = match launch_worker_isolated(program, args) {
        Ok(running) => running,
        Err(outcome) => return outcome,
    };
    #[cfg(not(windows))]
    let mut running = match launch_worker_plain(program, args) {
        Ok(running) => running,
        Err(outcome) => return outcome,
    };

    let stdout_reader = match running.stdout.take().map(spawn_pipe_drain).transpose() {
        Ok(reader) => reader,
        Err(err) => {
            running.terminate();
            return WorkerProcessOutcome::Failed {
                exit_code: None,
                reason: format!("could not spawn stdout drain thread: {err}"),
            };
        }
    };
    let stderr_reader = match running.stderr.take().map(spawn_pipe_drain).transpose() {
        Ok(reader) => reader,
        Err(err) => {
            running.terminate();
            join_reader(stdout_reader);
            return WorkerProcessOutcome::Failed {
                exit_code: None,
                reason: format!("could not spawn stderr drain thread: {err}"),
            };
        }
    };
    let deadline = Instant::now() + timeout;

    loop {
        if is_cancelled(cancel, shutdown) {
            running.terminate();
            join_reader(stdout_reader);
            join_reader(stderr_reader);
            return WorkerProcessOutcome::Cancelled;
        }
        match running.process.poll_exit() {
            Ok(Some(exit_code)) => {
                running.finish_after_exit();
                let stdout = join_reader(stdout_reader);
                let stderr = join_reader(stderr_reader);
                if exit_code != 0 {
                    return WorkerProcessOutcome::Failed {
                        exit_code: Some(exit_code),
                        reason: format!(
                            "worker exited with code {exit_code}: {} {}",
                            stdout.trim(),
                            stderr.trim()
                        ),
                    };
                }
                return WorkerProcessOutcome::Completed { stdout, stderr };
            }
            Ok(None) => {}
            Err(reason) => {
                running.terminate();
                join_reader(stdout_reader);
                join_reader(stderr_reader);
                return WorkerProcessOutcome::Failed {
                    exit_code: None,
                    reason,
                };
            }
        }
        if Instant::now() >= deadline {
            running.terminate();
            join_reader(stdout_reader);
            join_reader(stderr_reader);
            return WorkerProcessOutcome::TimedOut {
                reason: format!(
                    "worker {} exceeded timeout of {} ms",
                    program.display(),
                    timeout.as_millis()
                ),
            };
        }
        std::thread::sleep(poll_interval);
    }
}

pub(super) fn extract_properties_isolated(
    worker_binary: &Path,
    tasks: &[PropertyExtractTask],
    work_dir: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
    shutdown: Option<&AtomicBool>,
) -> PropertyIsolationOutcome {
    if tasks.is_empty() {
        return PropertyIsolationOutcome::Completed(Vec::new());
    }
    if is_cancelled(cancel, shutdown) {
        return PropertyIsolationOutcome::Cancelled;
    }
    if let Err(err) = std::fs::create_dir_all(work_dir) {
        return PropertyIsolationOutcome::WorkerFailed {
            exit_code: None,
            reason: format!(
                "could not create worker directory {}: {err}",
                work_dir.display()
            ),
        };
    }

    let seq = next_batch_seq();
    let batch_path = work_dir.join(format!("prop-batch-{}-{seq}.jsonl", std::process::id()));
    let out_path = work_dir.join(format!("prop-out-{}-{seq}.jsonl", std::process::id()));
    let _cleanup = TempFileGuard::new(vec![batch_path.clone(), out_path.clone()]);

    if let Err(err) = write_jsonl(&batch_path, tasks) {
        return PropertyIsolationOutcome::WorkerFailed {
            exit_code: None,
            reason: err,
        };
    }

    let args = vec![
        OsString::from(ARG_EXTRACT_PROPERTIES),
        OsString::from(ARG_BATCH),
        batch_path.into_os_string(),
        OsString::from(ARG_OUT),
        out_path.clone().into_os_string(),
    ];

    match run_bounded_worker(
        worker_binary,
        &args,
        timeout,
        Duration::from_millis(25),
        cancel,
        shutdown,
    ) {
        WorkerProcessOutcome::Completed { .. } => match read_jsonl::<PropertyOutputLine>(&out_path)
        {
            Ok(results) => match validate_property_results(tasks, &results) {
                Ok(()) => PropertyIsolationOutcome::Completed(results),
                Err(reason) => PropertyIsolationOutcome::WorkerFailed {
                    exit_code: Some(0),
                    reason,
                },
            },
            Err(err) => PropertyIsolationOutcome::WorkerFailed {
                exit_code: Some(0),
                reason: err,
            },
        },
        WorkerProcessOutcome::TimedOut { reason } => PropertyIsolationOutcome::TimedOut { reason },
        WorkerProcessOutcome::Cancelled => PropertyIsolationOutcome::Cancelled,
        WorkerProcessOutcome::IsolationFailed { reason } => {
            PropertyIsolationOutcome::IsolationFailed { reason }
        }
        WorkerProcessOutcome::Failed { exit_code, reason } => {
            PropertyIsolationOutcome::WorkerFailed { exit_code, reason }
        }
    }
}

pub(super) fn write_jsonl<T: serde::Serialize>(path: &Path, items: &[T]) -> Result<(), String> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|err| format!("could not create {}: {err}", path.display()))?;
    for item in items {
        let line = serde_json::to_string(item)
            .map_err(|err| format!("could not encode worker task: {err}"))?;
        writeln!(file, "{line}")
            .map_err(|err| format!("could not write {}: {err}", path.display()))?;
    }
    Ok(())
}

fn validate_property_results(
    tasks: &[PropertyExtractTask],
    results: &[PropertyOutputLine],
) -> Result<(), String> {
    let mut expected = HashSet::with_capacity(tasks.len());
    for task in tasks {
        if !expected.insert((task.source_id, task.record_key, task.modified_ts)) {
            return Err(format!(
                "duplicate property task for source {}, record {}, timestamp {}",
                task.source_id.0, task.record_key, task.modified_ts
            ));
        }
    }
    if results.len() != tasks.len() {
        return Err(format!(
            "CairnWorker property output accounts for {} of {} tasks",
            results.len(),
            tasks.len()
        ));
    }
    let mut seen = HashSet::with_capacity(results.len());
    for result in results {
        let key = (result.source_id, result.record_key, result.modified_ts);
        if !expected.contains(&key) {
            return Err(format!(
                "CairnWorker returned a property result for an unsubmitted task: source {}, record {}, timestamp {}",
                result.source_id.0, result.record_key, result.modified_ts
            ));
        }
        if !seen.insert(key) {
            return Err(format!(
                "CairnWorker returned duplicate property results for source {}, record {}, timestamp {}",
                result.source_id.0, result.record_key, result.modified_ts
            ));
        }
    }
    Ok(())
}

fn read_jsonl<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Vec<T>, String> {
    let file = std::fs::File::open(path)
        .map_err(|err| format!("worker output missing at {}: {err}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut items = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|err| format!("could not read {}: {err}", path.display()))?;
        if read == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let item = serde_json::from_str(trimmed)
            .map_err(|err| format!("malformed worker output line: {err}"))?;
        items.push(item);
    }
    Ok(items)
}

fn spawn_pipe_drain<R: Read + Send + 'static>(
    pipe: R,
) -> std::io::Result<std::thread::JoinHandle<String>> {
    std::thread::Builder::new()
        .name("cairn-worker-pipe".to_string())
        .spawn(move || {
            let mut capped = pipe.take(MAX_CAPTURED_PIPE_BYTES);
            let mut buf = Vec::new();
            let _ = capped.read_to_end(&mut buf);
            let mut rest = capped.into_inner();
            let _ = std::io::copy(&mut rest, &mut std::io::sink());
            String::from_utf8_lossy(&buf).into_owned()
        })
}

fn join_reader(handle: Option<std::thread::JoinHandle<String>>) -> String {
    handle.and_then(|h| h.join().ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cairn_core::property_store::{RecordPropertyData, SourceId};
    use std::sync::Arc;

    #[cfg(windows)]
    #[test]
    fn hung_worker_is_killed_on_timeout_cancelled_and_crash_recovers_cleanly() {
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let timeout_outcome = run_bounded_worker(
            Path::new("powershell"),
            &[
                OsString::from("-NoProfile"),
                OsString::from("-Command"),
                OsString::from("Start-Sleep -Seconds 20"),
            ],
            Duration::from_millis(250),
            Duration::from_millis(25),
            &cancel,
            None,
        );
        assert!(
            matches!(timeout_outcome, WorkerProcessOutcome::TimedOut { .. }),
            "hung worker must time out cleanly: {timeout_outcome:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "timeout must kill hung child promptly"
        );

        let ready_dir = tempfile::tempdir().expect("tempdir");
        let ready = ready_dir.path().join("worker-ready");
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel_trigger = Arc::clone(&cancel_flag);
        let saw_ready = Arc::new(AtomicBool::new(false));
        let saw_ready_trigger = Arc::clone(&saw_ready);
        let ready_trigger = ready.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !ready_trigger.exists() && Instant::now() < deadline {
                std::thread::yield_now();
            }
            if ready_trigger.exists() {
                saw_ready_trigger.store(true, Ordering::SeqCst);
            }
            cancel_trigger.store(true, Ordering::SeqCst);
        });
        let cancelled = run_bounded_worker(
            Path::new("powershell"),
            &[
                OsString::from("-NoProfile"),
                OsString::from("-Command"),
                OsString::from(format!(
                    "New-Item -ItemType File -Force '{}' | Out-Null; Start-Sleep -Seconds 20",
                    ready.display().to_string().replace('\'', "''"),
                )),
            ],
            Duration::from_secs(10),
            Duration::from_millis(25),
            &cancel_flag,
            None,
        );
        assert!(
            saw_ready.load(Ordering::SeqCst),
            "the hung worker must have created its ready file"
        );
        assert!(
            matches!(cancelled, WorkerProcessOutcome::Cancelled),
            "cancellation must terminate hung worker: {cancelled:?}"
        );

        let crashed = run_bounded_worker(
            Path::new("cmd"),
            &[OsString::from("/C"), OsString::from("exit 42")],
            Duration::from_secs(5),
            Duration::from_millis(25),
            &AtomicBool::new(false),
            None,
        );
        match crashed {
            WorkerProcessOutcome::Failed { exit_code, .. } => {
                assert_eq!(exit_code, Some(42));
            }
            other => panic!("expected Failed, got {other:?}"),
        }
    }

    #[cfg(windows)]
    #[test]
    fn excessive_pipe_output_is_drained_without_deadlock_and_capped_at_limit() {
        let outcome = run_bounded_worker(
            Path::new("powershell"),
            &[
                OsString::from("-NoProfile"),
                OsString::from("-Command"),
                OsString::from("[Console]::Out.Write('x' * 131072)"),
            ],
            Duration::from_secs(30),
            Duration::from_millis(25),
            &AtomicBool::new(false),
            None,
        );
        match outcome {
            WorkerProcessOutcome::Completed { stdout, .. } => {
                assert_eq!(stdout.len(), MAX_CAPTURED_PIPE_BYTES as usize);
            }
            other => panic!("expected Completed, got {other:?}"),
        }
    }

    #[test]
    fn property_results_must_match_every_submitted_task_exactly_once() {
        let task = PropertyExtractTask {
            source_id: SourceId(7),
            record_key: 42,
            modified_ts: 900,
            path: r"C:\clip.mp4".to_string(),
        };
        let other_task = PropertyExtractTask {
            record_key: 43,
            ..task.clone()
        };
        let result = PropertyExtractResult {
            source_id: task.source_id,
            record_key: task.record_key,
            modified_ts: task.modified_ts,
            extraction: cairn_protocol::status::PropertyExtraction::NoProperties,
        };
        assert_eq!(
            validate_property_results(std::slice::from_ref(&task), std::slice::from_ref(&result)),
            Ok(())
        );
        assert_eq!(
            validate_property_results(std::slice::from_ref(&task), &[]),
            Err("CairnWorker property output accounts for 0 of 1 tasks".to_string())
        );
        assert_eq!(
            validate_property_results(
                std::slice::from_ref(&task),
                &[result.clone(), result.clone()]
            ),
            Err("CairnWorker property output accounts for 2 of 1 tasks".to_string())
        );

        let duplicate = validate_property_results(
            &[task.clone(), other_task.clone()],
            &[result.clone(), result.clone()],
        )
        .expect_err("duplicate results must fail");
        assert!(
            duplicate.contains("duplicate property results"),
            "{duplicate}"
        );

        let mut mismatched = result.clone();
        mismatched.modified_ts += 1;
        let mismatched = validate_property_results(std::slice::from_ref(&task), &[mismatched])
            .expect_err("a result for an unsubmitted task must fail");
        assert!(mismatched.contains("unsubmitted task"), "{mismatched}");
        assert_eq!(
            validate_property_results(&[task.clone(), other_task], &[result]),
            Err("CairnWorker property output accounts for 1 of 2 tasks".to_string())
        );
    }

    #[test]
    fn extract_properties_isolated_short_circuits_empty_and_pre_cancelled() {
        let dir = tempfile::tempdir().expect("tempdir");
        let work_dir = dir.path().join("missing-work");

        let empty = extract_properties_isolated(
            Path::new("nonexistent-worker.exe"),
            &[],
            &work_dir,
            Duration::from_secs(1),
            &AtomicBool::new(false),
            None,
        );
        assert_eq!(empty, PropertyIsolationOutcome::Completed(Vec::new()));
        assert!(
            !work_dir.exists(),
            "empty task batch must not create work directory"
        );

        let task = PropertyExtractTask {
            source_id: SourceId::for_drive('C').expect("C:"),
            record_key: 1,
            modified_ts: 100,
            path: r"C:\sample.png".to_string(),
        };
        let cancelled = extract_properties_isolated(
            Path::new("nonexistent-worker.exe"),
            std::slice::from_ref(&task),
            &work_dir,
            Duration::from_secs(1),
            &AtomicBool::new(true),
            None,
        );
        assert_eq!(cancelled, PropertyIsolationOutcome::Cancelled);
        let shutdown_cancelled = extract_properties_isolated(
            Path::new("nonexistent-worker.exe"),
            &[task],
            &work_dir,
            Duration::from_secs(1),
            &AtomicBool::new(false),
            Some(&AtomicBool::new(true)),
        );
        assert_eq!(shutdown_cancelled, PropertyIsolationOutcome::Cancelled);
        assert!(
            !work_dir.exists(),
            "pre-cancelled batch must not create work directory"
        );
    }

    #[test]
    fn cleanup_stale_property_work_files_removes_only_prop_jsonl_scratch() {
        let dir = tempfile::tempdir().expect("tempdir");
        let batch = dir.path().join("prop-batch-1-2.jsonl");
        let out = dir.path().join("prop-out-1-2.jsonl");
        let unrelated = dir.path().join("keep.txt");
        std::fs::write(&batch, "{}").unwrap();
        std::fs::write(&out, "{}").unwrap();
        std::fs::write(&unrelated, "ok").unwrap();

        cleanup_stale_property_work_files(dir.path());

        assert!(!batch.exists());
        assert!(!out.exists());
        assert!(unrelated.exists());
    }

    #[cfg(windows)]
    #[test]
    fn extract_properties_isolated_handles_missing_malformed_and_valid_output_and_cleans_temp_files()
     {
        let dir = tempfile::tempdir().expect("tempdir");
        let work_dir = dir.path().join("work");
        let task = PropertyExtractTask {
            source_id: SourceId::for_drive('C').expect("C:"),
            record_key: 42,
            modified_ts: 900,
            path: r"C:\clip.mp4".to_string(),
        };

        let missing_cmd = dir.path().join("missing_out.cmd");
        std::fs::write(&missing_cmd, "@echo off\r\nexit /b 0\r\n").expect("write missing_out");
        match extract_properties_isolated(
            &missing_cmd,
            std::slice::from_ref(&task),
            &work_dir,
            Duration::from_secs(5),
            &AtomicBool::new(false),
            None,
        ) {
            PropertyIsolationOutcome::WorkerFailed { exit_code, reason } => {
                assert_eq!(exit_code, Some(0));
                assert!(reason.contains("worker output missing"), "{reason}");
            }
            other => panic!("expected WorkerFailed for missing output, got {other:?}"),
        }
        assert_eq!(
            std::fs::read_dir(&work_dir).expect("read work_dir").count(),
            0,
            "TempFileGuard must clean batch files after missing output"
        );

        let empty_cmd = dir.path().join("empty_out.cmd");
        std::fs::write(&empty_cmd, "@echo off\r\ntype nul> \"%~5\"\r\n").expect("write empty_out");
        match extract_properties_isolated(
            &empty_cmd,
            std::slice::from_ref(&task),
            &work_dir,
            Duration::from_secs(5),
            &AtomicBool::new(false),
            None,
        ) {
            PropertyIsolationOutcome::WorkerFailed { exit_code, reason } => {
                assert_eq!(exit_code, Some(0));
                assert!(reason.contains("accounts for 0 of 1 tasks"), "{reason}");
            }
            other => panic!("expected WorkerFailed for empty output, got {other:?}"),
        }

        let malformed_cmd = dir.path().join("malformed_out.cmd");
        std::fs::write(&malformed_cmd, "@echo off\r\necho not-json> \"%~5\"\r\n")
            .expect("write malformed_out");
        match extract_properties_isolated(
            &malformed_cmd,
            std::slice::from_ref(&task),
            &work_dir,
            Duration::from_secs(5),
            &AtomicBool::new(false),
            None,
        ) {
            PropertyIsolationOutcome::WorkerFailed { exit_code, reason } => {
                assert_eq!(exit_code, Some(0));
                assert!(reason.contains("malformed worker output line"), "{reason}");
            }
            other => panic!("expected WorkerFailed for malformed output, got {other:?}"),
        }
        assert_eq!(
            std::fs::read_dir(&work_dir).expect("read work_dir").count(),
            0,
            "TempFileGuard must clean batch files after malformed output"
        );

        let expected = PropertyExtractResult {
            source_id: task.source_id,
            record_key: task.record_key,
            modified_ts: task.modified_ts,
            extraction: cairn_protocol::status::PropertyExtraction::Found {
                properties: RecordPropertyData {
                    length_ms: Some(1500),
                    author: Some("tester".to_string()),
                    tags: None,
                    dimensions: Some((1920, 1080)),
                    framerate_mfps: Some(30_000),
                },
            },
        };
        let fixture = dir.path().join("valid_fixture.jsonl");
        std::fs::write(
            &fixture,
            format!("{}\n", serde_json::to_string(&expected).expect("json")),
        )
        .expect("write fixture");
        let valid_cmd = dir.path().join("valid_out.cmd");
        std::fs::write(
            &valid_cmd,
            format!(
                "@echo off\r\ncopy /Y \"{}\" \"%~5\" >nul\r\n",
                fixture.display()
            ),
        )
        .expect("write valid_out");

        let ok = extract_properties_isolated(
            &valid_cmd,
            std::slice::from_ref(&task),
            &work_dir,
            Duration::from_secs(5),
            &AtomicBool::new(false),
            None,
        );
        assert_eq!(ok, PropertyIsolationOutcome::Completed(vec![expected]));
        assert_eq!(
            std::fs::read_dir(&work_dir).expect("read work_dir").count(),
            0,
            "TempFileGuard must clean batch files after success"
        );
    }

    #[cfg(windows)]
    #[test]
    fn missing_worker_program_fails_without_starting_a_process() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("no-such-worker.exe");
        let outcome = run_bounded_worker(
            &missing,
            &[],
            Duration::from_secs(5),
            Duration::from_millis(25),
            &AtomicBool::new(false),
            None,
        );
        match outcome {
            WorkerProcessOutcome::Failed { exit_code, reason } => {
                assert_eq!(exit_code, None);
                assert!(reason.contains("could not start"), "{reason}");
            }
            other => panic!("expected Failed for missing worker, got {other:?}"),
        }
    }

    #[cfg(windows)]
    #[test]
    fn isolated_launch_runs_cmd_to_successful_exit() {
        let system_root = std::env::var("SystemRoot")
            .ok()
            .filter(|root| std::path::Path::new(root).is_absolute())
            .unwrap_or_else(|| r"C:\Windows".to_string());
        let cmd_path = PathBuf::from(&system_root).join("System32").join("cmd.exe");
        let whoami_path = PathBuf::from(&system_root)
            .join("System32")
            .join("whoami.exe");
        let field_present = |text: &str, name: &str| {
            text.lines()
                .any(|line| line.split_whitespace().next() == Some(name))
        };
        let baseline_output = std::process::Command::new(&whoami_path)
            .arg("/priv")
            .output()
            .expect("baseline whoami");
        assert!(
            baseline_output.status.success(),
            "baseline whoami failed: {}",
            String::from_utf8_lossy(&baseline_output.stderr)
        );
        let baseline = String::from_utf8_lossy(&baseline_output.stdout);
        let baseline_stripped: Vec<&str> = [
            "SeDebugPrivilege",
            "SeShutdownPrivilege",
            "SeIncreaseWorkingSetPrivilege",
        ]
        .into_iter()
        .filter(|name| field_present(&baseline, name))
        .collect();
        assert!(
            !baseline_stripped.is_empty(),
            "source token grants none of the stripped privileges; deletion cannot be verified: {baseline}"
        );
        let outcome = run_bounded_worker(
            &cmd_path,
            &[
                OsString::from("/C"),
                whoami_path.into_os_string(),
                OsString::from("/priv"),
            ],
            Duration::from_secs(10),
            Duration::from_millis(25),
            &AtomicBool::new(false),
            None,
        );
        match outcome {
            WorkerProcessOutcome::Completed { stdout, .. } => {
                let retained_line = stdout
                    .lines()
                    .find(|line| line.split_whitespace().next() == Some("SeChangeNotifyPrivilege"))
                    .expect("restricted token must retain SeChangeNotifyPrivilege");
                assert!(
                    !retained_line.contains("Disabled"),
                    "SeChangeNotifyPrivilege must stay enabled: {retained_line}"
                );
                for stripped in baseline_stripped {
                    assert!(
                        !field_present(&stdout, stripped),
                        "restricted token must delete {stripped}: {stdout}"
                    );
                }
            }
            other => panic!("expected Completed under isolated launch, got {other:?}"),
        }

        let crashed = run_bounded_worker(
            &cmd_path,
            &[OsString::from("/C"), OsString::from("exit 42")],
            Duration::from_secs(10),
            Duration::from_millis(25),
            &AtomicBool::new(false),
            None,
        );
        match crashed {
            WorkerProcessOutcome::Failed { exit_code, .. } => {
                assert_eq!(exit_code, Some(42));
            }
            other => {
                panic!("expected Failed with exit code 42 under isolated launch, got {other:?}")
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn normal_exit_terminates_grandchild_holding_inherited_stdout() {
        let system_root = std::env::var("SystemRoot")
            .ok()
            .filter(|root| std::path::Path::new(root).is_absolute())
            .unwrap_or_else(|| r"C:\Windows".to_string());
        let cmd_path = PathBuf::from(&system_root).join("System32").join("cmd.exe");
        let started = Instant::now();
        let outcome = run_bounded_worker(
            &cmd_path,
            &[
                OsString::from("/C"),
                OsString::from("echo done & start /B ping -n 30 127.0.0.1"),
            ],
            Duration::from_secs(10),
            Duration::from_millis(25),
            &AtomicBool::new(false),
            None,
        );
        match outcome {
            WorkerProcessOutcome::Completed { stdout, .. } => {
                assert!(stdout.contains("done"), "missing worker stdout: {stdout}");
                assert!(
                    started.elapsed() < Duration::from_secs(5),
                    "normal exit must terminate job grandchildren instead of waiting for pipe EOF"
                );
            }
            other => panic!("expected Completed without hanging on grandchild pipe, got {other:?}"),
        }
    }
}

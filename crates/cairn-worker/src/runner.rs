// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Subprocess CLI runner and batch execution loop for `CairnWorker.exe`.

#![forbid(unsafe_code)]

use crate::property_extract::extract_file_properties;
use cairn_content::indexer::ContentWriter;
use cairn_protocol::worker_cli::{
    ARG_BATCH, ARG_CLEAR, ARG_DELETE_BATCH, ARG_EXTRACT_PROPERTIES, ARG_INDEX_DIR, ARG_MAX_BYTES,
    ARG_OUT, PropertyOutputLine, WORKER_EXE_NAME,
};
use cairn_protocol::{ContentIndexTask, PropertyExtractTask, WorkerBatchSummary};
use clap::Parser;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use tracing::{error, info};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

#[derive(Parser, Debug)]
#[command(name = WORKER_EXE_NAME, about = "Cairn Service Worker")]
struct WorkerCli {
    #[arg(
        short,
        long = ARG_INDEX_DIR.trim_start_matches('-'),
        required_unless_present = "extract_properties",
        help = "Directory where Tantivy content index is stored"
    )]
    index_dir: Option<PathBuf>,

    #[arg(
        long = ARG_EXTRACT_PROPERTIES.trim_start_matches('-'),
        help = "Extract extended file properties instead of writing the content index"
    )]
    extract_properties: bool,

    #[arg(long = ARG_OUT.trim_start_matches('-'), help = "JSON Lines output path for property extraction mode")]
    out: Option<PathBuf>,

    #[arg(short, long = ARG_BATCH.trim_start_matches('-'), help = "JSON Lines batch produced by the service")]
    batch: Option<PathBuf>,

    #[arg(
        long = ARG_DELETE_BATCH.trim_start_matches('-'),
        help = "JSON Lines deletions produced by the service: one [volume_id, frn] pair per line"
    )]
    delete_batch: Option<PathBuf>,

    #[arg(
        long = ARG_MAX_BYTES.trim_start_matches('-'),
        default_value_t = 2 * 1024 * 1024,
        help = "Maximum document bytes to extract per file"
    )]
    max_bytes: usize,

    #[arg(long = ARG_CLEAR.trim_start_matches('-'), help = "Remove every document before applying this batch")]
    clear: bool,
}

enum IndexOneOutcome {
    Indexed,
    ExtractFailed(crate::extractor::ExtractError),
}

fn extract_and_index(
    writer: &ContentWriter,
    task: &ContentIndexTask,
    max_bytes: usize,
) -> Result<IndexOneOutcome, cairn_content::ContentIndexError> {
    let body = match crate::extractor::extract_file_text(Path::new(&task.path), max_bytes) {
        Ok(body) => body,
        Err(err) => return Ok(IndexOneOutcome::ExtractFailed(err)),
    };
    writer.index_document_deferred(
        task.volume_id,
        task.frn,
        task.size,
        task.modified_ts,
        &task.path,
        &body,
    )?;
    Ok(IndexOneOutcome::Indexed)
}

fn for_each_non_empty_line<R: BufRead, E>(
    mut reader: R,
    mut on_line: impl FnMut(&str) -> Result<(), E>,
) -> Result<(), Box<dyn std::error::Error>>
where
    E: Into<Box<dyn std::error::Error>>,
{
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            on_line(trimmed).map_err(Into::into)?;
        }
    }
    Ok(())
}

fn apply_batches<RB: BufRead, RD: BufRead>(
    writer: &ContentWriter,
    batch: Option<RB>,
    delete_batch: Option<RD>,
    clear: bool,
    max_bytes: usize,
) -> Result<(u64, u64), Box<dyn std::error::Error>> {
    if clear {
        writer.clear_deferred()?;
    }

    let mut processed = 0u64;
    let mut failed = 0u64;
    let mut deletions = Vec::new();
    if let Some(delete_reader) = delete_batch {
        for_each_non_empty_line(delete_reader, |line| {
            deletions.push(serde_json::from_str::<(u64, u64)>(line)?);
            Ok::<(), Box<dyn std::error::Error>>(())
        })?;
        writer.delete_documents_deferred(&deletions)?;
    }

    if let Some(batch_reader) = batch {
        for_each_non_empty_line(batch_reader, |line| {
            let task: ContentIndexTask = serde_json::from_str(line)?;
            match extract_and_index(writer, &task, max_bytes)? {
                IndexOneOutcome::Indexed => processed += 1,
                IndexOneOutcome::ExtractFailed(err) => {
                    failed += 1;
                    info!("Skipped {}: {err}", task.path);
                }
            }
            Ok::<(), Box<dyn std::error::Error>>(())
        })?;
    }

    if clear || !deletions.is_empty() || processed > 0 {
        writer.commit()?;
    }

    Ok((processed, failed))
}

pub fn main_entry() -> std::process::ExitCode {
    let args = WorkerCli::parse();

    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::from_default_env())
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
        .init();

    crate::enter_background_mode();

    match run(args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            error!("{error}");
            std::process::ExitCode::from(worker_exit_code(error.as_ref()))
        }
    }
}

fn worker_exit_code(error: &(dyn std::error::Error + 'static)) -> u8 {
    use cairn_protocol::worker_exit;
    match cairn_content::raw_os_error(error) {
        Some(5) => worker_exit::ACCESS_DENIED,
        Some(32) => worker_exit::SHARING_VIOLATION,
        _ => worker_exit::FAILED,
    }
}

fn open_buf_reader(path: &Path) -> std::io::Result<BufReader<File>> {
    Ok(BufReader::new(File::open(path)?))
}

fn run_worker<RB: BufRead, RD: BufRead, W: Write>(
    index_dir: &Path,
    batch: Option<RB>,
    delete_batch: Option<RD>,
    clear: bool,
    max_bytes: usize,
    out: &mut W,
) -> Result<(), Box<dyn std::error::Error>> {
    let writer = ContentWriter::open_or_create(index_dir)?;

    let mut summary = WorkerBatchSummary::default();
    if batch.is_some() || delete_batch.is_some() {
        let (processed, failed) = apply_batches(&writer, batch, delete_batch, clear, max_bytes)?;
        summary.processed = processed;
        summary.failed = failed;
    } else if clear {
        writer.clear()?;
    } else {
        info!("Nothing to do: pass {ARG_BATCH}, {ARG_DELETE_BATCH} or {ARG_CLEAR}");
    }
    writer.wait_for_merges()?;

    writeln!(out, "{}", serde_json::to_string(&summary)?)?;
    out.flush()?;
    Ok(())
}

fn write_property_output_file(
    out_path: &Path,
    batch: Option<BufReader<File>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out_path)?;
    let mut writer = BufWriter::new(file);
    run_property_worker(batch, &mut writer)?;
    writer.flush()?;
    Ok(())
}

fn run_property_worker<RB: BufRead, W: Write>(
    batch: Option<RB>,
    out: &mut W,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(reader) = batch {
        let mut malformed = 0u64;
        for_each_non_empty_line(reader, |line| {
            let task: PropertyExtractTask = match serde_json::from_str(line) {
                Ok(task) => task,
                Err(err) => {
                    malformed += 1;
                    error!("Malformed property task: {err}");
                    return Ok::<(), Box<dyn std::error::Error>>(());
                }
            };
            let result: PropertyOutputLine = PropertyOutputLine {
                source_id: task.source_id,
                record_key: task.record_key,
                modified_ts: task.modified_ts,
                extraction: extract_file_properties(Path::new(&task.path)),
            };
            let encoded = serde_json::to_string(&result)?;
            writeln!(out, "{encoded}")?;
            Ok(())
        })?;
        if malformed > 0 {
            return Err(format!("{malformed} malformed property task(s)").into());
        }
        out.flush()?;
    }
    Ok(())
}

fn run(args: WorkerCli) -> Result<(), Box<dyn std::error::Error>> {
    if args.extract_properties {
        let Some(out_path) = args.out.as_deref() else {
            return Err(format!("{ARG_EXTRACT_PROPERTIES} requires {ARG_OUT}").into());
        };
        let batch = args.batch.as_deref().map(open_buf_reader).transpose()?;
        write_property_output_file(out_path, batch)?;
        let stdout = std::io::stdout();
        let mut lock = stdout.lock();
        writeln!(lock, "{{}}")?;
        lock.flush()?;
        return Ok(());
    }

    let index_dir = args
        .index_dir
        .as_deref()
        .ok_or_else(|| -> Box<dyn std::error::Error> {
            format!("{ARG_INDEX_DIR} is required unless {ARG_EXTRACT_PROPERTIES} is set").into()
        })?;
    let batch = args.batch.as_deref().map(open_buf_reader).transpose()?;
    let delete_batch = args
        .delete_batch
        .as_deref()
        .map(open_buf_reader)
        .transpose()?;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    run_worker(
        index_dir,
        batch,
        delete_batch,
        args.clear,
        args.max_bytes,
        &mut out,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_properties_without_out_is_an_explicit_error() {
        let args = WorkerCli::try_parse_from(["CairnWorker", "--extract-properties"])
            .expect("parse extract-properties");
        let error = run(args).expect_err("extract-properties without out must fail");
        assert!(error.to_string().contains(ARG_OUT), "{error}");
        assert!(
            error.to_string().contains(ARG_EXTRACT_PROPERTIES),
            "{error}"
        );
    }

    #[test]
    fn malformed_property_task_fails_the_worker() {
        use std::io::Cursor;

        let mut out = Vec::new();
        let error = run_property_worker(Some(Cursor::new(b"not json\n")), &mut out)
            .expect_err("a malformed property task must fail the worker");
        assert!(
            error.to_string().contains("malformed property task"),
            "{error}"
        );
        assert!(out.is_empty());
    }

    #[test]
    fn test_apply_batches_empty_and_malformed() {
        use std::io::Cursor;

        let temp = tempfile::tempdir().expect("tempdir");
        let idx_dir = temp.path().join("idx");
        let writer = ContentWriter::open_or_create(&idx_dir).expect("create writer");

        let (processed, failed) = apply_batches(
            &writer,
            None::<Cursor<&[u8]>>,
            None::<Cursor<&[u8]>>,
            false,
            1024 * 1024,
        )
        .expect("empty batch");
        assert_eq!(processed, 0);
        assert_eq!(failed, 0);

        let del_file = temp.path().join("dels.jsonl");
        std::fs::write(&del_file, "not a json\n[1, 2]\n").expect("write dels");

        let batch_file = temp.path().join("batch.jsonl");
        let valid_doc = temp.path().join("doc.txt");
        std::fs::write(&valid_doc, "Searchable text content here").expect("write doc");

        let valid_task = ContentIndexTask {
            volume_id: 1,
            frn: 10,
            size: 27,
            modified_ts: 1000,
            path: valid_doc.to_string_lossy().into_owned(),
        };

        let batch_contents = format!(
            "invalid task line\n{}\n",
            serde_json::to_string(&valid_task).expect("json")
        );
        std::fs::write(&batch_file, batch_contents).expect("write batch");

        apply_batches(
            &writer,
            Some(open_buf_reader(&batch_file).expect("open batch")),
            Some(open_buf_reader(&del_file).expect("open dels")),
            false,
            1024 * 1024,
        )
        .expect_err("a malformed service-generated deletion batch must abort before commit");

        std::fs::write(&del_file, "[1, 2]\n").expect("write valid dels");
        apply_batches(
            &writer,
            Some(open_buf_reader(&batch_file).expect("open batch")),
            Some(open_buf_reader(&del_file).expect("open dels")),
            false,
            1024 * 1024,
        )
        .expect_err("a malformed service-generated index batch must abort before commit");

        std::fs::write(
            &batch_file,
            format!("{}\n", serde_json::to_string(&valid_task).expect("json")),
        )
        .expect("rewrite batch");
        let (processed, failed) = apply_batches(
            &writer,
            Some(open_buf_reader(&batch_file).expect("open batch")),
            Some(open_buf_reader(&del_file).expect("open dels")),
            false,
            1024 * 1024,
        )
        .expect("apply batches");

        assert_eq!(processed, 1);
        assert_eq!(failed, 0);
    }

    #[derive(Debug)]
    struct WrappedError(std::io::Error);

    impl std::fmt::Display for WrappedError {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(formatter, "wrapped: {}", self.0)
        }
    }

    impl std::error::Error for WrappedError {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.0)
        }
    }

    #[test]
    fn exit_codes_name_the_os_failure_even_when_wrapped() {
        use cairn_protocol::worker_exit;

        assert_eq!(
            worker_exit_code(&std::io::Error::from_raw_os_error(5)),
            worker_exit::ACCESS_DENIED
        );
        assert_eq!(
            worker_exit_code(&std::io::Error::from_raw_os_error(32)),
            worker_exit::SHARING_VIOLATION
        );
        assert_eq!(
            worker_exit_code(&std::io::Error::from_raw_os_error(2)),
            worker_exit::FAILED
        );
        assert_eq!(
            worker_exit_code(&WrappedError(std::io::Error::from_raw_os_error(32))),
            worker_exit::SHARING_VIOLATION,
            "a Tantivy/extractor wrapper must not hide the retryable OS error"
        );
        assert_eq!(
            worker_exit_code(&WrappedError(std::io::Error::from_raw_os_error(5))),
            worker_exit::ACCESS_DENIED
        );
    }

    #[test]
    fn run_worker_writes_summary_and_persists_content_writer_index() {
        use cairn_content::ContentSearcher;
        use std::io::Cursor;

        let temp = tempfile::tempdir().expect("tempdir");
        let idx_dir = temp.path().join("idx");
        let doc_a = temp.path().join("alpha.txt");
        let doc_b = temp.path().join("beta.txt");
        std::fs::write(&doc_a, "Rust 全文检索架构").expect("write alpha");
        std::fs::write(&doc_b, "将被删除的旧文档").expect("write beta");

        let seed_task = ContentIndexTask {
            volume_id: 1,
            frn: 200,
            size: 24,
            modified_ts: 100,
            path: doc_b.to_string_lossy().into_owned(),
        };
        let seed_jsonl = format!("{}\n", serde_json::to_string(&seed_task).unwrap());
        let mut seed_out = Vec::new();
        run_worker(
            &idx_dir,
            Some(Cursor::new(seed_jsonl.as_bytes())),
            None::<Cursor<&[u8]>>,
            false,
            1024 * 1024,
            &mut seed_out,
        )
        .expect("seed run_worker");

        let new_task = ContentIndexTask {
            volume_id: 1,
            frn: 100,
            size: 23,
            modified_ts: 200,
            path: doc_a.to_string_lossy().into_owned(),
        };
        let batch_jsonl = format!("{}\n", serde_json::to_string(&new_task).unwrap());
        let delete_jsonl = "[1, 200]\n";
        let mut out = Vec::new();
        run_worker(
            &idx_dir,
            Some(Cursor::new(batch_jsonl.as_bytes())),
            Some(Cursor::new(delete_jsonl.as_bytes())),
            false,
            1024 * 1024,
            &mut out,
        )
        .expect("update+delete run_worker");

        let summary: WorkerBatchSummary =
            serde_json::from_slice(&out).expect("stdout must carry the typed batch summary");
        assert_eq!(summary.processed, 1);
        assert_eq!(summary.failed, 0);

        let searcher = ContentSearcher::open(&idx_dir).expect("open searcher");
        assert_eq!(searcher.document_count().unwrap(), 1);
        let hits = searcher.search_all_frns("全文检索").unwrap();
        assert_eq!(hits, [(1, 100)]);
        assert!(searcher.search_all_frns("旧文档").unwrap().is_empty());
    }

    #[test]
    fn clear_only_run_still_emits_a_batch_summary() {
        let temp = tempfile::tempdir().expect("tempdir");
        let idx_dir = temp.path().join("idx");
        let mut out = Vec::new();
        run_worker(
            &idx_dir,
            None::<std::io::Cursor<&[u8]>>,
            None::<std::io::Cursor<&[u8]>>,
            true,
            1024 * 1024,
            &mut out,
        )
        .expect("clear-only run_worker");

        let summary: WorkerBatchSummary =
            serde_json::from_slice(&out).expect("stdout must carry the typed batch summary");
        assert_eq!(summary, WorkerBatchSummary::default());
    }

    #[test]
    fn write_property_output_file_propagates_errors_and_uses_create_new() {
        use std::io::Cursor;

        struct FailingWriter;
        impl Write for FailingWriter {
            fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "injected write error",
                ))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let existing_out = temp.path().join("existing.jsonl");
        std::fs::write(&existing_out, "prior").unwrap();
        let exists_err = write_property_output_file(&existing_out, None)
            .expect_err("existing property output file must fail create_new");
        let io_err = exists_err
            .downcast_ref::<std::io::Error>()
            .expect("io error when output exists");
        assert_eq!(io_err.kind(), std::io::ErrorKind::AlreadyExists);

        let task = PropertyExtractTask {
            source_id: cairn_core::property_store::SourceId::for_drive('C').unwrap(),
            record_key: 1,
            modified_ts: 10,
            path: temp
                .path()
                .join("missing.txt")
                .to_string_lossy()
                .into_owned(),
        };
        let batch = format!("{}\n", serde_json::to_string(&task).unwrap());
        let err = run_property_worker(Some(Cursor::new(batch.as_bytes())), &mut FailingWriter)
            .expect_err("write errors must propagate instead of being discarded");
        assert!(err.to_string().contains("injected write error"));
    }

    #[test]
    fn worker_cli_parses_all_flags() {
        use clap::Parser as _;

        let args = WorkerCli::try_parse_from([
            "CairnWorker",
            "--index-dir",
            "idx",
            "--batch",
            "b.jsonl",
            "--out",
            "o.jsonl",
            "--max-bytes",
            "42",
            "--delete-batch",
            "d.jsonl",
            "--clear",
        ])
        .expect("all worker flags parse");
        assert_eq!(args.index_dir.as_deref(), Some(Path::new("idx")));
        assert_eq!(args.batch.as_deref(), Some(Path::new("b.jsonl")));
        assert_eq!(args.out.as_deref(), Some(Path::new("o.jsonl")));
        assert_eq!(args.delete_batch.as_deref(), Some(Path::new("d.jsonl")));
        assert_eq!(args.max_bytes, 42);
        assert!(args.clear);
        assert!(!args.extract_properties);
    }

    #[test]
    fn extract_only_failures_preserve_existing_index_without_empty_commit() {
        use cairn_content::ContentSearcher;
        use std::io::Cursor;

        let temp = tempfile::tempdir().expect("tempdir");
        let idx_dir = temp.path().join("idx");
        let doc = temp.path().join("kept.txt");
        std::fs::write(&doc, "original searchable payload").expect("write doc");

        let seed = ContentIndexTask {
            volume_id: 1,
            frn: 77,
            size: 27,
            modified_ts: 100,
            path: doc.to_string_lossy().into_owned(),
        };
        let mut out = Vec::new();
        run_worker(
            &idx_dir,
            Some(Cursor::new(
                format!("{}\n", serde_json::to_string(&seed).unwrap()).into_bytes(),
            )),
            None::<Cursor<&[u8]>>,
            false,
            1024 * 1024,
            &mut out,
        )
        .expect("seed index");

        let missing = ContentIndexTask {
            volume_id: 1,
            frn: 77,
            size: 27,
            modified_ts: 200,
            path: temp
                .path()
                .join("missing.txt")
                .to_string_lossy()
                .into_owned(),
        };
        out.clear();
        run_worker(
            &idx_dir,
            Some(Cursor::new(
                format!("{}\n", serde_json::to_string(&missing).unwrap()).into_bytes(),
            )),
            None::<Cursor<&[u8]>>,
            false,
            1024 * 1024,
            &mut out,
        )
        .expect("missing file skips extraction without losing old doc");
        let summary: WorkerBatchSummary = serde_json::from_slice(&out).expect("summary");
        assert_eq!(summary.processed, 0);
        assert_eq!(summary.failed, 1);

        let searcher = ContentSearcher::open(&idx_dir).expect("open searcher");
        assert_eq!(searcher.search_all_frns("original").unwrap(), [(1, 77)]);
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

//! `CairnService.exe`: Windows background service host for Cairn.

use cairn_service::security::{default_service_data_root, prepare_data_layout};
use cairn_service::service;
use cairn_service::startup::ServiceRuntime;
use clap::Parser;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing::info;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

const MAX_SERVICE_LOG_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Parser, Debug)]
#[command(name = "CairnService", about = "Cairn Service")]
struct Cli {
    /// Run as a standalone console process (for development and testing)
    #[arg(short, long)]
    console: bool,
}

struct RotatingLogState {
    path: PathBuf,
    max_bytes: u64,
    bytes_written: u64,
    file: Option<File>,
}

impl RotatingLogState {
    fn open(path: PathBuf, max_bytes: u64) -> io::Result<Self> {
        let mut bytes_written = match std::fs::metadata(&path) {
            Ok(meta) => meta.len(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => 0,
            Err(err) => return Err(err),
        };
        if bytes_written >= max_bytes {
            Self::move_to_backup(&path)?;
            bytes_written = 0;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Self {
            path,
            max_bytes,
            bytes_written,
            file: Some(file),
        })
    }

    fn move_to_backup(path: &Path) -> io::Result<()> {
        let Some(parent) = path.parent() else {
            return Ok(());
        };
        let prev_path = parent.join("service.prev.log");
        match std::fs::remove_file(&prev_path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        match std::fs::rename(path, prev_path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }

    fn rotate(&mut self) -> io::Result<()> {
        if let Some(mut file) = self.file.take() {
            file.flush()?;
        }
        Self::move_to_backup(&self.path)?;
        self.file = Some(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)?,
        );
        self.bytes_written = 0;
        Ok(())
    }

    fn write_bytes(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.max_bytes > 0
            && self.bytes_written > 0
            && self.bytes_written.saturating_add(buf.len() as u64) > self.max_bytes
        {
            self.rotate()?;
        }
        if self.file.is_none() {
            self.file = Some(
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.path)?,
            );
        }
        let written = self.file.as_mut().expect("opened above").write(buf)?;
        self.bytes_written = self.bytes_written.saturating_add(written as u64);
        Ok(written)
    }

    fn flush_file(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_mut() {
            file.flush()?;
        }
        Ok(())
    }
}

#[derive(Clone)]
struct RotatingLogWriter {
    state: Arc<Mutex<RotatingLogState>>,
}

impl RotatingLogWriter {
    fn open(path: PathBuf, max_bytes: u64) -> io::Result<Self> {
        Ok(Self {
            state: Arc::new(Mutex::new(RotatingLogState::open(path, max_bytes)?)),
        })
    }
}

struct RotatingLogGuard {
    state: Arc<Mutex<RotatingLogState>>,
}

impl Write for RotatingLogGuard {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.state
            .lock()
            .map_err(|_| io::Error::other("service log mutex poisoned"))?
            .write_bytes(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.state
            .lock()
            .map_err(|_| io::Error::other("service log mutex poisoned"))?
            .flush_file()
    }
}

impl<'a> MakeWriter<'a> for RotatingLogWriter {
    type Writer = RotatingLogGuard;

    fn make_writer(&'a self) -> Self::Writer {
        RotatingLogGuard {
            state: Arc::clone(&self.state),
        }
    }
}

fn init_logging(console: bool) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));

    if !console {
        match prepare_data_layout(&default_service_data_root())
            .map_err(|err| err.to_string())
            .and_then(|layout| {
                RotatingLogWriter::open(layout.logs_dir.join("service.log"), MAX_SERVICE_LOG_BYTES)
                    .map_err(|err| err.to_string())
            }) {
            Ok(log_writer) => {
                tracing_subscriber::registry()
                    .with(filter)
                    .with(
                        tracing_subscriber::fmt::layer()
                            .with_ansi(false)
                            .with_writer(log_writer),
                    )
                    .init();
                return;
            }
            Err(err) => {
                eprintln!("CairnService: failed to initialize service file log: {err}");
            }
        }
    }

    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .init();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Cli::parse();
    init_logging(args.console);

    service::initialize_query_runtime()?;

    if args.console {
        info!("Running Cairn Service in interactive console mode...");
        let rt = tokio::runtime::Runtime::new()?;
        let runtime = ServiceRuntime::build()?;
        rt.block_on(async move {
            let shutdown = async {
                let _ = tokio::signal::ctrl_c().await;
                info!("Ctrl+C received, shutting down gracefully...");
            };
            runtime.run(shutdown).await
        })?;
    } else {
        #[cfg(windows)]
        {
            service::run_service()?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::RotatingLogWriter;
    use std::io::Write;
    use tracing_subscriber::fmt::MakeWriter;

    #[test]
    fn service_log_rotates_on_startup_and_during_active_writes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let log_path = dir.path().join("service.log");
        let prev_path = dir.path().join("service.prev.log");

        std::fs::write(&log_path, vec![b'a'; 128]).expect("seed log");
        let writer = RotatingLogWriter::open(log_path.clone(), 64).expect("open rotated");
        {
            let mut handle = writer.make_writer();
            write!(handle, "{}", "b".repeat(40)).expect("write first chunk");
            write!(handle, "{}", "c".repeat(40)).expect("rotate on second chunk");
            handle.flush().expect("flush");
        }

        assert!(prev_path.exists());
        assert_eq!(std::fs::read(&prev_path).unwrap(), vec![b'b'; 40]);
        assert_eq!(std::fs::read(&log_path).unwrap(), vec![b'c'; 40]);
    }
}

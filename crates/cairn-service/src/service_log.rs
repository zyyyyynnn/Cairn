// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Size-bounded rotating log writer for `CairnService.exe`.

#![forbid(unsafe_code)]

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing_subscriber::fmt::MakeWriter;

const ROTATE_RETRY_COOLDOWN: Duration = Duration::from_secs(5);
const MAX_ROTATE_BACKOFF_BYTES: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RotateBackoff {
    retry_after: Instant,
    next_retry_at_bytes: u64,
}

struct RotatingLogState {
    path: PathBuf,
    max_bytes: u64,
    bytes_written: u64,
    file: Option<File>,
    rotate_backoff: Option<RotateBackoff>,
}

impl RotatingLogState {
    fn open(path: PathBuf, max_bytes: u64) -> io::Result<Self> {
        let bytes_written = match std::fs::metadata(&path) {
            Ok(meta) => meta.len(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => 0,
            Err(err) => return Err(err),
        };
        let mut state = Self {
            path,
            max_bytes,
            bytes_written,
            file: None,
            rotate_backoff: None,
        };
        if state.max_bytes > 0 && state.bytes_written >= state.max_bytes {
            let _ = state.rotate_at(Instant::now())?;
        }
        if state.file.is_none() {
            state.file = Some(Self::open_append(&state.path)?);
        }
        Ok(state)
    }

    fn open_append(path: &Path) -> io::Result<File> {
        OpenOptions::new().create(true).append(true).open(path)
    }

    fn backoff_step_bytes(&self) -> u64 {
        (self.max_bytes / 4).clamp(1, MAX_ROTATE_BACKOFF_BYTES)
    }

    fn enter_backoff(&mut self, base_bytes: u64, now: Instant) {
        let step = self.backoff_step_bytes();
        self.rotate_backoff = Some(RotateBackoff {
            retry_after: now + ROTATE_RETRY_COOLDOWN,
            next_retry_at_bytes: base_bytes.saturating_add(step),
        });
    }

    fn should_rotate(&self, buf_len: usize, now: Instant) -> bool {
        if self.max_bytes == 0 || self.bytes_written == 0 {
            return false;
        }
        let projected = self.bytes_written.saturating_add(buf_len as u64);
        if projected <= self.max_bytes {
            return false;
        }
        match self.rotate_backoff {
            None => true,
            Some(backoff) => now >= backoff.retry_after || projected >= backoff.next_retry_at_bytes,
        }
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

    fn rotate_at(&mut self, now: Instant) -> io::Result<bool> {
        if let Some(mut file) = self.file.take() {
            let _ = file.flush();
        }
        match Self::move_to_backup(&self.path) {
            Ok(()) => {
                self.file = Some(Self::open_append(&self.path)?);
                self.bytes_written = 0;
                self.rotate_backoff = None;
                Ok(true)
            }
            Err(_) => {
                self.file = Some(Self::open_append(&self.path)?);
                self.enter_backoff(self.bytes_written, now);
                Ok(false)
            }
        }
    }

    fn write_bytes(&mut self, buf: &[u8]) -> io::Result<usize> {
        let now = Instant::now();
        let mut attempted_rotation = false;
        if self.should_rotate(buf.len(), now) {
            attempted_rotation = true;
            let _ = self.rotate_at(now)?;
        }
        if self.file.is_none() {
            self.file = Some(Self::open_append(&self.path)?);
        }
        let written = self.file.as_mut().expect("opened above").write(buf)?;
        self.bytes_written = self.bytes_written.saturating_add(written as u64);
        if attempted_rotation && self.rotate_backoff.is_some() {
            self.enter_backoff(self.bytes_written, now);
        }
        Ok(written)
    }

    fn flush_file(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_mut() {
            file.flush()?;
        }
        Ok(())
    }
}

/// Thread-safe `tracing_subscriber` writer that rotates `service.log` to `service.prev.log`.
#[derive(Clone)]
pub struct RotatingLogWriter {
    state: Arc<Mutex<RotatingLogState>>,
}

impl RotatingLogWriter {
    /// Opens or initializes a rotating log file bounded to `max_bytes`.
    pub fn open(path: PathBuf, max_bytes: u64) -> io::Result<Self> {
        Ok(Self {
            state: Arc::new(Mutex::new(RotatingLogState::open(path, max_bytes)?)),
        })
    }
}

/// Lock-guarded write handle yielded by [`RotatingLogWriter::make_writer`].
pub struct RotatingLogGuard {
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

    #[cfg(windows)]
    #[test]
    fn service_log_keeps_appending_under_rotation_lock_and_recovers_when_released() {
        use std::fs::OpenOptions;
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let dir = tempfile::tempdir().expect("tempdir");
        let log_path = dir.path().join("service.log");
        let prev_path = dir.path().join("service.prev.log");
        std::fs::write(&prev_path, b"locked-prev").expect("seed prev log");

        let lock_handle = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&prev_path)
            .expect("lock prev log");

        let writer = RotatingLogWriter::open(log_path.clone(), 64).expect("open writer");
        {
            let mut handle = writer.make_writer();
            write!(handle, "{}", "a".repeat(40)).expect("write first chunk");
            write!(handle, "{}", "b".repeat(40)).expect("blocked rotation still appends");
            handle.flush().expect("flush under lock");
        }
        assert_eq!(
            std::fs::read(&log_path).unwrap(),
            [vec![b'a'; 40], vec![b'b'; 40]].concat()
        );
        assert_eq!(std::fs::read(&prev_path).unwrap(), b"locked-prev");
        let backoff_before = {
            let state = writer.state.lock().expect("lock state");
            assert!(state.file.is_some());
            state.rotate_backoff.expect("blocked rotation sets backoff")
        };

        {
            let mut handle = writer.make_writer();
            write!(handle, "{}", "c".repeat(8)).expect("throttled append within backoff");
            handle.flush().expect("flush throttled append");
        }
        assert_eq!(
            std::fs::read(&log_path).unwrap(),
            [vec![b'a'; 40], vec![b'b'; 40], vec![b'c'; 8]].concat()
        );
        {
            let state = writer.state.lock().expect("lock state");
            assert_eq!(
                state.rotate_backoff,
                Some(backoff_before),
                "throttled writes inside backoff must not re-attempt rotation"
            );
        }

        {
            let mut handle = writer.make_writer();
            write!(handle, "{}", "e".repeat(16)).expect("locked threshold retry still appends");
            handle.flush().expect("flush locked threshold retry");
        }

        {
            let state = writer.state.lock().expect("lock state");
            let retried = state
                .rotate_backoff
                .expect("still locked at retry threshold keeps backoff");
            assert!(retried.next_retry_at_bytes > backoff_before.next_retry_at_bytes);
        }

        drop(lock_handle);

        {
            let mut handle = writer.make_writer();
            write!(handle, "{}", "d".repeat(20)).expect("write beyond backoff recovers rotation");
            handle.flush().expect("flush recovered log");
        }
        assert_eq!(
            std::fs::read(&prev_path).unwrap(),
            [
                vec![b'a'; 40],
                vec![b'b'; 40],
                vec![b'c'; 8],
                vec![b'e'; 16],
            ]
            .concat()
        );
        assert_eq!(std::fs::read(&log_path).unwrap(), vec![b'd'; 20]);
        {
            let state = writer.state.lock().expect("lock state");
            assert!(state.rotate_backoff.is_none());
            assert_eq!(state.bytes_written, 20);
        }
    }
}

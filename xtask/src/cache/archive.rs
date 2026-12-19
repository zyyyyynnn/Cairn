// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ArchiveError {
    message: String,
}

impl ArchiveError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub(crate) fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ArchiveError {}

enum ChannelMessage {
    Data(Vec<u8>),
    Error(String),
}

struct ChannelWriter {
    tx: SyncSender<ChannelMessage>,
    buffer: Vec<u8>,
}

impl ChannelWriter {
    fn new(tx: SyncSender<ChannelMessage>) -> Self {
        Self {
            tx,
            buffer: Vec::new(),
        }
    }

    fn send_buffer(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let chunk = std::mem::take(&mut self.buffer);
        self.tx
            .send(ChannelMessage::Data(chunk))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "archive consumer closed"))
    }
}

impl Write for ChannelWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        self.buffer.extend_from_slice(data);
        if self.buffer.len() >= 64 * 1024 {
            self.send_buffer()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.send_buffer()
    }
}

impl Drop for ChannelWriter {
    fn drop(&mut self) {
        let _ = self.send_buffer();
    }
}

pub(crate) struct ArchiveReader {
    rx: Receiver<ChannelMessage>,
    pending: Vec<u8>,
    offset: usize,
    failed: Option<ArchiveError>,
}

impl ArchiveReader {
    fn new(rx: Receiver<ChannelMessage>) -> Self {
        Self {
            rx,
            pending: Vec::new(),
            offset: 0,
            failed: None,
        }
    }
}

impl Read for ArchiveReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        loop {
            if self.offset < self.pending.len() {
                let remaining = &self.pending[self.offset..];
                let count = remaining.len().min(output.len());
                output[..count].copy_from_slice(&remaining[..count]);
                self.offset += count;
                if self.offset == self.pending.len() {
                    self.pending.clear();
                    self.offset = 0;
                }
                return Ok(count);
            }
            match self.rx.recv() {
                Ok(ChannelMessage::Data(chunk)) => {
                    self.pending = chunk;
                    self.offset = 0;
                }
                Ok(ChannelMessage::Error(message)) => {
                    let error = ArchiveError::new(message);
                    self.failed = Some(error.clone());
                    return Err(io::Error::other(error));
                }
                Err(_) => return Ok(0),
            }
        }
    }
}

pub(crate) struct ArchiveCompletion {
    handle: Option<JoinHandle<Result<(), ArchiveError>>>,
}

impl ArchiveCompletion {
    pub(crate) fn finish(&mut self) -> Result<(), ArchiveError> {
        let Some(handle) = self.handle.take() else {
            return Ok(());
        };
        match handle.join() {
            Ok(result) => result,
            Err(_) => Err(ArchiveError::new("archive producer panicked")),
        }
    }
}

impl Drop for ArchiveCompletion {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub(crate) struct ArchiveStream {
    reader: Option<ArchiveReader>,
    completion: Option<ArchiveCompletion>,
    cancelled: Arc<AtomicBool>,
}

impl ArchiveStream {
    pub(crate) fn into_parts(mut self) -> (ArchiveReader, ArchiveCompletion, Arc<AtomicBool>) {
        (
            self.reader.take().expect("archive reader present"),
            self.completion.take().expect("archive completion present"),
            Arc::clone(&self.cancelled),
        )
    }
}

pub(crate) fn spawn_tar_zstd(
    workspace: &Path,
    items: &[String],
    excludes: &[String],
) -> Result<ArchiveStream, ArchiveError> {
    for item in items {
        if item.contains(['\r', '\n']) {
            return Err(ArchiveError::new(format!(
                "tar archive: archive item contains a newline: {item:?}"
            )));
        }
    }
    let workspace = workspace.to_path_buf();
    let items = items.to_vec();
    let excludes = excludes.to_vec();
    let (tx, rx) = mpsc::sync_channel(8);
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_for_thread = Arc::clone(&cancelled);
    let handle = thread::spawn(move || {
        produce_archive(&workspace, &items, &excludes, tx, cancelled_for_thread)
    });
    Ok(ArchiveStream {
        reader: Some(ArchiveReader::new(rx)),
        completion: Some(ArchiveCompletion {
            handle: Some(handle),
        }),
        cancelled,
    })
}

fn produce_archive(
    workspace: &Path,
    items: &[String],
    excludes: &[String],
    tx: SyncSender<ChannelMessage>,
    cancelled: Arc<AtomicBool>,
) -> Result<(), ArchiveError> {
    let writer = ChannelWriter::new(tx.clone());
    let encoder = zstd::stream::write::Encoder::new(writer, 3)
        .map_err(|error| ArchiveError::new(format!("Could not start zstd encoder: {error}")))?;
    let mut builder = tar::Builder::new(encoder);
    builder.follow_symlinks(false);
    let result = (|| -> Result<(), ArchiveError> {
        for item in items {
            let relative = item.trim_end_matches('/');
            let source = workspace.join(relative);
            let metadata = fs::symlink_metadata(&source).map_err(|error| {
                ArchiveError::new(format!("Could not archive {relative}: {error}"))
            })?;
            if metadata.is_dir() {
                append_directory(&mut builder, workspace, relative, excludes)?;
            } else {
                append_entry(&mut builder, &source, relative)?;
            }
        }
        Ok(())
    })();
    let result = result.and_then(|()| {
        let encoder = builder
            .into_inner()
            .map_err(|error| map_archive_io(error, &cancelled))?;
        let mut writer = encoder
            .finish()
            .map_err(|error| map_archive_io(error, &cancelled))?;
        writer
            .flush()
            .map_err(|error| map_archive_io(error, &cancelled))?;
        Ok(())
    });
    if let Err(error) = &result
        && !cancelled.load(Ordering::SeqCst)
    {
        let _ = tx.send(ChannelMessage::Error(error.message.clone()));
    }
    if cancelled.load(Ordering::SeqCst) && result.as_ref().is_err_and(is_broken_pipe) {
        return Ok(());
    }
    result
}

fn is_broken_pipe(error: &ArchiveError) -> bool {
    error.message.contains("Broken pipe") || error.message.contains("archive consumer closed")
}

fn map_archive_io(error: io::Error, cancelled: &AtomicBool) -> ArchiveError {
    if cancelled.load(Ordering::SeqCst) && error.kind() == io::ErrorKind::BrokenPipe {
        ArchiveError::new("archive consumer closed")
    } else {
        ArchiveError::new(error.to_string())
    }
}

fn append_directory<W: Write>(
    builder: &mut tar::Builder<W>,
    workspace: &Path,
    relative: &str,
    excludes: &[String],
) -> Result<(), ArchiveError> {
    if is_excluded(relative, excludes) {
        return Ok(());
    }
    let source = workspace.join(relative);
    builder
        .append_dir(relative, &source)
        .map_err(|error| ArchiveError::new(format!("Could not archive {relative}: {error}")))?;
    let mut entries = fs::read_dir(&source)
        .map_err(|error| ArchiveError::new(format!("Could not read {relative}: {error}")))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| ArchiveError::new(format!("Could not read {relative}: {error}")))?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let child = format!("{relative}/{name}");
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| ArchiveError::new(format!("Could not archive {child}: {error}")))?;
        if metadata.is_dir() {
            append_directory(builder, workspace, &child, excludes)?;
        } else if !is_excluded(&child, excludes) {
            append_entry(builder, &path, &child)?;
        }
    }
    Ok(())
}

fn append_entry<W: Write>(
    builder: &mut tar::Builder<W>,
    source: &Path,
    relative: &str,
) -> Result<(), ArchiveError> {
    builder
        .append_path_with_name(source, relative)
        .map_err(|error| ArchiveError::new(format!("Could not archive {relative}: {error}")))
}

pub(crate) fn is_excluded(relative: &str, excludes: &[String]) -> bool {
    excludes
        .iter()
        .any(|pattern| glob_matches(pattern, relative))
}

fn glob_matches(pattern: &str, text: &str) -> bool {
    let pattern = pattern.as_bytes();
    let text = text.as_bytes();
    let (mut token, mut pos) = (0, 0);
    let mut star = None;
    while pos < text.len() {
        match pattern.get(token) {
            Some(b'*') => {
                token += 1;
                star = Some((token, pos));
            }
            Some(&byte) if byte == b'?' || byte == text[pos] => {
                token += 1;
                pos += 1;
            }
            _ => {
                let Some((resume, consumed)) = star else {
                    return false;
                };
                pos = consumed + 1;
                token = resume;
                star = Some((resume, pos));
            }
        }
    }
    pattern[token..].iter().all(|&byte| byte == b'*')
}

pub(crate) fn extract_tar_zstd(
    reader: &mut dyn Read,
    destination: &Path,
) -> Result<(), ArchiveError> {
    fs::create_dir_all(destination).map_err(|error| {
        ArchiveError::new(format!(
            "Could not create {}: {error}",
            destination.display()
        ))
    })?;
    let decoder = zstd::stream::read::Decoder::new(reader)
        .map_err(|error| ArchiveError::new(format!("Could not start zstd decoder: {error}")))?;
    let mut archive = tar::Archive::new(decoder);
    archive
        .unpack(destination)
        .map_err(|error| ArchiveError::new(format!("tar extract failed: {error}")))
}

pub(crate) fn archive_error_from_io(error: &io::Error) -> Option<ArchiveError> {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<ArchiveError>())
        .cloned()
}

pub(crate) struct ExtractPipeWriter {
    tx: SyncSender<Vec<u8>>,
    buffer: Vec<u8>,
}

impl Write for ExtractPipeWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        self.buffer.extend_from_slice(data);
        if self.buffer.len() >= 64 * 1024 {
            self.send_buffer()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.send_buffer()
    }
}

impl ExtractPipeWriter {
    fn send_buffer(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let chunk = std::mem::take(&mut self.buffer);
        self.tx
            .send(chunk)
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "archive extractor closed"))
    }
}

impl Drop for ExtractPipeWriter {
    fn drop(&mut self) {
        let _ = self.send_buffer();
    }
}

struct VecChannelReader {
    rx: Receiver<Vec<u8>>,
    pending: Vec<u8>,
    offset: usize,
}

impl Read for VecChannelReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        loop {
            if self.offset < self.pending.len() {
                let remaining = &self.pending[self.offset..];
                let count = remaining.len().min(output.len());
                output[..count].copy_from_slice(&remaining[..count]);
                self.offset += count;
                if self.offset == self.pending.len() {
                    self.pending.clear();
                    self.offset = 0;
                }
                return Ok(count);
            }
            match self.rx.recv() {
                Ok(chunk) => {
                    self.pending = chunk;
                    self.offset = 0;
                }
                Err(_) => return Ok(0),
            }
        }
    }
}

pub(crate) fn spawn_tar_zstd_extract(
    destination: &Path,
) -> (ExtractPipeWriter, JoinHandle<Result<(), ArchiveError>>) {
    let (tx, rx) = mpsc::sync_channel(8);
    let destination = destination.to_path_buf();
    let handle = thread::spawn(move || {
        let mut reader = VecChannelReader {
            rx,
            pending: Vec::new(),
            offset: 0,
        };
        extract_tar_zstd(&mut reader, &destination)
    });
    (
        ExtractPipeWriter {
            tx,
            buffer: Vec::new(),
        },
        handle,
    )
}

#[cfg(test)]
pub(crate) fn archive_items_bytes(
    workspace: &Path,
    items: &[String],
    excludes: &[String],
) -> Result<Vec<u8>, ArchiveError> {
    let stream = spawn_tar_zstd(workspace, items, excludes)?;
    let (mut reader, mut completion, cancelled) = stream.into_parts();
    let mut bytes = Vec::new();
    let read_result = reader.read_to_end(&mut bytes);
    drop(reader);
    if read_result.is_err() {
        cancelled.store(true, Ordering::SeqCst);
    }
    let completion = completion.finish();
    match (completion, read_result) {
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => {
            if let Some(archive) = archive_error_from_io(&error) {
                Err(archive)
            } else {
                Err(ArchiveError::new(error.to_string()))
            }
        }
        (Ok(()), Ok(_)) => Ok(bytes),
    }
}

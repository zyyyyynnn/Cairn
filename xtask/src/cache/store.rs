// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::archive::ArchiveError;
#[cfg(test)]
use super::archive::archive_error_from_io;
use std::collections::BTreeMap;
use std::fmt;
#[cfg(test)]
use std::io;
use std::io::{Read, Write};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ObjectHead {
    pub(crate) exists: bool,
    pub(crate) size: u64,
    pub(crate) etag: String,
    pub(crate) last_modified: String,
    pub(crate) meta: BTreeMap<String, String>,
}

impl ObjectHead {
    pub(crate) fn meta_value(&self, key: &str) -> Option<&str> {
        self.meta.get(key).map(String::as_str)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct UploadResult {
    pub(crate) bytes: u64,
    pub(crate) parts: usize,
}

#[derive(Debug)]
pub(crate) enum UploadError {
    Archive(ArchiveError),
    Remote(String),
}

impl UploadError {
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Archive(error) => error.message(),
            Self::Remote(message) => message,
        }
    }
}

impl fmt::Display for UploadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for UploadError {}

impl From<ArchiveError> for UploadError {
    fn from(error: ArchiveError) -> Self {
        Self::Archive(error)
    }
}

#[cfg(test)]
pub(crate) fn upload_error_from_io(error: io::Error) -> UploadError {
    if let Some(archive) = archive_error_from_io(&error) {
        return UploadError::Archive(archive);
    }
    UploadError::Remote(error.to_string())
}

pub(crate) trait ObjectStore: Send + Sync {
    fn head_object(&self, key: &str) -> Result<ObjectHead, String>;

    fn download_to_writer(
        &self,
        key: &str,
        total_size: u64,
        writer: &mut dyn Write,
    ) -> Result<u64, String>;

    fn upload_from_reader(
        &self,
        key: &str,
        reader: &mut dyn Read,
        meta: &BTreeMap<String, String>,
        before_commit: &mut dyn FnMut() -> Result<(), ArchiveError>,
    ) -> Result<UploadResult, UploadError>;
}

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
use std::time::UNIX_EPOCH;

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

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ListedObject {
    pub(crate) key: String,
    pub(crate) size: u64,
    pub(crate) last_modified: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct UploadResult {
    pub(crate) bytes: u64,
    pub(crate) parts: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DeleteFailure {
    pub(crate) key: String,
    pub(crate) code: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct DeleteObjectsResult {
    pub(crate) deleted_keys: Vec<String>,
    pub(crate) failures: Vec<DeleteFailure>,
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

pub(super) fn parse_last_modified_ms(value: &str) -> i64 {
    let value = value.trim();
    if value.is_empty() {
        return 0;
    }
    if let Some(ms) = parse_iso8601_ms(value) {
        return ms;
    }
    httpdate::parse_http_date(value)
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn parse_iso8601_ms(value: &str) -> Option<i64> {
    let (date, rest) = value.split_once('T').or_else(|| value.split_once(' '))?;
    let mut date_parts = date.split('-');
    let year = date_parts.next()?.parse::<i64>().ok()?;
    let month = date_parts.next()?.parse::<i64>().ok()?;
    let day = date_parts.next()?.parse::<i64>().ok()?;
    if date_parts.next().is_some() {
        return None;
    }
    let time = rest.strip_suffix('Z').unwrap_or(rest);
    let time = time
        .split('+')
        .next()
        .unwrap_or(time)
        .split('-')
        .next()
        .unwrap_or(time);
    let mut time_parts = time.split(':');
    let hour = time_parts.next()?.parse::<i64>().ok()?;
    let minute = time_parts.next()?.parse::<i64>().ok()?;
    let seconds_part = time_parts.next()?;
    if time_parts.next().is_some() {
        return None;
    }
    let (second_text, fraction_text) = seconds_part
        .split_once('.')
        .map_or((seconds_part, ""), |(seconds, fraction)| {
            (seconds, fraction)
        });
    let second = second_text.parse::<i64>().ok()?;
    let millis = if fraction_text.is_empty() {
        0i64
    } else {
        let mut padded = fraction_text.chars().take(3).collect::<String>();
        while padded.len() < 3 {
            padded.push('0');
        }
        padded.parse::<i64>().ok()?
    };
    let days = days_from_civil(year, month, day);
    let total_seconds = days
        .checked_mul(86_400)?
        .checked_add(hour.checked_mul(3600)?)?
        .checked_add(minute.checked_mul(60)?)?
        .checked_add(second)?;
    total_seconds.checked_mul(1000)?.checked_add(millis)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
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

    fn delete_object(&self, key: &str) -> Result<(), String>;

    fn delete_objects(&self, keys: &[String]) -> Result<DeleteObjectsResult, String>;

    fn copy_object_in_place(
        &self,
        key: &str,
        meta: &BTreeMap<String, String>,
    ) -> Result<(), String>;

    fn list_objects(&self, prefix: &str) -> Result<Vec<ListedObject>, String>;
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::archive::{ArchiveError, archive_error_from_io};
use super::r2::{R2Client, encode_path, encode_rfc3986};
use super::r2_xml::{escape_xml, extract_xml_tag, parse_delete_objects, parse_list_objects};
use super::store::{
    DeleteFailure, DeleteObjectsResult, ListedObject, ObjectHead, ObjectStore, UploadError,
    UploadResult,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use md5::{Digest as _, Md5};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

const RANGE_CHUNK_SIZE: usize = 16 * 1024 * 1024;
const RANGE_CONCURRENCY: usize = 8;
const PART_SIZE: usize = 32 * 1024 * 1024;
const PART_CONCURRENCY: usize = 4;

struct UploadWorkers {
    task_tx: mpsc::SyncSender<(usize, Vec<u8>)>,
    result_rx: mpsc::Receiver<Result<(usize, String), String>>,
    handles: Vec<thread::JoinHandle<()>>,
}

impl R2Client {
    fn range_get(&self, key: &str, start: u64, end: u64, ranged: bool) -> Result<Vec<u8>, String> {
        let mut headers = BTreeMap::new();
        if ranged {
            headers.insert("range".to_string(), format!("bytes={start}-{end}"));
        }
        let response = self.raw_request("GET", key, &[], &headers, &[], 90_000)?;
        if response.status != 200 && response.status != 206 {
            return Err(format!(
                "R2 GET {key} [{start}-{end}] failed with HTTP {}",
                response.status
            ));
        }
        let expected = (end - start + 1) as usize;
        if response.body.len() != expected {
            return Err(format!(
                "R2 GET {key} [{start}-{end}] length mismatch: got {}, expected {expected}",
                response.body.len()
            ));
        }
        Ok(response.body)
    }

    fn create_multipart(
        &self,
        key: &str,
        meta_headers: &BTreeMap<String, String>,
    ) -> Result<String, String> {
        let mut headers = meta_headers.clone();
        headers.insert("content-type".to_string(), "application/zstd".to_string());
        let response = self.raw_request("POST", key, &[("uploads", "")], &headers, &[], 90_000)?;
        if response.status != 200 {
            return Err(format!(
                "R2 CreateMultipartUpload {key} failed with HTTP {}",
                response.status
            ));
        }
        let text = String::from_utf8_lossy(&response.body);
        extract_xml_tag(&text, "UploadId")
            .ok_or_else(|| format!("R2 CreateMultipartUpload {key} returned no UploadId"))
    }

    fn upload_part(
        &self,
        key: &str,
        upload_id: &str,
        part_number: usize,
        buffer: &[u8],
    ) -> Result<String, String> {
        let part = part_number.to_string();
        let response = self.raw_request(
            "PUT",
            key,
            &[("partNumber", &part), ("uploadId", upload_id)],
            &BTreeMap::new(),
            buffer,
            120_000,
        )?;
        if response.status != 200 {
            return Err(format!(
                "R2 UploadPart {key} #{part_number} failed with HTTP {}",
                response.status
            ));
        }
        response
            .header("etag")
            .map(str::to_string)
            .filter(|etag| !etag.is_empty())
            .ok_or_else(|| format!("R2 UploadPart {key} #{part_number} returned no ETag"))
    }

    fn complete_multipart(
        &self,
        key: &str,
        upload_id: &str,
        parts: &[(usize, String)],
    ) -> Result<(), String> {
        let mut xml = String::from("<CompleteMultipartUpload>");
        for (number, etag) in parts {
            xml.push_str(&format!(
                "<Part><PartNumber>{number}</PartNumber><ETag>{}</ETag></Part>",
                escape_xml(etag)
            ));
        }
        xml.push_str("</CompleteMultipartUpload>");
        let mut headers = BTreeMap::new();
        headers.insert("content-type".to_string(), "application/xml".to_string());
        let response = self.raw_request(
            "POST",
            key,
            &[("uploadId", upload_id)],
            &headers,
            xml.as_bytes(),
            90_000,
        )?;
        if response.status != 200 {
            return Err(format!(
                "R2 CompleteMultipartUpload {key} failed with HTTP {}",
                response.status
            ));
        }
        Ok(())
    }

    fn abort_multipart(&self, key: &str, upload_id: &str) {
        let _ = self.raw_request(
            "DELETE",
            key,
            &[("uploadId", upload_id)],
            &BTreeMap::new(),
            &[],
            20_000,
        );
    }

    fn put_object(
        &self,
        key: &str,
        body: &[u8],
        meta_headers: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        let mut headers = meta_headers.clone();
        headers.insert("content-type".to_string(), "application/zstd".to_string());
        let response = self.raw_request("PUT", key, &[], &headers, body, 120_000)?;
        if response.status != 200 {
            return Err(format!("R2 PUT {key} failed with HTTP {}", response.status));
        }
        Ok(())
    }
}

impl ObjectStore for R2Client {
    fn head_object(&self, key: &str) -> Result<ObjectHead, String> {
        let response = self.raw_request("HEAD", key, &[], &BTreeMap::new(), &[], 20_000)?;
        if response.status == 404 {
            return Ok(ObjectHead::default());
        }
        if response.status != 200 {
            return Err(format!(
                "R2 HEAD {key} failed with HTTP {}",
                response.status
            ));
        }
        let mut meta = BTreeMap::new();
        for (name, value) in &response.headers {
            if let Some(meta_key) = name.strip_prefix("x-amz-meta-") {
                meta.insert(meta_key.to_string(), value.clone());
            }
        }
        Ok(ObjectHead {
            exists: true,
            size: response
                .header("content-length")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0),
            etag: response.header("etag").unwrap_or("").to_string(),
            last_modified: response.header("last-modified").unwrap_or("").to_string(),
            meta,
        })
    }

    fn list_objects(&self, prefix: &str) -> Result<Vec<ListedObject>, String> {
        let mut items = Vec::new();
        let mut continuation_token = String::new();
        loop {
            let mut query = vec![("list-type", "2"), ("max-keys", "1000")];
            if !prefix.is_empty() {
                query.push(("prefix", prefix));
            }
            if !continuation_token.is_empty() {
                query.push(("continuation-token", continuation_token.as_str()));
            }
            let response = self.raw_request("GET", "", &query, &BTreeMap::new(), &[], 30_000)?;
            if response.status != 200 {
                return Err(format!(
                    "R2 ListObjectsV2 failed with HTTP {}",
                    response.status
                ));
            }
            let xml = std::str::from_utf8(&response.body).map_err(|error| error.to_string())?;
            let page = parse_list_objects(xml)?;
            items.extend(page.items);
            let Some(next) = page.next else { break };
            if next == continuation_token {
                return Err("Repeated R2 continuation token".into());
            }
            continuation_token = next;
        }
        Ok(items)
    }

    fn delete_object(&self, key: &str) -> Result<(), String> {
        let response = self.raw_request("DELETE", key, &[], &BTreeMap::new(), &[], 20_000)?;
        if matches!(response.status, 200 | 204 | 404) {
            Ok(())
        } else {
            Err(format!(
                "R2 DELETE {key} failed with HTTP {}",
                response.status
            ))
        }
    }

    fn delete_objects(&self, keys: &[String]) -> Result<DeleteObjectsResult, String> {
        if keys.is_empty() {
            return Ok(DeleteObjectsResult::default());
        }
        let mut xml = String::from("<Delete><Quiet>false</Quiet>");
        for key in keys {
            xml.push_str(&format!("<Object><Key>{}</Key></Object>", escape_xml(key)));
        }
        xml.push_str("</Delete>");
        let body = xml.into_bytes();
        let content_md5 = BASE64.encode(Md5::digest(&body));
        let mut headers = BTreeMap::new();
        headers.insert("content-type".to_string(), "application/xml".to_string());
        headers.insert("content-md5".to_string(), content_md5);
        let response = self.raw_request("POST", "", &[("delete", "")], &headers, &body, 60_000)?;
        if response.status != 200 {
            return Err(format!(
                "R2 DeleteObjects failed with HTTP {}",
                response.status
            ));
        }
        let text = String::from_utf8_lossy(&response.body);
        let (deleted_keys, mut failures) = parse_delete_objects(&text, keys);
        let deleted_set = deleted_keys.iter().cloned().collect::<BTreeSet<_>>();
        let failed_set = failures
            .iter()
            .map(|failure| failure.key.clone())
            .collect::<BTreeSet<_>>();
        for key in keys {
            if !deleted_set.contains(key) && !failed_set.contains(key) {
                failures.push(DeleteFailure {
                    key: key.clone(),
                    code: "MissingFromResponse".to_string(),
                });
            }
        }
        Ok(DeleteObjectsResult {
            deleted_keys,
            failures,
        })
    }

    fn copy_object_in_place(
        &self,
        key: &str,
        meta: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        let mut headers = BTreeMap::new();
        headers.insert(
            "x-amz-copy-source".to_string(),
            format!("/{}/{}", encode_rfc3986(&self.bucket), encode_path(key)),
        );
        headers.insert(
            "x-amz-metadata-directive".to_string(),
            "REPLACE".to_string(),
        );
        headers.insert("content-type".to_string(), "application/zstd".to_string());
        for (name, value) in meta {
            headers.insert(
                format!("x-amz-meta-{}", name.to_ascii_lowercase()),
                value.clone(),
            );
        }
        let response = self.raw_request("PUT", key, &[], &headers, &[], 60_000)?;
        if response.status != 200 {
            return Err(format!(
                "R2 CopyObject {key} failed with HTTP {}",
                response.status
            ));
        }
        Ok(())
    }

    fn download_to_writer(
        &self,
        key: &str,
        total_size: u64,
        writer: &mut dyn Write,
    ) -> Result<u64, String> {
        if total_size == 0 {
            return Ok(0);
        }
        let mut ranges = Vec::new();
        let mut start = 0u64;
        while start < total_size {
            let end = (start + RANGE_CHUNK_SIZE as u64 - 1).min(total_size - 1);
            ranges.push((start, end));
            start = end + 1;
        }
        if ranges.is_empty() {
            return Ok(0);
        }
        let ranged = ranges.len() > 1;
        let concurrency = RANGE_CONCURRENCY.min(ranges.len());
        let next_fetch = Arc::new(AtomicUsize::new(0));
        let aborted = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel::<(usize, Result<Vec<u8>, String>)>(concurrency * 2);
        let mut handles = Vec::new();
        for _ in 0..concurrency {
            let client = self.clone();
            let key = key.to_string();
            let ranges = ranges.clone();
            let next_fetch = Arc::clone(&next_fetch);
            let aborted = Arc::clone(&aborted);
            let tx = tx.clone();
            handles.push(thread::spawn(move || {
                while !aborted.load(Ordering::SeqCst) {
                    let index = next_fetch.fetch_add(1, Ordering::SeqCst);
                    if index >= ranges.len() {
                        break;
                    }
                    let (start, end) = ranges[index];
                    let result = client.range_get(&key, start, end, ranged);
                    if result.is_err() {
                        aborted.store(true, Ordering::SeqCst);
                    }
                    if tx.send((index, result)).is_err() {
                        break;
                    }
                }
            }));
        }
        drop(tx);
        let mut pending: HashMap<usize, Vec<u8>> = HashMap::new();
        let mut next_write = 0usize;
        let mut first_error: Option<String> = None;
        while next_write < ranges.len() {
            let Ok((index, result)) = rx.recv() else {
                break;
            };
            match result {
                Ok(bytes) => {
                    pending.insert(index, bytes);
                }
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                    aborted.store(true, Ordering::SeqCst);
                    break;
                }
            }
            while let Some(bytes) = pending.remove(&next_write) {
                if let Err(error) = writer.write_all(&bytes) {
                    if first_error.is_none() {
                        first_error = Some(error.to_string());
                    }
                    aborted.store(true, Ordering::SeqCst);
                    break;
                }
                next_write += 1;
            }
            if first_error.is_some() {
                break;
            }
        }
        drop(rx);
        for handle in handles {
            let _ = handle.join();
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        if next_write != ranges.len() {
            return Err(format!(
                "R2 GET {key} ended after {} of {} chunks",
                next_write,
                ranges.len()
            ));
        }
        Ok(total_size)
    }

    fn upload_from_reader(
        &self,
        key: &str,
        reader: &mut dyn Read,
        meta: &BTreeMap<String, String>,
        before_commit: &mut dyn FnMut() -> Result<(), ArchiveError>,
    ) -> Result<UploadResult, UploadError> {
        let mut meta_headers = BTreeMap::new();
        for (name, value) in meta {
            meta_headers.insert(
                format!("x-amz-meta-{}", name.to_ascii_lowercase()),
                value.clone(),
            );
        }
        let mut upload_id: Option<String> = None;
        let mut pending = Vec::new();
        let mut total_bytes = 0u64;
        let mut part_number = 0usize;
        let mut workers: Option<UploadWorkers> = None;
        let mut completed = Vec::new();
        let mut failed = Arc::new(AtomicBool::new(false));
        let mut read_error: Option<UploadError> = None;
        let mut buffer = vec![0u8; 256 * 1024];
        loop {
            let count = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) => {
                    if let Some(archive) = archive_error_from_io(&error) {
                        read_error = Some(UploadError::Archive(archive));
                    } else {
                        read_error = Some(UploadError::Remote(error.to_string()));
                    }
                    break;
                }
            };
            pending.extend_from_slice(&buffer[..count]);
            total_bytes += count as u64;
            if pending.len() >= PART_SIZE {
                if upload_id.is_none() {
                    upload_id = Some(
                        self.create_multipart(key, &meta_headers)
                            .map_err(UploadError::Remote)?,
                    );
                    failed = Arc::new(AtomicBool::new(false));
                    let client = self.clone();
                    let key = key.to_string();
                    let id = upload_id.clone().unwrap_or_default();
                    let (task_tx, task_rx) =
                        mpsc::sync_channel::<(usize, Vec<u8>)>(PART_CONCURRENCY);
                    let (result_tx, result_rx) = mpsc::channel();
                    let task_rx = Arc::new(Mutex::new(task_rx));
                    let mut handles = Vec::new();
                    for _ in 0..PART_CONCURRENCY {
                        let client = client.clone();
                        let key = key.clone();
                        let id = id.clone();
                        let result_tx = result_tx.clone();
                        let task_rx = Arc::clone(&task_rx);
                        let failed = Arc::clone(&failed);
                        handles.push(thread::spawn(move || {
                            loop {
                                let task = {
                                    let Ok(receiver) = task_rx.lock() else {
                                        break;
                                    };
                                    receiver.recv()
                                };
                                let Ok((number, bytes)) = task else {
                                    break;
                                };
                                let result = client
                                    .upload_part(&key, &id, number, &bytes)
                                    .map(|etag| (number, etag));
                                if result.is_err() {
                                    failed.store(true, Ordering::SeqCst);
                                }
                                if result_tx.send(result).is_err() {
                                    break;
                                }
                            }
                        }));
                    }
                    workers = Some(UploadWorkers {
                        task_tx,
                        result_rx,
                        handles,
                    });
                }
                if failed.load(Ordering::SeqCst) {
                    read_error = Some(UploadError::Remote("multipart upload failed".to_string()));
                    break;
                }
                let part = pending.drain(..PART_SIZE).collect::<Vec<u8>>();
                part_number += 1;
                if let Some(workers) = &workers
                    && workers.task_tx.send((part_number, part)).is_err()
                {
                    read_error = Some(UploadError::Remote("part uploader stopped".to_string()));
                    break;
                }
            }
        }
        if read_error.is_none() && upload_id.is_none() {
            if let Err(error) = before_commit() {
                return Err(UploadError::Archive(error));
            }
            if total_bytes == 0 {
                return Err(UploadError::Remote(format!(
                    "Refusing to upload empty archive for {key}"
                )));
            }
            self.put_object(key, &pending, &meta_headers)
                .map_err(UploadError::Remote)?;
            return Ok(UploadResult {
                bytes: total_bytes,
                parts: 1,
            });
        }
        let Some(id) = upload_id.clone() else {
            return Err(read_error.unwrap_or_else(|| UploadError::Remote("upload failed".into())));
        };
        if read_error.is_none() && !pending.is_empty() {
            part_number += 1;
            if let Some(workers) = &workers
                && workers.task_tx.send((part_number, pending)).is_err()
            {
                read_error = Some(UploadError::Remote("part uploader stopped".to_string()));
            }
        }
        if let Some(workers) = workers.take() {
            let UploadWorkers {
                task_tx,
                result_rx,
                handles,
            } = workers;
            drop(task_tx);
            for handle in handles {
                let _ = handle.join();
            }
            for result in result_rx {
                match result {
                    Ok(part) => completed.push(part),
                    Err(error) => {
                        if read_error.is_none() {
                            read_error = Some(UploadError::Remote(error));
                        }
                    }
                }
            }
        }
        if let Some(error) = read_error {
            self.abort_multipart(key, &id);
            return Err(error);
        }
        if let Err(error) = before_commit() {
            self.abort_multipart(key, &id);
            return Err(UploadError::Archive(error));
        }
        completed.sort_by_key(|(number, _)| *number);
        if let Err(error) = self.complete_multipart(key, &id, &completed) {
            self.abort_multipart(key, &id);
            return Err(UploadError::Remote(error));
        }
        Ok(UploadResult {
            bytes: total_bytes,
            parts: completed.len(),
        })
    }
}

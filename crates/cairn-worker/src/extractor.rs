// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Text extraction trait and implementations for plain text, Office, and PDF documents.

#![forbid(unsafe_code)]

use crate::detector::decode_bytes_to_string;
use quick_xml::Reader as XmlReader;
use quick_xml::events::Event;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::sync::Arc;
use thiserror::Error;
use zip::{ZipArchive, ZipReadOptions};

const EXTRACTOR_HEADER_OVERHEAD_BYTES: usize = 4 * 1024;
const MAX_EXTRACTOR_INPUT_BYTES: usize = 24 * 1024 * 1024;
const MAX_PLAIN_TEXT_INPUT_BYTES: usize = 64 * 1024 * 1024;
const MAX_ZIP_ENTRIES: usize = 10_000;

fn extractor_input_budget(max_bytes: usize) -> usize {
    if max_bytes == 0 {
        return 0;
    }
    max_bytes
        .saturating_mul(4)
        .saturating_add(EXTRACTOR_HEADER_OVERHEAD_BYTES)
        .min(MAX_EXTRACTOR_INPUT_BYTES)
}

fn truncate_to_char_boundary(text: &mut String, max_bytes: usize) {
    if text.len() <= max_bytes {
        return;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

#[derive(Error, Debug)]
pub enum ExtractError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Zip extraction error: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("PDF parsing error: {0}")]
    Pdf(String),
    #[error("Unsupported file extension: {0}")]
    Unsupported(String),
    #[error("Expansion limit exceeded (potential zip bomb)")]
    ExpansionLimitExceeded,
}

/// Unified trait for extracting plain text from different document types.
pub trait TextExtractor: Send + Sync {
    fn supports(&self, ext: &str) -> bool;
    fn extract(&self, path: &Path, max_bytes: usize) -> Result<String, ExtractError>;
}

/// Opens a file for reading without following a reparse point at the final path component.
///
/// The worker only receives paths the service believes are regular files, but that belief can be
/// stale (a file replaced by a symlink between indexing and extraction). Opening the reparse
/// point itself and then checking the opened handle's attributes closes that gap: the handle that
/// is read is the one whose attributes were checked.
pub fn open_no_follow(path: &Path) -> std::io::Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};

        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

        let mut ancestor = path.parent();
        while let Some(dir) = ancestor {
            if dir.file_name().is_some() {
                let meta = std::fs::symlink_metadata(dir)?;
                if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!(
                            "refusing to traverse a reparse-point directory: {}",
                            dir.display()
                        ),
                    ));
                }
            }
            ancestor = dir.parent();
        }

        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("refusing to read a reparse point: {}", path.display()),
            ));
        }
        crate::validate_opened_path(&file, path)?;
        Ok(file)
    }
    #[cfg(not(windows))]
    {
        File::open(path)
    }
}

/// Extractor for plain text, source code, and structured text formats.
#[derive(Default)]
pub struct PlainTextExtractor;

impl TextExtractor for PlainTextExtractor {
    fn supports(&self, ext: &str) -> bool {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "txt"
                | "md"
                | "markdown"
                | "rs"
                | "py"
                | "js"
                | "ts"
                | "jsx"
                | "tsx"
                | "c"
                | "cpp"
                | "h"
                | "hpp"
                | "cs"
                | "go"
                | "java"
                | "json"
                | "toml"
                | "yaml"
                | "yml"
                | "xml"
                | "html"
                | "css"
                | "csv"
                | "log"
                | "ini"
                | "conf"
                | "bat"
                | "cmd"
                | "ps1"
                | "sh"
        )
    }

    fn extract(&self, path: &Path, max_bytes: usize) -> Result<String, ExtractError> {
        let file = open_no_follow(path)?;
        let max_bytes = max_bytes.min(MAX_PLAIN_TEXT_INPUT_BYTES);
        let mut buffer = Vec::new();
        file.take(max_bytes as u64).read_to_end(&mut buffer)?;
        let mut text = decode_bytes_to_string(&buffer);
        truncate_to_char_boundary(&mut text, max_bytes);
        Ok(text)
    }
}

/// Extractor for Office Open XML files (docx, xlsx, pptx) using streaming XML parsing.
#[derive(Default)]
pub struct OfficeExtractor;

impl TextExtractor for OfficeExtractor {
    fn supports(&self, ext: &str) -> bool {
        matches!(ext.to_ascii_lowercase().as_str(), "docx" | "xlsx" | "pptx")
    }

    fn extract(&self, path: &Path, max_bytes: usize) -> Result<String, ExtractError> {
        let file = open_no_follow(path)?;
        if file.metadata()?.len() > MAX_EXTRACTOR_INPUT_BYTES as u64 {
            return Err(ExtractError::ExpansionLimitExceeded);
        }
        let mut archive = ZipArchive::new(BufReader::new(file))?;
        if archive.len() > MAX_ZIP_ENTRIES {
            return Err(ExtractError::ExpansionLimitExceeded);
        }
        let mut extracted_text = String::new();
        let mut total_uncompressed = 0usize;
        let max_uncompressed_limit = extractor_input_budget(max_bytes);
        let mut xml_bytes = Vec::new();

        for i in 0..archive.len() {
            let mut zip_file = archive
                .by_index_with_options(i, ZipReadOptions::new().enforce_header_consistency(true))?;
            let file_name = match zip_file.name() {
                Ok(n) => n.to_string(),
                Err(_) => continue,
            };

            let is_content_xml = file_name.ends_with(".xml")
                && (file_name.starts_with("word/")
                    || file_name.starts_with("xl/worksheets/")
                    || file_name.starts_with("xl/sharedStrings")
                    || file_name.starts_with("ppt/slides/"));

            if !is_content_xml {
                continue;
            }

            let remaining = max_uncompressed_limit.saturating_sub(total_uncompressed);
            if zip_file.size() > remaining as u64 {
                return Err(ExtractError::ExpansionLimitExceeded);
            }
            xml_bytes.clear();
            (&mut zip_file)
                .take(remaining as u64 + 1)
                .read_to_end(&mut xml_bytes)?;
            total_uncompressed += xml_bytes.len();
            if xml_bytes.len() > remaining {
                return Err(ExtractError::ExpansionLimitExceeded);
            }

            let mut reader = XmlReader::from_reader(xml_bytes.as_slice());

            loop {
                match reader.read_event() {
                    Ok(Event::Text(e)) => {
                        extracted_text.push_str(e.as_ref());
                    }
                    Ok(Event::CData(e)) => {
                        extracted_text.push_str(e.as_ref());
                    }
                    Ok(Event::GeneralRef(e)) => {
                        if let Ok(Some(ch)) = e.resolve_char_ref() {
                            extracted_text.push(ch);
                        } else if let Some(resolved) =
                            quick_xml::escape::resolve_xml_entity(e.as_ref())
                        {
                            extracted_text.push_str(resolved);
                        }
                    }
                    Ok(Event::End(_) | Event::Empty(_)) => {
                        if !extracted_text.is_empty()
                            && !extracted_text.ends_with(char::is_whitespace)
                        {
                            extracted_text.push(' ');
                        }
                    }
                    Ok(Event::Eof) | Err(_) => break,
                    _ => {}
                }
                if extracted_text.len() >= max_bytes {
                    truncate_to_char_boundary(&mut extracted_text, max_bytes);
                    return Ok(extracted_text);
                }
            }
        }

        truncate_to_char_boundary(&mut extracted_text, max_bytes);
        Ok(extracted_text)
    }
}

/// Extractor for PDF files using `lopdf`.
#[derive(Default)]
pub struct PdfExtractor;

impl TextExtractor for PdfExtractor {
    fn supports(&self, ext: &str) -> bool {
        ext.eq_ignore_ascii_case("pdf")
    }

    fn extract(&self, path: &Path, max_bytes: usize) -> Result<String, ExtractError> {
        let file = open_no_follow(path)?;
        let budget = extractor_input_budget(max_bytes);
        let file_len = file.metadata().map(|m| m.len()).ok();
        if let Some(len) = file_len
            && len > budget as u64
        {
            return Err(ExtractError::Pdf(format!(
                "PDF size {len} exceeds read budget {budget}"
            )));
        }

        let cap = file_len.map_or(0, |len| (len as usize).min(budget));
        let mut buffer = Vec::with_capacity(cap);
        file.take(budget as u64 + 1).read_to_end(&mut buffer)?;
        if buffer.len() > budget {
            return Err(ExtractError::Pdf(format!(
                "PDF size {} exceeds read budget {budget}",
                buffer.len()
            )));
        }

        let options = lopdf::LoadOptions::with_max_decompressed_size(budget);
        let doc = lopdf::Document::load_mem_with_options(&buffer, options).map_err(|err| {
            if matches!(
                err,
                lopdf::Error::Decompress(lopdf::DecompressError::MemoryLimitExceeded { .. })
            ) {
                ExtractError::ExpansionLimitExceeded
            } else {
                ExtractError::Pdf(err.to_string())
            }
        })?;

        let mut text = String::new();
        let mut allocated_budget = 0usize;
        let page_count = doc.get_pages().len();
        for (page_index, page_num) in doc.get_pages().into_keys().enumerate() {
            let remaining = budget.saturating_sub(allocated_budget);
            let pages_left = page_count.saturating_sub(page_index).max(1);
            let page_budget = remaining / pages_left;
            if page_budget == 0 {
                return Err(ExtractError::ExpansionLimitExceeded);
            }
            match doc.extract_text_with_limit(&[page_num], page_budget) {
                Ok(content) => {
                    text.push_str(&content);
                    text.push('\n');
                }
                Err(lopdf::Error::Decompress(lopdf::DecompressError::MemoryLimitExceeded {
                    ..
                })) => return Err(ExtractError::ExpansionLimitExceeded),
                Err(_) => {}
            }
            allocated_budget = allocated_budget.saturating_add(page_budget);
            if text.len() >= max_bytes {
                break;
            }
        }

        truncate_to_char_boundary(&mut text, max_bytes);
        Ok(text)
    }
}

/// Multi-format composite text extractor.
#[derive(Default)]
pub struct CompositeExtractor {
    extractors: Vec<Arc<dyn TextExtractor>>,
}

impl CompositeExtractor {
    pub fn new() -> Self {
        Self {
            extractors: vec![
                Arc::new(PlainTextExtractor),
                Arc::new(OfficeExtractor),
                Arc::new(PdfExtractor),
            ],
        }
    }

    pub fn extract_file(&self, path: &Path, max_bytes: usize) -> Result<String, ExtractError> {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");

        for extractor in &self.extractors {
            if extractor.supports(ext) {
                return extractor.extract(path, max_bytes);
            }
        }

        Err(ExtractError::Unsupported(ext.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn is_ci() -> bool {
        std::env::var("CI").is_ok_and(|v| {
            let v = v.trim();
            !v.is_empty() && !v.eq_ignore_ascii_case("false") && v != "0"
        })
    }

    #[cfg(windows)]
    #[test]
    fn plain_files_and_short_paths_are_read_without_following() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("target.txt");
        std::fs::write(&target, "payload").expect("target file");

        let mut file = open_no_follow(&target).expect("regular file opens");
        let mut contents = String::new();
        file.read_to_string(&mut contents).expect("read target");
        assert_eq!(contents, "payload");

        let long_dir = dir.path().join("LongWorkerSubdirectoryName");
        std::fs::create_dir(&long_dir).unwrap();
        let long_file = long_dir.join("LongDocumentName.txt");
        std::fs::write(&long_file, "short-ok").unwrap();
        let short_dir = crate::short_path_for_test(&long_dir);
        let short_with_dot = short_dir.join(".").join("LongDocumentName.txt");
        let mut short_file = open_no_follow(&short_with_dot)
            .expect("8.3 short path and dot segment should resolve to expected long path");
        let mut short_text = String::new();
        short_file.read_to_string(&mut short_text).unwrap();
        assert_eq!(short_text, "short-ok");
    }

    #[cfg(windows)]
    #[test]
    fn open_no_follow_rejects_a_symlink() {
        use std::os::windows::fs::symlink_file;

        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("target.txt");
        std::fs::write(&target, "payload").expect("target file");
        let link = dir.path().join("link.txt");
        if let Err(err) = symlink_file(&target, &link) {
            if is_ci() {
                panic!("symlink creation failed in CI: {err}");
            }
            eprintln!("skipping open_no_follow symlink test: {err}");
            return;
        }

        let err = open_no_follow(&link).expect_err("a symlink must not be opened");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[cfg(windows)]
    #[test]
    fn open_no_follow_rejects_a_junction() {
        let dir = tempfile::tempdir().expect("tempdir");
        let real_dir = dir.path().join("real-dir");
        std::fs::create_dir(&real_dir).unwrap();
        std::fs::write(real_dir.join("inner.txt"), "inside").unwrap();
        let linked_dir = dir.path().join("linked-dir");
        let junction = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&linked_dir)
            .arg(&real_dir)
            .output();
        let junction_ok = junction.as_ref().is_ok_and(|out| out.status.success());
        if !junction_ok {
            if is_ci() {
                let detail = match &junction {
                    Ok(out) => format!(
                        "status {}; stderr: {}",
                        out.status,
                        String::from_utf8_lossy(&out.stderr).trim()
                    ),
                    Err(err) => format!("spawn error: {err}"),
                };
                panic!(
                    "junction creation failed in CI ({detail}); reparse check cannot be skipped"
                );
            }
            eprintln!("skipping open_no_follow junction test");
            return;
        }

        let dir_err = open_no_follow(&linked_dir.join("inner.txt"))
            .expect_err("reparse ancestor junction must be rejected");
        assert_eq!(dir_err.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[cfg(windows)]
    #[test]
    fn plain_text_extraction_reads_a_regular_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("target.txt");
        std::fs::write(&target, "payload").expect("target file");

        let text = PlainTextExtractor
            .extract(&target, 1024)
            .expect("regular file extracts");
        assert_eq!(text, "payload");
    }

    #[cfg(windows)]
    #[test]
    fn plain_text_extraction_refuses_a_symlink() {
        use std::os::windows::fs::symlink_file;

        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("target.txt");
        std::fs::write(&target, "payload").expect("target file");
        let link = dir.path().join("link.txt");
        if let Err(err) = symlink_file(&target, &link) {
            if is_ci() {
                panic!("symlink creation failed in CI: {err}");
            }
            eprintln!("skipping extraction symlink test: {err}");
            return;
        }

        let err = PlainTextExtractor
            .extract(&link, 1024)
            .expect_err("extraction must not follow the link");
        assert!(matches!(err, ExtractError::Io(_)));
    }

    fn write_zip(path: &std::path::Path, entries: &[(&str, &str)]) {
        use std::io::Write as _;

        let file = std::fs::File::create(path).expect("zip file");
        let mut writer = zip::ZipWriter::new(file);
        for (name, body) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .expect("start entry");
            writer.write_all(body.as_bytes()).expect("write entry");
        }
        writer.finish().expect("finish zip");
    }

    #[test]
    fn office_extraction_reads_text_from_content_xml() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("report.docx");
        write_zip(
            &path,
            &[
                (
                    "word/document.xml",
                    "<w:document><w:body><w:p><w:t>quarterly report</w:t><w:t>R&amp;D</w:t><w:t>don&apos;t</w:t><w:t>A&#x2013;B</w:t><w:t><![CDATA[cdata_token]]></w:t></w:p></w:body></w:document>",
                ),
                ("word/media/image1.png", "not xml content"),
            ],
        );

        let text = OfficeExtractor.extract(&path, 4096).expect("extract");
        for expected in ["quarterly report", "R&D", "don't", "A–B", "cdata_token"] {
            assert!(text.contains(expected), "missing {expected:?} in {text:?}");
        }
    }

    #[test]
    fn office_extraction_refuses_an_oversized_archive_before_parsing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("oversized.docx");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .expect("create sparse archive");
        file.set_len(MAX_EXTRACTOR_INPUT_BYTES as u64 + 1)
            .expect("set sparse length");
        drop(file);

        let err = OfficeExtractor
            .extract(&path, 1024)
            .expect_err("an oversized archive must be refused before ZIP parsing");
        assert!(matches!(err, ExtractError::ExpansionLimitExceeded));
    }

    #[test]
    fn office_extraction_refuses_an_entry_beyond_the_expansion_budget() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("bomb.docx");
        let payload = "a".repeat(256 * 1024);
        write_zip(&path, &[("word/document.xml", &payload)]);

        let err = OfficeExtractor
            .extract(&path, 1024)
            .expect_err("an entry larger than the budget must be refused");
        assert!(matches!(err, ExtractError::ExpansionLimitExceeded));
    }

    fn build_minimal_pdf(text: &str) -> Vec<u8> {
        let escaped = text
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        let stream_body = format!("BT /F1 12 Tf 72 720 Td ({escaped}) Tj ET");
        let objects = [
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
            "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n".to_string(),
            format!(
                "4 0 obj\n<< /Length {} >>\nstream\n{stream_body}\nendstream\nendobj\n",
                stream_body.len()
            ),
            "5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_string(),
        ];

        let mut pdf = Vec::from(b"%PDF-1.4\n".as_slice());
        let mut offsets = vec![0usize];
        for obj in &objects {
            offsets.push(pdf.len());
            pdf.extend_from_slice(obj.as_bytes());
        }
        let xref_offset = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for offset in offsets.iter().skip(1) {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        pdf
    }

    #[test]
    fn office_extraction_tightens_budget_and_truncates_utf8_safely() {
        let dir = tempfile::tempdir().expect("tempdir");

        let medium_bomb = dir.path().join("medium_bomb.docx");
        let medium_payload = "x".repeat(16 * 1024);
        write_zip(&medium_bomb, &[("word/document.xml", &medium_payload)]);
        let err = OfficeExtractor
            .extract(&medium_bomb, 2048)
            .expect_err("8x entry must exceed tightened expansion budget");
        assert!(matches!(err, ExtractError::ExpansionLimitExceeded));

        let cjk_doc = dir.path().join("cjk.docx");
        let xml = format!(
            "<w:document><w:body><w:p><w:t>{}</w:t></w:p></w:body></w:document>",
            "中".repeat(400)
        );
        write_zip(&cjk_doc, &[("word/document.xml", &xml)]);
        let text = OfficeExtractor.extract(&cjk_doc, 100).expect("extract cjk");
        assert!(text.len() <= 100, "len was {}", text.len());
        assert!(!text.is_empty());
    }

    #[test]
    fn pdf_extraction_enforces_pre_parse_budget_and_truncates_output() {
        let dir = tempfile::tempdir().expect("tempdir");

        let huge_pdf = dir.path().join("oversized.pdf");
        let mut oversized = Vec::from(b"%PDF-1.4\n".as_slice());
        oversized.resize(32 * 1024, b' ');
        std::fs::write(&huge_pdf, &oversized).expect("write huge pdf");
        let err = PdfExtractor
            .extract(&huge_pdf, 1024)
            .expect_err("oversized PDF must abort before full parse");
        assert!(
            matches!(&err, ExtractError::Pdf(msg) if msg.contains("budget")),
            "unexpected error: {err:?}"
        );

        let valid_pdf = dir.path().join("sample.pdf");
        let body = format!("Cairn PDF test {}", "alpha ".repeat(80));
        std::fs::write(&valid_pdf, build_minimal_pdf(&body)).expect("write valid pdf");
        let extracted = PdfExtractor
            .extract(&valid_pdf, 64)
            .expect("extract valid pdf");
        assert!(extracted.len() <= 64, "len was {}", extracted.len());
        assert!(extracted.contains("Cairn PDF test"), "{extracted:?}");
    }

    #[test]
    fn zip_over_max_entries_is_rejected_before_extraction() {
        let dir = tempfile::tempdir().expect("tempdir");
        let many_entries_zip = dir.path().join("many.docx");
        let file = std::fs::File::create(&many_entries_zip).expect("create zip");
        let mut writer = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        for idx in 0..=MAX_ZIP_ENTRIES {
            writer.start_file(format!("e{idx}"), opts).unwrap();
        }
        writer.finish().unwrap();

        let err = OfficeExtractor
            .extract(&many_entries_zip, 64 * 1024)
            .expect_err("over-limit ZIP entry count must be rejected");
        assert!(matches!(err, ExtractError::ExpansionLimitExceeded));
    }
}

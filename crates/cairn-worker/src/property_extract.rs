// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Pure-Rust extended property parsers.
//!
//! Properties come only from the in-repo parsers. The Windows Shell property system is not
//! queried: its handlers are third-party code and would run inside the elevated worker.

#![forbid(unsafe_code)]

use crate::detector::decode_utf16;
use crate::extractor::{append_xml_text_event, open_no_follow};
use cairn_core::property_store::RecordPropertyData;
use cairn_protocol::status::{
    PropertyExtractFailure, PropertyExtractFailureKind, PropertyExtraction,
};
use quick_xml::Reader;
use quick_xml::events::Event;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const MAX_CONTAINER_READ_BYTES: usize = 8 * 1024 * 1024;
const MAX_HEADER_READ_BYTES: usize = 256 * 1024;
const MAX_XML_ENTRY_BYTES: u64 = 512 * 1024;
const MAX_MP4_BOX_DEPTH: usize = 32;
const MAX_MP4_TRAK_ATOMS: usize = 4096;
const MAX_ZIP_ENTRIES: usize = 10_000;

mod mp4;

#[cfg(test)]
use mp4::Mp4BoxIter;
use mp4::{parse_mp4_file, parse_mp4_moov};

/// Extracts extended properties (`length_ms`, `author`, `tags`, `dimensions`, `framerate_mfps`)
/// from a file on disk using the in-repo parsers.
pub fn extract_file_properties(path: &Path) -> PropertyExtraction {
    let Some(ext) = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
    else {
        return PropertyExtraction::NoProperties;
    };
    if !cairn_core::property_store::PROPERTY_INDEX_EXTENSIONS.contains(&ext.as_str()) {
        return PropertyExtraction::NoProperties;
    }

    match extract_pure_rust_from_path(&ext, path) {
        Ok(Some(data)) if !data.is_empty() => PropertyExtraction::Found { properties: data },
        Ok(_) => PropertyExtraction::NoProperties,
        Err(error) => PropertyExtraction::Failed { error },
    }
}

/// Parses extended properties directly from an in-memory buffer for format `ext`.
pub fn parse_properties_from_bytes(ext: &str, bytes: &[u8]) -> Option<RecordPropertyData> {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    let data = match ext.as_str() {
        "png" => parse_png(bytes),
        "jpg" | "jpeg" => parse_jpeg(bytes),
        "gif" => parse_gif(bytes),
        "bmp" => parse_bmp(bytes),
        "webp" => parse_webp(bytes),
        "wav" => parse_wav(bytes),
        "avi" => parse_avi(bytes),
        "flac" => parse_flac(bytes),
        "mp3" => parse_mp3(bytes, None),
        "mp4" | "m4a" | "mov" | "m4v" | "3gp" => parse_mp4_moov(bytes),
        "pdf" => parse_pdf(bytes),
        "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" => {
            parse_zip_office(std::io::Cursor::new(bytes))
        }
        _ => None,
    }?;
    (!data.is_empty()).then_some(data)
}

fn extract_pure_rust_from_path(
    ext: &str,
    path: &Path,
) -> Result<Option<RecordPropertyData>, PropertyExtractFailure> {
    match ext {
        "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" => {
            parse_zip_office_file(open_no_follow(path).map_err(|err| open_failure(&err))?)
        }
        "mp4" | "m4a" | "mov" | "m4v" | "3gp" => parse_mp4_file(path),
        "mp3" => {
            let mut file = open_no_follow(path).map_err(|err| open_failure(&err))?;
            let file_len = file.metadata().map_err(|err| read_failure(&err))?.len();
            let header = read_capped(&mut file, MAX_HEADER_READ_BYTES)?;
            validate_mp3_header(&header)?;
            Ok(parse_mp3(&header, Some(file_len)))
        }
        "pdf" => {
            let mut file = open_no_follow(path).map_err(|err| open_failure(&err))?;
            let file_len = file.metadata().map_err(|err| read_failure(&err))?.len();
            if file_len > MAX_CONTAINER_READ_BYTES as u64 {
                return Err(corrupt_failure(
                    "corrupt pdf container: file exceeds maximum container size",
                ));
            }
            let bytes = read_capped(&mut file, MAX_CONTAINER_READ_BYTES)?;
            parse_pdf_result(&bytes)
        }
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "wav" | "avi" | "flac" => {
            let mut file = open_no_follow(path).map_err(|err| open_failure(&err))?;
            let bytes = read_capped(&mut file, MAX_HEADER_READ_BYTES)?;
            parse_header_properties(ext, &bytes)
        }
        _ => Ok(None),
    }
}

fn parse_header_properties(
    ext: &str,
    bytes: &[u8],
) -> Result<Option<RecordPropertyData>, PropertyExtractFailure> {
    validate_container_header(ext, bytes)?;
    Ok(parse_properties_from_bytes(ext, bytes))
}

fn validate_container_header(ext: &str, bytes: &[u8]) -> Result<(), PropertyExtractFailure> {
    let valid = match ext {
        "png" => {
            bytes.len() >= 24
                && bytes.get(..8) == Some([137, 80, 78, 71, 13, 10, 26, 10].as_slice())
                && bytes.get(12..16) == Some(b"IHDR".as_slice())
        }
        "jpg" | "jpeg" => bytes.get(..2) == Some([0xFF, 0xD8].as_slice()),
        "gif" => {
            bytes.len() >= 10
                && (bytes.get(..6) == Some(b"GIF87a".as_slice())
                    || bytes.get(..6) == Some(b"GIF89a".as_slice()))
        }
        "bmp" => {
            bytes.len() >= 26
                && bytes.get(..2) == Some(b"BM".as_slice())
                && read_u32_le(bytes, 14).is_some_and(|size| size >= 16)
        }
        "webp" => {
            bytes.len() >= 12
                && bytes.get(..4) == Some(b"RIFF".as_slice())
                && bytes.get(8..12) == Some(b"WEBP".as_slice())
        }
        "wav" => {
            bytes.len() >= 12
                && bytes.get(..4) == Some(b"RIFF".as_slice())
                && bytes.get(8..12) == Some(b"WAVE".as_slice())
        }
        "avi" => {
            bytes.len() >= 12
                && bytes.get(..4) == Some(b"RIFF".as_slice())
                && bytes.get(8..12) == Some(b"AVI ".as_slice())
        }
        "flac" => bytes.get(..4) == Some(b"fLaC".as_slice()),
        _ => true,
    };
    if valid {
        Ok(())
    } else {
        Err(corrupt_failure(format!("corrupt {ext} container")))
    }
}

fn validate_mp3_header(bytes: &[u8]) -> Result<(), PropertyExtractFailure> {
    let has_id3 = bytes.len() >= 10 && bytes.get(..3) == Some(b"ID3".as_slice());
    if has_id3 || find_mp3_frame(bytes).is_some() {
        Ok(())
    } else {
        Err(corrupt_failure(
            "corrupt mp3 container: no ID3 tag or MP3 frame found",
        ))
    }
}

fn read_capped<R: Read>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Vec<u8>, PropertyExtractFailure> {
    let mut buf = Vec::new();
    reader
        .take(max_bytes as u64)
        .read_to_end(&mut buf)
        .map_err(|err| read_failure(&err))?;
    Ok(buf)
}

fn open_failure(error: &std::io::Error) -> PropertyExtractFailure {
    let kind = if error.kind() == std::io::ErrorKind::PermissionDenied {
        PropertyExtractFailureKind::AccessDenied
    } else if error.kind() == std::io::ErrorKind::InvalidInput {
        PropertyExtractFailureKind::UnsafePath
    } else {
        PropertyExtractFailureKind::Io
    };
    PropertyExtractFailure::new(kind, error.to_string())
}

fn read_failure(error: &std::io::Error) -> PropertyExtractFailure {
    let kind = if error.kind() == std::io::ErrorKind::PermissionDenied {
        PropertyExtractFailureKind::AccessDenied
    } else {
        PropertyExtractFailureKind::Io
    };
    PropertyExtractFailure::new(kind, error.to_string())
}

fn corrupt_failure(message: impl Into<String>) -> PropertyExtractFailure {
    PropertyExtractFailure::new(PropertyExtractFailureKind::Io, message)
}

fn clean_opt_text(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn read_u16_be(bytes: &[u8], off: usize) -> Option<u16> {
    let slice = bytes.get(off..off + 2)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let slice = bytes.get(off..off + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_be(bytes: &[u8], off: usize) -> Option<u32> {
    let slice = bytes.get(off..off + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let slice = bytes.get(off..off + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn dims_data(w: u32, h: u32) -> Option<RecordPropertyData> {
    (w > 0 && h > 0).then(|| RecordPropertyData {
        dimensions: Some((w, h)),
        ..Default::default()
    })
}

fn parse_png(bytes: &[u8]) -> Option<RecordPropertyData> {
    const SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if bytes.get(..8)? != SIG || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let w = read_u32_be(bytes, 16)?;
    let h = read_u32_be(bytes, 20)?;
    dims_data(w, h)
}

fn parse_gif(bytes: &[u8]) -> Option<RecordPropertyData> {
    let sig = bytes.get(..6)?;
    if sig != b"GIF87a" && sig != b"GIF89a" {
        return None;
    }
    let w = u32::from(read_u16_le(bytes, 6)?);
    let h = u32::from(read_u16_le(bytes, 8)?);
    dims_data(w, h)
}

fn parse_bmp(bytes: &[u8]) -> Option<RecordPropertyData> {
    if bytes.get(..2)? != b"BM" {
        return None;
    }
    let dib_size = read_u32_le(bytes, 14)?;
    if dib_size < 16 {
        return None;
    }
    let w = read_u32_le(bytes, 18)? as i32;
    let h = (read_u32_le(bytes, 22)? as i32).unsigned_abs();
    (w > 0 && h > 0).then(|| RecordPropertyData {
        dimensions: Some((w as u32, h)),
        ..Default::default()
    })
}

fn parse_jpeg(bytes: &[u8]) -> Option<RecordPropertyData> {
    if bytes.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut pos = 2usize;
    while pos + 3 < bytes.len() {
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if matches!(marker, 0x00 | 0x01 | 0xD0..=0xD8) {
            continue;
        }
        let len = usize::from(read_u16_be(bytes, pos)?);
        if len < 2 || pos + len > bytes.len() {
            break;
        }
        if matches!(marker, 0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
            let h = u32::from(read_u16_be(bytes, pos + 3)?);
            let w = u32::from(read_u16_be(bytes, pos + 5)?);
            return dims_data(w, h);
        }
        pos += len;
    }
    None
}

fn parse_webp(bytes: &[u8]) -> Option<RecordPropertyData> {
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WEBP" {
        return None;
    }
    let chunk = bytes.get(12..16)?;
    match chunk {
        b"VP8X" if bytes.len() >= 30 => {
            let w = 1
                + (u32::from(bytes[24])
                    | (u32::from(bytes[25]) << 8)
                    | (u32::from(bytes[26]) << 16));
            let h = 1
                + (u32::from(bytes[27])
                    | (u32::from(bytes[28]) << 8)
                    | (u32::from(bytes[29]) << 16));
            dims_data(w, h)
        }
        b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2F => {
            let bits = read_u32_le(bytes, 21)?;
            let w = (bits & 0x3FFF) + 1;
            let h = ((bits >> 14) & 0x3FFF) + 1;
            dims_data(w, h)
        }
        b"VP8 "
            if bytes.len() >= 30 && bytes.get(23..26) == Some([0x9D, 0x01, 0x2A].as_slice()) =>
        {
            let w = u32::from(read_u16_le(bytes, 26)? & 0x3FFF);
            let h = u32::from(read_u16_le(bytes, 28)? & 0x3FFF);
            dims_data(w, h)
        }
        _ => None,
    }
}

fn parse_wav(bytes: &[u8]) -> Option<RecordPropertyData> {
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut byte_rate = None;
    let mut data_bytes = None;
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let id = bytes.get(pos..pos + 4)?;
        let size = usize::try_from(read_u32_le(bytes, pos + 4)?).ok()?;
        let body = bytes.get(pos + 8..);
        if id == b"fmt " {
            if let Some(chunk) = body.and_then(|b| b.get(..size.min(b.len()))) {
                byte_rate = read_u32_le(chunk, 8);
            }
        } else if id == b"data" {
            data_bytes = Some(size as u64);
            break;
        }
        let step = 8usize.checked_add(size)?.checked_add(size & 1)?;
        pos = pos.checked_add(step)?;
    }
    let byte_rate = byte_rate?;
    if byte_rate == 0 {
        return None;
    }
    let ms = data_bytes?.saturating_mul(1000) / u64::from(byte_rate);
    (ms > 0).then(|| RecordPropertyData {
        length_ms: Some(ms),
        ..Default::default()
    })
}

fn parse_avi(bytes: &[u8]) -> Option<RecordPropertyData> {
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"AVI " {
        return None;
    }
    let avih_off = bytes.windows(4).position(|w| w == b"avih")?;
    let body = bytes.get(avih_off + 8..)?;
    if body.len() < 40 {
        return None;
    }
    let us_per_frame = read_u32_le(body, 0)?;
    let total_frames = read_u32_le(body, 16)?;
    let width = read_u32_le(body, 32)?;
    let height = read_u32_le(body, 36)?;
    let length_ms = (us_per_frame > 0 && total_frames > 0)
        .then(|| u64::from(us_per_frame).saturating_mul(u64::from(total_frames)) / 1000);
    let framerate_mfps =
        (us_per_frame > 0).then(|| (1_000_000_000u64 / u64::from(us_per_frame)) as u32);
    let dimensions = (width > 0 && height > 0).then_some((width, height));
    let out = RecordPropertyData {
        length_ms,
        dimensions,
        framerate_mfps,
        ..Default::default()
    };
    (!out.is_empty()).then_some(out)
}

fn parse_flac(bytes: &[u8]) -> Option<RecordPropertyData> {
    if bytes.get(..4)? != b"fLaC" {
        return None;
    }
    let mut out = RecordPropertyData::default();
    let mut pos = 4usize;
    while pos + 4 <= bytes.len() {
        let header = bytes[pos];
        let is_last = (header & 0x80) != 0;
        let kind = header & 0x7F;
        let len = (usize::from(bytes[pos + 1]) << 16)
            | (usize::from(bytes[pos + 2]) << 8)
            | usize::from(bytes[pos + 3]);
        pos += 4;
        let body = bytes.get(pos..pos.saturating_add(len).min(bytes.len()))?;
        if kind == 0 && body.len() >= 18 {
            let sample_rate = (u32::from(body[10]) << 12)
                | (u32::from(body[11]) << 4)
                | (u32::from(body[12]) >> 4);
            let total_samples = ((u64::from(body[13] & 0x0F)) << 32)
                | (u64::from(body[14]) << 24)
                | (u64::from(body[15]) << 16)
                | (u64::from(body[16]) << 8)
                | u64::from(body[17]);
            if sample_rate > 0 && total_samples > 0 {
                out.length_ms = Some(total_samples.saturating_mul(1000) / u64::from(sample_rate));
            }
        } else if kind == 4 {
            parse_vorbis_comments(body, &mut out);
        }
        pos = pos.saturating_add(len);
        if is_last {
            break;
        }
    }
    (!out.is_empty()).then_some(out)
}

fn parse_vorbis_comments(body: &[u8], out: &mut RecordPropertyData) {
    let Some(vendor_len) = read_u32_le(body, 0).and_then(|n| usize::try_from(n).ok()) else {
        return;
    };
    let mut pos = 4usize.saturating_add(vendor_len);
    let Some(count) = read_u32_le(body, pos) else {
        return;
    };
    pos += 4;
    let mut tags = Vec::new();
    for _ in 0..count.min(256) {
        let Some(len) = read_u32_le(body, pos).and_then(|n| usize::try_from(n).ok()) else {
            break;
        };
        pos += 4;
        let Some(slice) = body.get(pos..pos.saturating_add(len)) else {
            break;
        };
        pos += len;
        let entry = String::from_utf8_lossy(slice);
        if let Some((k, v)) = entry.split_once('=') {
            let key = k.trim().to_ascii_uppercase();
            if matches!(key.as_str(), "ARTIST" | "AUTHOR" | "ALBUMARTIST") && out.author.is_none() {
                out.author = clean_opt_text(v);
            } else if matches!(key.as_str(), "GENRE" | "TAGS" | "KEYWORDS")
                && let Some(clean) = clean_opt_text(v)
            {
                tags.push(clean);
            }
        }
    }
    if out.tags.is_none() && !tags.is_empty() {
        out.tags = Some(tags.join(", "));
    }
}

fn parse_mp3(bytes: &[u8], file_len: Option<u64>) -> Option<RecordPropertyData> {
    let mut out = RecordPropertyData::default();
    let mut audio_off = 0usize;

    if bytes.get(..3) == Some(b"ID3".as_slice()) && bytes.len() >= 10 {
        let synch_size = ((usize::from(bytes[6] & 0x7F)) << 21)
            | ((usize::from(bytes[7] & 0x7F)) << 14)
            | ((usize::from(bytes[8] & 0x7F)) << 7)
            | usize::from(bytes[9] & 0x7F);
        audio_off = 10 + synch_size;
        let tag_end = audio_off.min(bytes.len());
        let major = bytes[3];
        if major >= 3 {
            parse_id3v2_frames(&bytes[10..tag_end], major, &mut out);
        }
    }

    if let Some(frame_off) = find_mp3_frame(&bytes[audio_off.min(bytes.len())..]) {
        let abs = audio_off.min(bytes.len()) + frame_off;
        if let Some((bitrate_bps, sample_rate, spf)) = parse_mp3_frame_header(&bytes[abs..]) {
            if let Some(xing_frames) = parse_xing_frames(&bytes[abs..]) {
                let ms = u64::from(xing_frames) * u64::from(spf) * 1000 / u64::from(sample_rate);
                if ms > 0 {
                    out.length_ms = Some(ms);
                }
            } else if let Some(total) = file_len {
                let audio_bytes = total.saturating_sub(abs as u64);
                let ms = audio_bytes.saturating_mul(8_000) / u64::from(bitrate_bps.max(1));
                if ms > 0 {
                    out.length_ms = Some(ms);
                }
            }
        }
    }

    (!out.is_empty()).then_some(out)
}

fn parse_id3v2_frames(tag: &[u8], major: u8, out: &mut RecordPropertyData) {
    let mut pos = 0usize;
    let mut tags = Vec::new();
    while pos + 10 <= tag.len() {
        let id = &tag[pos..pos + 4];
        if id == [0, 0, 0, 0] {
            break;
        }
        let size = if major == 4 {
            ((usize::from(tag[pos + 4] & 0x7F)) << 21)
                | ((usize::from(tag[pos + 5] & 0x7F)) << 14)
                | ((usize::from(tag[pos + 6] & 0x7F)) << 7)
                | usize::from(tag[pos + 7] & 0x7F)
        } else {
            read_u32_be(tag, pos + 4).unwrap_or(0) as usize
        };
        pos += 10;
        if size == 0 || pos.saturating_add(size) > tag.len() {
            break;
        }
        let payload = &tag[pos..pos + size];
        pos += size;
        if matches!(id, b"TPE1" | b"TPE2" | b"TCOM") && out.author.is_none() {
            out.author = decode_id3_text(payload);
        } else if matches!(id, b"TCON" | b"TIT1")
            && let Some(text) = decode_id3_text(payload)
        {
            tags.push(text);
        }
    }
    if out.tags.is_none() && !tags.is_empty() {
        out.tags = Some(tags.join(", "));
    }
}

fn decode_id3_text(payload: &[u8]) -> Option<String> {
    let (&enc, raw) = payload.split_first()?;
    let decoded = match enc {
        0 => raw.iter().map(|&byte| char::from(byte)).collect::<String>(),
        3 => String::from_utf8_lossy(raw).into_owned(),
        1 => {
            let (le, data) = if raw.starts_with(&[0xFF, 0xFE]) {
                (true, &raw[2..])
            } else if raw.starts_with(&[0xFE, 0xFF]) {
                (false, &raw[2..])
            } else {
                (true, raw)
            };
            decode_utf16(data, le)
        }
        2 => decode_utf16(raw, false),
        _ => return None,
    };
    clean_opt_text(decoded.trim_matches('\0'))
}

fn find_mp3_frame(bytes: &[u8]) -> Option<usize> {
    bytes
        .windows(2)
        .position(|w| w[0] == 0xFF && (w[1] & 0xE0) == 0xE0)
}

fn parse_mp3_frame_header(bytes: &[u8]) -> Option<(u32, u32, u32)> {
    if bytes.len() < 4 {
        return None;
    }
    let version = (bytes[1] >> 3) & 0x03;
    let layer = (bytes[1] >> 1) & 0x03;
    let bitrate_idx = usize::from((bytes[2] >> 4) & 0x0F);
    let sr_idx = usize::from((bytes[2] >> 2) & 0x03);
    if version == 1 || layer != 1 || bitrate_idx == 0 || bitrate_idx == 15 || sr_idx == 3 {
        return None;
    }
    const SR_V1: [u32; 3] = [44_100, 48_000, 32_000];
    const BR_V1_L3: [u32; 15] = [
        0, 32_000, 40_000, 48_000, 56_000, 64_000, 80_000, 96_000, 112_000, 128_000, 160_000,
        192_000, 224_000, 256_000, 320_000,
    ];
    const BR_V2_L3: [u32; 15] = [
        0, 8_000, 16_000, 24_000, 32_000, 40_000, 48_000, 56_000, 64_000, 80_000, 96_000, 112_000,
        128_000, 144_000, 160_000,
    ];
    let (sample_rate, spf, bitrate) = if version == 3 {
        (SR_V1[sr_idx], 1152, BR_V1_L3[bitrate_idx])
    } else if version == 2 {
        (SR_V1[sr_idx] / 2, 576, BR_V2_L3[bitrate_idx])
    } else {
        (SR_V1[sr_idx] / 4, 576, BR_V2_L3[bitrate_idx])
    };
    Some((bitrate, sample_rate, spf))
}

fn parse_xing_frames(frame: &[u8]) -> Option<u32> {
    let pos = frame
        .windows(4)
        .position(|w| w == b"Xing" || w == b"Info")?;
    let flags = read_u32_be(frame, pos + 4)?;
    (flags & 0x01 != 0)
        .then(|| read_u32_be(frame, pos + 8))
        .flatten()
}

fn parse_zip_office_file<R: Read + Seek>(
    mut reader: R,
) -> Result<Option<RecordPropertyData>, PropertyExtractFailure> {
    let file_len = reader
        .seek(SeekFrom::End(0))
        .map_err(|err| read_failure(&err))?;
    if file_len > MAX_CONTAINER_READ_BYTES as u64 {
        return Err(corrupt_failure(
            "corrupt office zip container: file exceeds maximum container size",
        ));
    }
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|err| read_failure(&err))?;
    let bytes = read_capped(&mut reader, MAX_CONTAINER_READ_BYTES)?;
    parse_zip_office_archive(std::io::Cursor::new(bytes))
}

fn parse_zip_office<R: Read + Seek>(mut reader: R) -> Option<RecordPropertyData> {
    let file_len = reader.seek(SeekFrom::End(0)).ok()?;
    if file_len > MAX_CONTAINER_READ_BYTES as u64 {
        return None;
    }
    reader.seek(SeekFrom::Start(0)).ok()?;
    parse_zip_office_archive(reader).ok().flatten()
}

fn parse_zip_office_archive<R: Read + Seek>(
    reader: R,
) -> Result<Option<RecordPropertyData>, PropertyExtractFailure> {
    let mut archive = zip::ZipArchive::new(reader)
        .map_err(|err| corrupt_failure(format!("corrupt office zip container: {err}")))?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(corrupt_failure(
            "corrupt office zip container: entry count exceeds limit",
        ));
    }
    let read_options = zip::read::ZipReadOptions::new().enforce_header_consistency(true);
    let mut xml_bytes = Vec::new();
    let mut structural_error: Option<PropertyExtractFailure> = None;
    for entry_name in ["docProps/core.xml", "meta.xml"] {
        let entry = match archive.by_name_with_options(entry_name, read_options.clone()) {
            Ok(entry) => entry,
            Err(zip::result::ZipError::FileNotFound) => continue,
            Err(err) => {
                if structural_error.is_none() {
                    structural_error = Some(corrupt_failure(format!(
                        "corrupt office zip container entry {entry_name}: {err}"
                    )));
                }
                continue;
            }
        };
        if entry.size() > MAX_XML_ENTRY_BYTES {
            continue;
        }
        xml_bytes.clear();
        if let Err(err) = entry
            .take(MAX_XML_ENTRY_BYTES + 1)
            .read_to_end(&mut xml_bytes)
        {
            if structural_error.is_none() {
                structural_error = Some(corrupt_failure(format!(
                    "corrupt office zip container entry {entry_name}: {err}"
                )));
            }
            continue;
        }
        if xml_bytes.len() > MAX_XML_ENTRY_BYTES as usize {
            continue;
        }
        let Ok(xml) = std::str::from_utf8(&xml_bytes) else {
            if structural_error.is_none() {
                structural_error = Some(corrupt_failure(format!(
                    "corrupt office zip container entry {entry_name}: invalid UTF-8 XML"
                )));
            }
            continue;
        };
        let data = parse_core_properties_xml(xml);
        if !data.is_empty() {
            return Ok(Some(data));
        }
    }
    match structural_error {
        Some(error) => Err(error),
        None => Ok(None),
    }
}

fn parse_core_properties_xml(xml: &str) -> RecordPropertyData {
    let mut reader = Reader::from_str(xml);
    let mut current: Option<&'static str> = None;
    let mut pending = String::new();
    let mut has_pending_text = false;
    let mut creator = None;
    let mut keywords = None;
    let mut subject = None;

    let mut commit_field = |field: &str, raw: &str| {
        if let Some(clean) = clean_opt_text(raw) {
            match field {
                "creator" if creator.is_none() => creator = Some(clean),
                "keywords" => keywords = Some(clean),
                "subject" if subject.is_none() => subject = Some(clean),
                _ => {}
            }
        }
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(tag)) => {
                pending.clear();
                has_pending_text = false;
                current = match tag.name().as_ref() {
                    "dc:creator" | "meta:initial-creator" => Some("creator"),
                    "cp:keywords" | "meta:keyword" => Some("keywords"),
                    "dc:subject" => Some("subject"),
                    _ => None,
                };
            }
            Ok(Event::End(_)) => {
                if has_pending_text && let Some(field) = current.take() {
                    commit_field(field, &pending);
                } else {
                    current.take();
                }
                pending.clear();
                has_pending_text = false;
            }
            Ok(Event::Eof) | Err(_) => break,
            Ok(event) => {
                if current.is_some() && append_xml_text_event(&mut pending, &event) {
                    has_pending_text = true;
                }
            }
        }
    }

    RecordPropertyData {
        author: creator,
        tags: keywords.or(subject),
        ..Default::default()
    }
}

fn parse_pdf(bytes: &[u8]) -> Option<RecordPropertyData> {
    parse_pdf_result(bytes).ok().flatten()
}

fn parse_pdf_result(bytes: &[u8]) -> Result<Option<RecordPropertyData>, PropertyExtractFailure> {
    let options = lopdf::LoadOptions::with_max_decompressed_size(MAX_CONTAINER_READ_BYTES);
    let doc = lopdf::Document::load_mem_with_options(bytes, options)
        .map_err(|err| corrupt_failure(format!("corrupt pdf container: {err}")))?;
    let Some(info_obj) = doc.trailer.get(b"Info").ok() else {
        return Ok(None);
    };
    let dict = match info_obj {
        lopdf::Object::Reference(id) => match doc.get_dictionary(*id) {
            Ok(dict) => dict,
            Err(_) => return Ok(None),
        },
        lopdf::Object::Dictionary(d) => d,
        _ => return Ok(None),
    };

    let author = read_pdf_text(dict, b"Author");
    let tags = read_pdf_text(dict, b"Keywords").or_else(|| read_pdf_text(dict, b"Subject"));
    let data = RecordPropertyData {
        author,
        tags,
        ..Default::default()
    };
    Ok((!data.is_empty()).then_some(data))
}

fn read_pdf_text(dict: &lopdf::Dictionary, key: &[u8]) -> Option<String> {
    let Ok(lopdf::Object::String(bytes, _)) = dict.get(key) else {
        return None;
    };
    let text = if bytes.starts_with(&[0xFE, 0xFF]) {
        std::borrow::Cow::Owned(decode_utf16(&bytes[2..], false))
    } else {
        String::from_utf8_lossy(bytes)
    };
    clean_opt_text(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    // See docs/engineering/testing.md#二进制夹具偏移

    fn build_office_zip(
        entry_name: &str,
        payload: &[u8],
        method: zip::CompressionMethod,
    ) -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = zip::write::SimpleFileOptions::default().compression_method(method);
            writer.start_file(entry_name, options).expect("start entry");
            writer.write_all(payload).expect("write entry");
            writer.finish().expect("finish zip");
        }
        cursor.into_inner()
    }

    #[test]
    fn oversized_office_container_is_rejected_before_zip_parsing() {
        let bytes = vec![0u8; MAX_CONTAINER_READ_BYTES + 1];
        assert_eq!(parse_properties_from_bytes("docx", &bytes), None);
    }

    #[test]
    fn rejects_oversized_office_xml_entry_without_truncating() {
        let padding = "x".repeat(MAX_XML_ENTRY_BYTES as usize + 1024);
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:creator>Alice</dc:creator>
  <dc:description>{padding}</dc:description>
</cp:coreProperties>"#
        );
        let mut zip_bytes = build_office_zip(
            "docProps/core.xml",
            xml.as_bytes(),
            zip::CompressionMethod::Deflated,
        );
        assert_eq!(parse_properties_from_bytes("docx", &zip_bytes), None);

        let expected_size = (xml.len() as u32).to_le_bytes();
        let spoofed_size = 128u32.to_le_bytes();
        let lfh = zip_bytes
            .windows(4)
            .position(|w| w == [0x50, 0x4B, 0x03, 0x04])
            .expect("local file header");
        let cdh = zip_bytes
            .windows(4)
            .position(|w| w == [0x50, 0x4B, 0x01, 0x02])
            .expect("central directory header");
        assert_eq!(&zip_bytes[lfh + 22..lfh + 26], &expected_size);
        assert_eq!(&zip_bytes[cdh + 24..cdh + 28], &expected_size);
        zip_bytes[lfh + 22..lfh + 26].copy_from_slice(&spoofed_size);
        zip_bytes[cdh + 24..cdh + 28].copy_from_slice(&spoofed_size);

        assert_eq!(parse_properties_from_bytes("docx", &zip_bytes), None);
    }

    #[test]
    fn rejects_office_zip_with_inconsistent_local_header() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:creator>Alice</dc:creator>
</cp:coreProperties>"#;
        let mut zip_bytes = build_office_zip(
            "docProps/core.xml",
            xml.as_bytes(),
            zip::CompressionMethod::Stored,
        );
        assert_eq!(
            parse_properties_from_bytes("docx", &zip_bytes)
                .and_then(|p| p.author)
                .as_deref(),
            Some("Alice")
        );

        let local_name_offset = zip_bytes
            .windows(b"docProps/core.xml".len())
            .position(|window| window == b"docProps/core.xml")
            .expect("local header filename");
        zip_bytes[local_name_offset..local_name_offset + b"docProps/core.xml".len()]
            .copy_from_slice(b"docProps/fake.xml");

        assert_eq!(parse_properties_from_bytes("docx", &zip_bytes), None);
    }

    #[test]
    fn pdf_text_and_xml_unescape_preserve_decoded_values() {
        let mut dict = lopdf::Dictionary::new();
        dict.set("Author", lopdf::Object::string_literal("Alice"));
        let mut utf16 = vec![0xFE, 0xFF];
        for unit in "Bob".encode_utf16() {
            utf16.extend_from_slice(&unit.to_be_bytes());
        }
        dict.set("Subject", lopdf::Object::string_literal(utf16));
        assert_eq!(read_pdf_text(&dict, b"Author").as_deref(), Some("Alice"));
        assert_eq!(read_pdf_text(&dict, b"Subject").as_deref(), Some("Bob"));

        let parsed = parse_core_properties_xml(
            r#"<cp:coreProperties><dc:creator>A &amp; B</dc:creator><cp:keywords>one, two</cp:keywords></cp:coreProperties>"#,
        );
        assert_eq!(parsed.author.as_deref(), Some("A & B"));
        assert_eq!(parsed.tags.as_deref(), Some("one, two"));

        let cdata = parse_core_properties_xml(
            r#"<cp:coreProperties><dc:creator><![CDATA[Carol & Dave]]></dc:creator><cp:keywords><![CDATA[rust, xml]]></cp:keywords></cp:coreProperties>"#,
        );
        assert_eq!(cdata.author.as_deref(), Some("Carol & Dave"));
        assert_eq!(cdata.tags.as_deref(), Some("rust, xml"));

        let unclosed = parse_core_properties_xml(
            r#"<cp:coreProperties><dc:creator>Alice</dc:creator><cp:keywords>truncated"#,
        );
        assert_eq!(unclosed.author.as_deref(), Some("Alice"));
        assert_eq!(unclosed.tags, None);
    }

    #[test]
    fn deeply_nested_and_oversized_mp4_boxes_terminate_cleanly() {
        let mut inner = Vec::new();
        inner.extend_from_slice(&28u32.to_be_bytes());
        inner.extend_from_slice(b"mvhd");
        inner.extend_from_slice(&[0u8; 12]);
        inner.extend_from_slice(&1000u32.to_be_bytes());
        inner.extend_from_slice(&5000u32.to_be_bytes());

        let mut nested = inner;
        for _ in 0..40 {
            let total = u32::try_from(8 + nested.len()).unwrap();
            let mut wrap = Vec::with_capacity(8 + nested.len());
            wrap.extend_from_slice(&total.to_be_bytes());
            wrap.extend_from_slice(b"udta");
            wrap.extend_from_slice(&nested);
            nested = wrap;
        }
        assert_eq!(parse_mp4_moov(&nested), None);

        let mut overflow = Vec::new();
        overflow.extend_from_slice(&1u32.to_be_bytes());
        overflow.extend_from_slice(b"udta");
        overflow.extend_from_slice(&u64::MAX.to_be_bytes());
        assert_eq!(parse_mp4_moov(&overflow), None);
    }

    fn is_ci() -> bool {
        std::env::var("CI").is_ok_and(|value| {
            let value = value.trim();
            !value.is_empty() && !value.eq_ignore_ascii_case("false") && value != "0"
        })
    }

    fn write_valid_png(path: &Path) {
        let mut bytes = Vec::from([137, 80, 78, 71, 13, 10, 26, 10].as_slice());
        bytes.extend_from_slice(&13u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&32u32.to_be_bytes());
        bytes.extend_from_slice(&32u32.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
        bytes.extend_from_slice(&0u32.to_be_bytes());
        std::fs::write(path, bytes).expect("write png fixture");
    }

    #[test]
    fn corrupt_files_report_failure_and_propertyless_files_report_no_properties() {
        let temp = tempfile::tempdir().unwrap();

        let corrupt = temp.path().join("corrupt.png");
        std::fs::write(&corrupt, b"not a png").unwrap();
        match extract_file_properties(&corrupt) {
            PropertyExtraction::Failed { error: failure } => {
                assert_eq!(failure.kind, PropertyExtractFailureKind::Io);
                assert!(failure.message.contains("corrupt"), "{}", failure.message);
            }
            other => panic!("a corrupt container must be an explicit failure, got {other:?}"),
        }

        for (name, bytes) in [
            ("corrupt.docx", b"not a zip" as &[u8]),
            ("corrupt.pdf", b"not a pdf"),
            ("corrupt.mp4", b"not an mp4 container"),
        ] {
            let path = temp.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            match extract_file_properties(&path) {
                PropertyExtraction::Failed { error: failure } => {
                    assert_eq!(failure.kind, PropertyExtractFailureKind::Io, "{name}");
                }
                other => panic!("corrupt {name} must be an explicit failure, got {other:?}"),
            }
        }

        let mut empty_bmp = vec![0u8; 26];
        empty_bmp[..2].copy_from_slice(b"BM");
        empty_bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        let propertyless = temp.path().join("empty.bmp");
        std::fs::write(&propertyless, &empty_bmp).unwrap();
        assert_eq!(
            extract_file_properties(&propertyless),
            PropertyExtraction::NoProperties
        );

        let ineligible = temp.path().join("notes.txt");
        std::fs::write(&ineligible, b"plain text").unwrap();
        assert_eq!(
            extract_file_properties(&ineligible),
            PropertyExtraction::NoProperties
        );
    }

    #[test]
    fn decode_id3_text_decodes_encoding_zero_as_latin1() {
        let payload = [0u8, b'C', b'a', b'f', 0xE9, 0xFF];
        assert_eq!(
            decode_id3_text(&payload).as_deref(),
            Some("Caf\u{e9}\u{ff}")
        );
    }

    #[test]
    fn decode_id3_text_decodes_utf16_encodings() {
        let be_bom = [1u8, 0xFE, 0xFF, 0x00, b'A', 0x00, 0xE9];
        assert_eq!(decode_id3_text(&be_bom).as_deref(), Some("A\u{e9}"));

        let le_bom = [1u8, 0xFF, 0xFE, b'A', 0x00, 0xE9, 0x00];
        assert_eq!(decode_id3_text(&le_bom).as_deref(), Some("A\u{e9}"));

        let no_bom_defaults_to_le = [1u8, b'A', 0x00, 0xE9, 0x00];
        assert_eq!(
            decode_id3_text(&no_bom_defaults_to_le).as_deref(),
            Some("A\u{e9}")
        );

        let be_without_bom = [2u8, 0x00, b'A', 0x00, 0xE9];
        assert_eq!(decode_id3_text(&be_without_bom).as_deref(), Some("A\u{e9}"));
    }

    #[test]
    fn mp4_box_iter_supports_zero_and_extended_sizes() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&1u32.to_be_bytes());
        bytes.extend_from_slice(b"free");
        bytes.extend_from_slice(&20u64.to_be_bytes());
        bytes.extend_from_slice(&[1, 2, 3, 4]);
        bytes.extend_from_slice(&0u32.to_be_bytes());
        bytes.extend_from_slice(b"mvhd");
        bytes.extend_from_slice(&[5, 6, 7, 8]);
        let boxes: Vec<([u8; 4], Vec<u8>)> = Mp4BoxIter::new(&bytes)
            .map(|bx| {
                let mut kind = [0u8; 4];
                kind.copy_from_slice(bx.kind);
                (kind, bx.body.to_vec())
            })
            .collect();
        assert_eq!(
            boxes,
            [(*b"free", vec![1, 2, 3, 4]), (*b"mvhd", vec![5, 6, 7, 8])]
        );
        let mut oversized = Vec::new();
        oversized.extend_from_slice(&1u32.to_be_bytes());
        oversized.extend_from_slice(b"moov");
        oversized.extend_from_slice(&u64::MAX.to_be_bytes());
        let mut iter = Mp4BoxIter::new(&oversized);
        let truncated = iter.next().expect("oversized box yields truncated entry");
        assert!(truncated.truncated);
        assert!(truncated.body.is_empty());
        assert!(iter.next().is_none());
        let mut tiny = Vec::new();
        tiny.extend_from_slice(&4u32.to_be_bytes());
        tiny.extend_from_slice(b"free");
        assert_eq!(Mp4BoxIter::new(&tiny).count(), 0);
    }

    #[test]
    fn office_read_failures_are_not_reported_as_propertyless_files() {
        struct FailingReader {
            position: u64,
        }

        impl Read for FailingReader {
            fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("device failure"))
            }
        }

        impl Seek for FailingReader {
            fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
                self.position = match position {
                    SeekFrom::Start(value) => value,
                    SeekFrom::End(value) => value.max(0) as u64,
                    SeekFrom::Current(value) => self.position.saturating_add_signed(value),
                };
                Ok(self.position)
            }
        }

        match parse_zip_office_file(FailingReader { position: 0 }) {
            Err(failure) => assert_eq!(failure.kind, PropertyExtractFailureKind::Io),
            Ok(other) => panic!("an Office read failure must not become {other:?}"),
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_locked_file_reports_a_failure_instead_of_no_properties() {
        use std::os::windows::fs::OpenOptionsExt;

        let temp = tempfile::tempdir().unwrap();
        let locked = temp.path().join("locked.png");
        write_valid_png(&locked);
        let _held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&locked)
            .expect("hold the fixture without sharing");

        match extract_file_properties(&locked) {
            PropertyExtraction::Failed { error: failure } => {
                assert_eq!(failure.kind, PropertyExtractFailureKind::Io);
                assert!(
                    failure.message.contains("os error 32"),
                    "sharing violation expected: {}",
                    failure.message
                );
            }
            other => panic!("a locked file must be a failure, got {other:?}"),
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_reparse_point_reports_an_unsafe_path_failure() {
        use std::os::windows::fs::symlink_file;

        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("target.png");
        write_valid_png(&target);
        let link = temp.path().join("link.png");
        if let Err(error) = symlink_file(&target, &link) {
            if is_ci() {
                panic!("symlink creation failed in CI: {error}");
            }
            eprintln!("skipping property reparse-point test: {error}");
            return;
        }

        match extract_file_properties(&link) {
            PropertyExtraction::Failed { error: failure } => {
                assert_eq!(failure.kind, PropertyExtractFailureKind::UnsafePath);
            }
            other => panic!("a reparse point must be a failure, got {other:?}"),
        }
    }
}

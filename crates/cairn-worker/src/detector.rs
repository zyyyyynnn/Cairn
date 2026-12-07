// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Encoding detection supporting UTF-8, UTF-16, GBK, and legacy Windows encodings.

#![forbid(unsafe_code)]

use chardetng::EncodingDetector;

pub(crate) fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| {
            if little_endian {
                u16::from_le_bytes(pair)
            } else {
                u16::from_be_bytes(pair)
            }
        })
        .collect();
    String::from_utf16_lossy(&units)
}

pub(crate) fn decode_bytes_to_string(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }

    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).to_string();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return decode_utf16(&bytes[2..], true);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return decode_utf16(&bytes[2..], false);
    }

    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }

    let mut detector = EncodingDetector::new(chardetng::Iso2022JpDetection::Allow);
    detector.feed(bytes, true);
    let encoding = detector.guess(None, chardetng::Utf8Detection::Allow);

    let (cow, _encoding_used, _had_errors) = encoding.decode(bytes);
    cow.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_utf8_and_bom_decoding() {
        let utf8_text = "你好，世界！";
        assert_eq!(decode_bytes_to_string(utf8_text.as_bytes()), utf8_text);

        let mut bom_bytes = vec![0xEF, 0xBB, 0xBF];
        bom_bytes.extend_from_slice(utf8_text.as_bytes());
        assert_eq!(decode_bytes_to_string(&bom_bytes), utf8_text);
    }

    #[test]
    fn test_decode_utf16_byte_orders() {
        let mut le = Vec::new();
        for unit in "A\u{4e2d}".encode_utf16() {
            le.extend_from_slice(&unit.to_le_bytes());
        }
        le.push(0xFF);
        assert_eq!(decode_utf16(&le, true), "A\u{4e2d}");

        let mut be = Vec::new();
        for unit in "A\u{4e2d}".encode_utf16() {
            be.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(decode_utf16(&be, false), "A\u{4e2d}");
    }

    #[test]
    fn test_gbk_decoding() {
        let (gbk_bytes, _, _) = encoding_rs::GBK.encode("中文测试文档");
        let decoded = decode_bytes_to_string(&gbk_bytes);
        assert_eq!(decoded, "中文测试文档");
    }
}

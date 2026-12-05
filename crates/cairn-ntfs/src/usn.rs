// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! USN (Update Sequence Number) Change Journal monitoring and event parser.

use cairn_core::flags_from_win32_attributes;
use thiserror::Error;

pub use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
};
pub use windows::Win32::System::Ioctl::{
    FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL, READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0,
    USN_REASON_BASIC_INFO_CHANGE, USN_REASON_CLOSE, USN_REASON_DATA_EXTEND,
    USN_REASON_DATA_OVERWRITE, USN_REASON_DATA_TRUNCATION, USN_REASON_FILE_CREATE,
    USN_REASON_FILE_DELETE, USN_REASON_RENAME_NEW_NAME, USN_REASON_RENAME_OLD_NAME, USN_RECORD_V2,
};

const RECORD_FILE_REFERENCE: usize = std::mem::offset_of!(USN_RECORD_V2, FileReferenceNumber);
const RECORD_PARENT_REFERENCE: usize =
    std::mem::offset_of!(USN_RECORD_V2, ParentFileReferenceNumber);
const RECORD_TIMESTAMP: usize = std::mem::offset_of!(USN_RECORD_V2, TimeStamp);
const RECORD_REASON: usize = std::mem::offset_of!(USN_RECORD_V2, Reason);
const RECORD_ATTRIBUTES: usize = std::mem::offset_of!(USN_RECORD_V2, FileAttributes);
const RECORD_NAME_LENGTH: usize = std::mem::offset_of!(USN_RECORD_V2, FileNameLength);
const RECORD_NAME_OFFSET: usize = std::mem::offset_of!(USN_RECORD_V2, FileNameOffset);
const RECORD_V2_FIXED_LEN: usize = std::mem::offset_of!(USN_RECORD_V2, FileName);

/// Translates the Win32 attributes carried by a USN record into `FileRecord` flag bits.
pub fn file_record_flags(attributes: u32) -> u16 {
    flags_from_win32_attributes(attributes)
}

#[derive(Error, Debug)]
pub enum UsnError {
    #[error("USN Journal query failed: Win32 error {0:#x}")]
    QueryFailed(u32),
    #[error("USN Journal read failed: Win32 error {0:#x}")]
    ReadFailed(u32),
    #[error("Buffer too small: {0} bytes")]
    BufferTooSmall(usize),
    #[error("Unsupported USN record version: {0}")]
    UnsupportedRecordVersion(u16),
    #[error("Malformed USN record at byte offset {0}")]
    MalformedRecord(usize),
}

/// Decodes a `FSCTL_QUERY_USN_JOURNAL` output buffer into its generated layout.
pub fn parse_journal_data(buf: &[u8]) -> Result<USN_JOURNAL_DATA_V0, UsnError> {
    if buf.len() < size_of::<USN_JOURNAL_DATA_V0>() {
        return Err(UsnError::BufferTooSmall(buf.len()));
    }
    // SAFETY: `USN_JOURNAL_DATA_V0` is a `repr(C)` plain-integer struct without pointers, and
    // `buf` covers its full size, so an unaligned read of the buffer is valid. The generated
    // layout is the little-endian Win32 ABI, which is the only ABI this reader runs on.
    Ok(unsafe { std::ptr::read_unaligned(buf.as_ptr().cast::<USN_JOURNAL_DATA_V0>()) })
}

/// High-level parsed event emitted from a USN journal record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsnChange {
    Created {
        frn: u64,
        parent_frn: u64,
        name: String,
        is_dir: bool,
        attributes: u32,
        ts: i64,
    },
    Deleted {
        frn: u64,
    },
    Renamed {
        frn: u64,
        parent_frn: u64,
        name: String,
        is_dir: bool,
        is_new_name: bool,
    },
    BasicInfoChanged {
        frn: u64,
        ts: i64,
        attributes: u32,
    },
    DataChanged {
        frn: u64,
    },
}

/// Parses raw USN records from `FSCTL_READ_USN_JOURNAL` output buffer.
///
/// Returns `(next_usn_to_query, list_of_parsed_changes)`.
pub fn parse_usn_records(buf: &[u8]) -> Result<(i64, Vec<UsnChange>), UsnError> {
    if buf.len() < 8 {
        return Err(UsnError::MalformedRecord(0));
    }

    let next_usn = i64::from_le_bytes(buf[0..8].try_into().unwrap());
    let mut changes = Vec::new();
    let mut utf16_scratch: Vec<u16> = Vec::with_capacity(256);
    let mut cursor: usize = 8;

    while cursor < buf.len() {
        if buf.len() - cursor < 8 {
            return Err(UsnError::MalformedRecord(cursor));
        }
        let record_len = u32::from_le_bytes(buf[cursor..cursor + 4].try_into().unwrap()) as usize;
        let Some(record_end) = cursor.checked_add(record_len) else {
            return Err(UsnError::MalformedRecord(cursor));
        };
        if record_len < 8 || record_end > buf.len() {
            return Err(UsnError::MalformedRecord(cursor));
        }

        let major_ver = u16::from_le_bytes(buf[cursor + 4..cursor + 6].try_into().unwrap());
        if major_ver == 2 {
            if record_len < RECORD_V2_FIXED_LEN {
                return Err(UsnError::MalformedRecord(cursor));
            }
            let reason = u32::from_le_bytes(
                buf[cursor + RECORD_REASON..cursor + RECORD_REASON + 4]
                    .try_into()
                    .unwrap(),
            );
            let is_close = (reason & USN_REASON_CLOSE) != 0;
            let is_rename =
                (reason & (USN_REASON_RENAME_NEW_NAME | USN_REASON_RENAME_OLD_NAME)) != 0;
            if !is_close && !is_rename {
                cursor = record_end;
                continue;
            }

            let frn = u64::from_le_bytes(
                buf[cursor + RECORD_FILE_REFERENCE..cursor + RECORD_FILE_REFERENCE + 8]
                    .try_into()
                    .unwrap(),
            );
            let parent_frn = u64::from_le_bytes(
                buf[cursor + RECORD_PARENT_REFERENCE..cursor + RECORD_PARENT_REFERENCE + 8]
                    .try_into()
                    .unwrap(),
            );
            let timestamp = i64::from_le_bytes(
                buf[cursor + RECORD_TIMESTAMP..cursor + RECORD_TIMESTAMP + 8]
                    .try_into()
                    .unwrap(),
            );
            let file_attrs = u32::from_le_bytes(
                buf[cursor + RECORD_ATTRIBUTES..cursor + RECORD_ATTRIBUTES + 4]
                    .try_into()
                    .unwrap(),
            );
            let is_dir = (file_attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;

            let decode_name = |scratch: &mut Vec<u16>| -> Result<String, UsnError> {
                let fn_len = u16::from_le_bytes(
                    buf[cursor + RECORD_NAME_LENGTH..cursor + RECORD_NAME_LENGTH + 2]
                        .try_into()
                        .unwrap(),
                ) as usize;
                let fn_offset = u16::from_le_bytes(
                    buf[cursor + RECORD_NAME_OFFSET..cursor + RECORD_NAME_OFFSET + 2]
                        .try_into()
                        .unwrap(),
                ) as usize;
                let Some(fn_end) = fn_offset.checked_add(fn_len) else {
                    return Err(UsnError::MalformedRecord(cursor));
                };
                if fn_len == 0
                    || !fn_len.is_multiple_of(2)
                    || fn_offset < RECORD_V2_FIXED_LEN
                    || fn_end > record_len
                {
                    return Err(UsnError::MalformedRecord(cursor));
                }
                let name_bytes = &buf[cursor + fn_offset..cursor + fn_end];
                scratch.clear();
                scratch.extend(
                    name_bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|&pair| u16::from_le_bytes(pair)),
                );
                let name =
                    String::from_utf16(scratch).map_err(|_| UsnError::MalformedRecord(cursor))?;
                if name
                    .chars()
                    .any(|ch| ch == '\0' || ch == '/' || ch == '\\' || ch.is_control())
                {
                    return Err(UsnError::MalformedRecord(cursor));
                }
                Ok(name)
            };

            if (reason & USN_REASON_FILE_DELETE) != 0 {
                changes.push(UsnChange::Deleted { frn });
            } else if (reason & USN_REASON_FILE_CREATE) != 0 {
                changes.push(UsnChange::Created {
                    frn,
                    parent_frn,
                    name: decode_name(&mut utf16_scratch)?,
                    is_dir,
                    attributes: file_attrs,
                    ts: timestamp,
                });
            } else if (reason & USN_REASON_RENAME_NEW_NAME) != 0 {
                changes.push(UsnChange::Renamed {
                    frn,
                    parent_frn,
                    name: decode_name(&mut utf16_scratch)?,
                    is_dir,
                    is_new_name: true,
                });
            } else if (reason & USN_REASON_RENAME_OLD_NAME) != 0 {
                changes.push(UsnChange::Renamed {
                    frn,
                    parent_frn,
                    name: decode_name(&mut utf16_scratch)?,
                    is_dir,
                    is_new_name: false,
                });
            } else if (reason
                & (USN_REASON_DATA_EXTEND | USN_REASON_DATA_TRUNCATION | USN_REASON_DATA_OVERWRITE))
                != 0
            {
                changes.push(UsnChange::DataChanged { frn });
            } else if (reason & USN_REASON_BASIC_INFO_CHANGE) != 0 {
                changes.push(UsnChange::BasicInfoChanged {
                    frn,
                    ts: timestamp,
                    attributes: file_attrs,
                });
            }
        } else {
            return Err(UsnError::UnsupportedRecordVersion(major_ver));
        }

        cursor = record_end;
    }

    Ok((next_usn, changes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cairn_core::{
        FLAG_ARCHIVE, FLAG_DIRECTORY, FLAG_HIDDEN, FLAG_REPARSE_POINT, FLAG_SYSTEM,
        WIN32_ATTR_ARCHIVE, WIN32_ATTR_HIDDEN, WIN32_ATTR_SYSTEM,
    };
    use std::mem::offset_of;

    // See docs/engineering/testing.md#二进制夹具偏移

    #[test]
    fn generated_bindings_pin_the_usn_abi() {
        assert_eq!(size_of::<READ_USN_JOURNAL_DATA_V0>(), 40);
        assert_eq!(offset_of!(READ_USN_JOURNAL_DATA_V0, StartUsn), 0);
        assert_eq!(offset_of!(READ_USN_JOURNAL_DATA_V0, ReasonMask), 8);
        assert_eq!(offset_of!(READ_USN_JOURNAL_DATA_V0, ReturnOnlyOnClose), 12);
        assert_eq!(offset_of!(READ_USN_JOURNAL_DATA_V0, Timeout), 16);
        assert_eq!(offset_of!(READ_USN_JOURNAL_DATA_V0, BytesToWaitFor), 24);
        assert_eq!(offset_of!(READ_USN_JOURNAL_DATA_V0, UsnJournalID), 32);

        assert_eq!(size_of::<USN_JOURNAL_DATA_V0>(), 56);
        assert_eq!(offset_of!(USN_JOURNAL_DATA_V0, UsnJournalID), 0);
        assert_eq!(offset_of!(USN_JOURNAL_DATA_V0, FirstUsn), 8);
        assert_eq!(offset_of!(USN_JOURNAL_DATA_V0, NextUsn), 16);
        assert_eq!(offset_of!(USN_JOURNAL_DATA_V0, LowestValidUsn), 24);

        assert_eq!(size_of::<USN_RECORD_V2>(), 64);
        assert_eq!(RECORD_V2_FIXED_LEN, 60);
        assert_eq!(offset_of!(USN_RECORD_V2, FileReferenceNumber), 8);
        assert_eq!(offset_of!(USN_RECORD_V2, ParentFileReferenceNumber), 16);
        assert_eq!(offset_of!(USN_RECORD_V2, TimeStamp), 32);
        assert_eq!(offset_of!(USN_RECORD_V2, Reason), 40);
        assert_eq!(offset_of!(USN_RECORD_V2, FileAttributes), 52);
        assert_eq!(offset_of!(USN_RECORD_V2, FileNameLength), 56);
        assert_eq!(offset_of!(USN_RECORD_V2, FileNameOffset), 58);
        assert_eq!(offset_of!(USN_RECORD_V2, FileName), 60);
    }

    #[test]
    fn test_delete_priority() {
        let mut buf = vec![0u8; 80];
        buf[0..8].copy_from_slice(&1000i64.to_le_bytes());
        buf[8..12].copy_from_slice(&72u32.to_le_bytes());
        buf[12..14].copy_from_slice(&2u16.to_le_bytes());
        buf[16..24].copy_from_slice(&42u64.to_le_bytes());
        let reason = USN_REASON_FILE_CREATE | USN_REASON_FILE_DELETE | USN_REASON_CLOSE;
        buf[48..52].copy_from_slice(&reason.to_le_bytes());

        let (next, changes) = parse_usn_records(&buf).unwrap();
        assert_eq!(next, 1000);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0], UsnChange::Deleted { frn: 42 });
    }

    #[test]
    fn unsupported_v3_records_fail_instead_of_advancing_the_cursor() {
        let record_len = 76usize;
        let mut buf = vec![0u8; 8 + record_len];
        buf[0..8].copy_from_slice(&1000i64.to_le_bytes());
        buf[8..12].copy_from_slice(&(record_len as u32).to_le_bytes());
        buf[12..14].copy_from_slice(&3u16.to_le_bytes());

        assert!(matches!(
            parse_usn_records(&buf),
            Err(UsnError::UnsupportedRecordVersion(3))
        ));
    }

    #[test]
    fn truncated_record_fails_instead_of_advancing_the_cursor() {
        let mut buf = vec![0u8; 24];
        buf[0..8].copy_from_slice(&1000i64.to_le_bytes());
        buf[8..12].copy_from_slice(&100u32.to_le_bytes());
        buf[12..14].copy_from_slice(&2u16.to_le_bytes());

        assert!(matches!(
            parse_usn_records(&buf),
            Err(UsnError::MalformedRecord(8))
        ));
    }

    #[test]
    fn invalid_utf16_or_path_separator_in_name_fails() {
        let record_len = 64usize;
        let mut buf = vec![0u8; 8 + record_len];
        buf[0..8].copy_from_slice(&1000i64.to_le_bytes());
        buf[8..12].copy_from_slice(&(record_len as u32).to_le_bytes());
        buf[12..14].copy_from_slice(&2u16.to_le_bytes());
        buf[48..52].copy_from_slice(&(USN_REASON_FILE_CREATE | USN_REASON_CLOSE).to_le_bytes());
        buf[64..66].copy_from_slice(&[4, 0]);
        buf[66..68].copy_from_slice(&[60, 0]);
        buf[68..72].copy_from_slice(&[b'A', 0, 0, 0]);

        assert!(matches!(
            parse_usn_records(&buf),
            Err(UsnError::MalformedRecord(8))
        ));
    }

    #[test]
    fn test_created_record_keeps_file_attributes() {
        let name: Vec<u16> = "link.txt".encode_utf16().collect();
        let name_bytes = name.len() * 2;
        let record_len = (60 + name_bytes + 7) & !7;
        let mut buf = vec![0u8; 8 + record_len];
        buf[0..8].copy_from_slice(&2000i64.to_le_bytes());
        buf[8..12].copy_from_slice(&(record_len as u32).to_le_bytes());
        buf[12..14].copy_from_slice(&2u16.to_le_bytes());
        buf[16..24].copy_from_slice(&77u64.to_le_bytes());
        buf[24..32].copy_from_slice(&42u64.to_le_bytes());
        buf[40..48].copy_from_slice(&1234i64.to_le_bytes());
        let reason = USN_REASON_FILE_CREATE | USN_REASON_CLOSE;
        buf[48..52].copy_from_slice(&reason.to_le_bytes());
        let attributes = FILE_ATTRIBUTE_REPARSE_POINT.0 | 0x20;
        buf[60..64].copy_from_slice(&attributes.to_le_bytes());
        buf[64..66].copy_from_slice(&(name_bytes as u16).to_le_bytes());
        buf[66..68].copy_from_slice(&60u16.to_le_bytes());
        for (i, unit) in name.iter().enumerate() {
            let at = 8 + 60 + i * 2;
            buf[at..at + 2].copy_from_slice(&unit.to_le_bytes());
        }

        let (next, changes) = parse_usn_records(&buf).unwrap();
        assert_eq!(next, 2000);
        assert_eq!(
            changes,
            vec![UsnChange::Created {
                frn: 77,
                parent_frn: 42,
                name: "link.txt".to_string(),
                is_dir: false,
                attributes,
                ts: 1234,
            }]
        );
        assert_eq!(
            file_record_flags(attributes) & FLAG_REPARSE_POINT,
            FLAG_REPARSE_POINT
        );
        assert_eq!(
            file_record_flags(FILE_ATTRIBUTE_DIRECTORY.0) & FLAG_DIRECTORY,
            FLAG_DIRECTORY
        );
        assert_eq!(
            file_record_flags(WIN32_ATTR_HIDDEN | WIN32_ATTR_SYSTEM | WIN32_ATTR_ARCHIVE),
            FLAG_HIDDEN | FLAG_SYSTEM | FLAG_ARCHIVE
        );
    }

    #[test]
    fn parse_journal_data_decodes_the_generated_layout() {
        let mut buf = [0u8; 56];
        buf[0..8].copy_from_slice(&0x0102030405060708u64.to_le_bytes());
        buf[8..16].copy_from_slice(&100i64.to_le_bytes());
        buf[16..24].copy_from_slice(&500i64.to_le_bytes());
        buf[24..32].copy_from_slice(&50i64.to_le_bytes());

        let parsed = parse_journal_data(&buf).expect("should parse");
        assert_eq!(parsed.UsnJournalID, 0x0102030405060708);
        assert_eq!(parsed.FirstUsn, 100);
        assert_eq!(parsed.NextUsn, 500);
        assert_eq!(parsed.LowestValidUsn, 50);

        assert!(matches!(
            parse_journal_data(&buf[..40]),
            Err(UsnError::BufferTooSmall(40))
        ));
    }

    #[test]
    fn parse_usn_records_skips_unclosed_and_keeps_rename_and_unicode_names() {
        fn push_record(
            out: &mut Vec<u8>,
            frn: u64,
            parent_frn: u64,
            reason: u32,
            attrs: u32,
            name_bytes: &[u8],
        ) {
            let record_len = (60 + name_bytes.len() + 7) & !7;
            let start = out.len();
            out.resize(start + record_len, 0);
            out[start..start + 4].copy_from_slice(&(record_len as u32).to_le_bytes());
            out[start + 4..start + 6].copy_from_slice(&2u16.to_le_bytes());
            out[start + 8..start + 16].copy_from_slice(&frn.to_le_bytes());
            out[start + 16..start + 24].copy_from_slice(&parent_frn.to_le_bytes());
            out[start + 32..start + 40].copy_from_slice(&999i64.to_le_bytes());
            out[start + 40..start + 44].copy_from_slice(&reason.to_le_bytes());
            out[start + 52..start + 56].copy_from_slice(&attrs.to_le_bytes());
            out[start + 56..start + 58].copy_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out[start + 58..start + 60].copy_from_slice(&60u16.to_le_bytes());
            out[start + 60..start + 60 + name_bytes.len()].copy_from_slice(name_bytes);
        }

        let mut buf = Vec::new();
        buf.extend_from_slice(&5000i64.to_le_bytes());

        push_record(
            &mut buf,
            10,
            1,
            USN_REASON_DATA_EXTEND,
            0,
            &[0xFF, 0x00, 0xAA],
        );
        push_record(
            &mut buf,
            11,
            1,
            USN_REASON_FILE_DELETE | USN_REASON_CLOSE,
            0,
            &[0xAA, 0xBB, 0xCC],
        );
        let unicode_bytes: Vec<u8> = "设计文档.md"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        push_record(
            &mut buf,
            12,
            1,
            USN_REASON_FILE_CREATE | USN_REASON_CLOSE,
            0,
            &unicode_bytes,
        );
        let old_bytes: Vec<u8> = "old.txt"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let new_bytes: Vec<u8> = "new.txt"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        push_record(&mut buf, 13, 1, USN_REASON_RENAME_OLD_NAME, 0, &old_bytes);
        push_record(&mut buf, 13, 2, USN_REASON_RENAME_NEW_NAME, 0, &new_bytes);
        push_record(
            &mut buf,
            14,
            1,
            USN_REASON_DATA_OVERWRITE | USN_REASON_CLOSE,
            0,
            &old_bytes,
        );
        push_record(
            &mut buf,
            15,
            1,
            USN_REASON_BASIC_INFO_CHANGE | USN_REASON_CLOSE,
            FILE_ATTRIBUTE_DIRECTORY.0,
            &new_bytes,
        );

        let (next, changes) = parse_usn_records(&buf).unwrap();
        assert_eq!(next, 5000);
        assert_eq!(
            changes,
            vec![
                UsnChange::Deleted { frn: 11 },
                UsnChange::Created {
                    frn: 12,
                    parent_frn: 1,
                    name: "设计文档.md".to_string(),
                    is_dir: false,
                    attributes: 0,
                    ts: 999,
                },
                UsnChange::Renamed {
                    frn: 13,
                    parent_frn: 1,
                    name: "old.txt".to_string(),
                    is_dir: false,
                    is_new_name: false,
                },
                UsnChange::Renamed {
                    frn: 13,
                    parent_frn: 2,
                    name: "new.txt".to_string(),
                    is_dir: false,
                    is_new_name: true,
                },
                UsnChange::DataChanged { frn: 14 },
                UsnChange::BasicInfoChanged {
                    frn: 15,
                    ts: 999,
                    attributes: FILE_ATTRIBUTE_DIRECTORY.0,
                },
            ]
        );
    }

    #[test]
    fn malformed_v2_and_trailing_record_headers_fail() {
        let mut buf = vec![0u8; 8 + 16];
        buf[0..8].copy_from_slice(&4000i64.to_le_bytes());
        buf[8..12].copy_from_slice(&16u32.to_le_bytes());
        buf[12..14].copy_from_slice(&2u16.to_le_bytes());
        assert!(matches!(
            parse_usn_records(&buf),
            Err(UsnError::MalformedRecord(8))
        ));

        buf.truncate(12);
        assert!(matches!(
            parse_usn_records(&buf),
            Err(UsnError::MalformedRecord(8))
        ));
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! NTFS MFT record attribute structures and parser.

use thiserror::Error;

pub const ATTR_STANDARD_INFORMATION: u32 = 0x10;
pub const ATTR_FILE_NAME: u32 = 0x30;
pub const ATTR_DATA: u32 = 0x80;
pub const ATTR_BITMAP: u32 = 0xB0;
pub const ATTR_REPARSE_POINT: u32 = 0xC0;
const ATTR_END_MARKER: u32 = 0xFFFF_FFFF;

pub const NAMESPACE_DOS: u8 = 0x02;

#[derive(Error, Debug)]
pub enum AttributeParseError {
    #[error("Corrupt attribute at byte offset {0}")]
    CorruptAttribute(usize),
}

#[derive(Clone, Debug)]
pub struct ParsedFileName {
    pub parent_frn: u64,
    pub name: String,
    pub created_ts: i64,
    pub modified_ts: i64,
    pub flags: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NonResidentAttrSpan {
    pub attr_offset: usize,
    pub runlist_offset: usize,
    pub attr_len: usize,
    pub real_size: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ParsedAttributes {
    pub file_names: Vec<ParsedFileName>,
    pub dos_file_names: Vec<ParsedFileName>,
    pub default_data_size: Option<u64>,
    pub created_ts: Option<i64>,
    pub modified_ts: Option<i64>,
    pub dos_flags: Option<u32>,
    pub has_reparse_point: bool,
    pub data_runlist_offset: Option<usize>,
    pub bitmap_resident: Option<Vec<u8>>,
    pub bitmap_non_resident: Option<NonResidentAttrSpan>,
}

/// Parses all attributes inside an MFT record starting from `first_attr_offset`.
///
/// The walk must reach the end marker inside `buf`; an impossible attribute length reports
/// `CorruptAttribute`. A malformed value span inside a known attribute skips that attribute and
/// keeps the rest of the record, so one bad hard-link name does not discard the file.
pub fn parse_attributes(
    buf: &[u8],
    first_attr_offset: usize,
) -> Result<ParsedAttributes, AttributeParseError> {
    let mut result = ParsedAttributes::default();
    let mut cursor = first_attr_offset;

    loop {
        let Some(head_end) = cursor.checked_add(4).filter(|&end| end <= buf.len()) else {
            return Err(AttributeParseError::CorruptAttribute(cursor));
        };
        let type_id = u32::from_le_bytes([
            buf[cursor],
            buf[cursor + 1],
            buf[cursor + 2],
            buf[cursor + 3],
        ]);

        if type_id == ATTR_END_MARKER {
            return Ok(result);
        }
        if head_end.checked_add(4).is_none_or(|end| end > buf.len()) {
            return Err(AttributeParseError::CorruptAttribute(cursor));
        }

        let attr_len = u32::from_le_bytes([
            buf[cursor + 4],
            buf[cursor + 5],
            buf[cursor + 6],
            buf[cursor + 7],
        ]) as usize;

        let Some(attr_end) = cursor.checked_add(attr_len) else {
            return Err(AttributeParseError::CorruptAttribute(cursor));
        };
        if attr_len < 16 || attr_end > buf.len() {
            return Err(AttributeParseError::CorruptAttribute(cursor));
        }

        let non_resident = buf[cursor + 8] != 0;
        let name_len = buf[cursor + 9] as usize;

        match type_id {
            ATTR_STANDARD_INFORMATION => {
                if !non_resident {
                    if cursor.checked_add(24).is_none_or(|end| end > attr_end) {
                        cursor = attr_end;
                        continue;
                    }
                    let val_offset =
                        u16::from_le_bytes([buf[cursor + 20], buf[cursor + 21]]) as usize;
                    let Some(val_start) = cursor
                        .checked_add(val_offset)
                        .filter(|&start| start.checked_add(48).is_some_and(|end| end <= attr_end))
                    else {
                        cursor = attr_end;
                        continue;
                    };
                    let created =
                        i64::from_le_bytes(buf[val_start..val_start + 8].try_into().unwrap());
                    let modified =
                        i64::from_le_bytes(buf[val_start + 8..val_start + 16].try_into().unwrap());
                    let dos_flags =
                        u32::from_le_bytes(buf[val_start + 32..val_start + 36].try_into().unwrap());

                    result.created_ts = Some(created);
                    result.modified_ts = Some(modified);
                    result.dos_flags = Some(dos_flags);
                }
            }
            ATTR_FILE_NAME => {
                if !non_resident {
                    if cursor.checked_add(24).is_none_or(|end| end > attr_end) {
                        cursor = attr_end;
                        continue;
                    }
                    let val_offset =
                        u16::from_le_bytes([buf[cursor + 20], buf[cursor + 21]]) as usize;
                    let Some(val_start) = cursor
                        .checked_add(val_offset)
                        .filter(|&start| start.checked_add(66).is_some_and(|end| end <= attr_end))
                    else {
                        cursor = attr_end;
                        continue;
                    };
                    let parent_frn =
                        u64::from_le_bytes(buf[val_start..val_start + 8].try_into().unwrap());
                    let created =
                        i64::from_le_bytes(buf[val_start + 8..val_start + 16].try_into().unwrap());
                    let modified =
                        i64::from_le_bytes(buf[val_start + 16..val_start + 24].try_into().unwrap());
                    let flags =
                        u32::from_le_bytes(buf[val_start + 56..val_start + 60].try_into().unwrap());
                    let fn_len = buf[val_start + 64] as usize;
                    let namespace = buf[val_start + 65];

                    let name_bytes_len = fn_len * 2;
                    let name_bytes_start = val_start + 66;
                    let Some(name_bytes_end) = name_bytes_start
                        .checked_add(name_bytes_len)
                        .filter(|&end| end <= attr_end)
                    else {
                        cursor = attr_end;
                        continue;
                    };
                    let u16_chars: Vec<u16> = buf[name_bytes_start..name_bytes_end]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|&pair| u16::from_le_bytes(pair))
                        .collect();

                    let parsed_name = ParsedFileName {
                        parent_frn,
                        name: String::from_utf16_lossy(&u16_chars),
                        created_ts: created,
                        modified_ts: modified,
                        flags,
                    };
                    if namespace == NAMESPACE_DOS {
                        result.dos_file_names.push(parsed_name);
                    } else {
                        result.file_names.push(parsed_name);
                    }
                }
            }
            ATTR_DATA => {
                if name_len == 0 {
                    if !non_resident {
                        if cursor.checked_add(24).is_none_or(|end| end > attr_end) {
                            cursor = attr_end;
                            continue;
                        }
                        let val_len = u32::from_le_bytes([
                            buf[cursor + 16],
                            buf[cursor + 17],
                            buf[cursor + 18],
                            buf[cursor + 19],
                        ]) as u64;
                        result.default_data_size = Some(val_len);
                    } else {
                        if cursor.checked_add(56).is_none_or(|end| end > attr_end) {
                            cursor = attr_end;
                            continue;
                        }
                        let real_size = u64::from_le_bytes([
                            buf[cursor + 48],
                            buf[cursor + 49],
                            buf[cursor + 50],
                            buf[cursor + 51],
                            buf[cursor + 52],
                            buf[cursor + 53],
                            buf[cursor + 54],
                            buf[cursor + 55],
                        ]);
                        result.default_data_size = Some(real_size);
                        result.data_runlist_offset = Some(cursor);
                    }
                }
            }
            ATTR_BITMAP => {
                if name_len == 0 {
                    if !non_resident {
                        if cursor.checked_add(24).is_none_or(|end| end > attr_end) {
                            cursor = attr_end;
                            continue;
                        }
                        let val_len =
                            u32::from_le_bytes(buf[cursor + 16..cursor + 20].try_into().unwrap())
                                as usize;
                        let val_offset =
                            u16::from_le_bytes([buf[cursor + 20], buf[cursor + 21]]) as usize;
                        let Some(val_start) = cursor.checked_add(val_offset) else {
                            cursor = attr_end;
                            continue;
                        };
                        let Some(val_end) = val_start
                            .checked_add(val_len)
                            .filter(|&end| end <= attr_end)
                        else {
                            cursor = attr_end;
                            continue;
                        };
                        result.bitmap_resident = Some(buf[val_start..val_end].to_vec());
                    } else {
                        if cursor.checked_add(56).is_none_or(|end| end > attr_end) {
                            cursor = attr_end;
                            continue;
                        }
                        let runlist_offset =
                            u16::from_le_bytes([buf[cursor + 32], buf[cursor + 33]]) as usize;
                        if runlist_offset >= attr_len {
                            cursor = attr_end;
                            continue;
                        }
                        let real_size =
                            u64::from_le_bytes(buf[cursor + 48..cursor + 56].try_into().unwrap());
                        result.bitmap_non_resident = Some(NonResidentAttrSpan {
                            attr_offset: cursor,
                            runlist_offset,
                            attr_len,
                            real_size,
                        });
                    }
                }
            }
            ATTR_REPARSE_POINT => {
                result.has_reparse_point = true;
            }
            _ => {}
        }

        cursor = attr_end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // See docs/engineering/testing.md#二进制夹具偏移

    #[test]
    fn parse_attributes_reports_corrupt_headers_and_missing_end_marker() {
        let mut buf = vec![0u8; 64];
        buf[0..4].copy_from_slice(&ATTR_STANDARD_INFORMATION.to_le_bytes());
        buf[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            parse_attributes(&buf, 0),
            Err(AttributeParseError::CorruptAttribute(0))
        ));

        let mut fn_buf = vec![0u8; 96];
        fn_buf[0..4].copy_from_slice(&ATTR_FILE_NAME.to_le_bytes());
        fn_buf[4..8].copy_from_slice(&92u32.to_le_bytes());
        fn_buf[20..22].copy_from_slice(&24u16.to_le_bytes());
        fn_buf[24 + 64] = 250;
        fn_buf[92..96].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        let parsed = parse_attributes(&fn_buf, 0).expect("a bad name span skips that name");
        assert!(parsed.file_names.is_empty());

        let mut open = vec![0u8; 32];
        open[0..4].copy_from_slice(&0x99u32.to_le_bytes());
        open[4..8].copy_from_slice(&16u32.to_le_bytes());
        assert!(matches!(
            parse_attributes(&open, 0),
            Err(AttributeParseError::CorruptAttribute(16))
        ));

        let mut terminated = open;
        terminated[16..20].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        assert!(parse_attributes(&terminated, 0).is_ok());
    }

    #[test]
    fn a_malformed_attribute_does_not_discard_the_rest_of_the_record() {
        let mut mixed = vec![0u8; 96];
        mixed[0..4].copy_from_slice(&ATTR_STANDARD_INFORMATION.to_le_bytes());
        mixed[4..8].copy_from_slice(&72u32.to_le_bytes());
        mixed[20..22].copy_from_slice(&24u16.to_le_bytes());
        mixed[24..32].copy_from_slice(&42i64.to_le_bytes());
        mixed[32..40].copy_from_slice(&43i64.to_le_bytes());

        mixed[72..76].copy_from_slice(&ATTR_FILE_NAME.to_le_bytes());
        mixed[76..80].copy_from_slice(&20u32.to_le_bytes());
        mixed[92..96].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());

        let parsed = parse_attributes(&mixed, 0).expect("the valid attributes still parse");
        assert_eq!(parsed.created_ts, Some(42));
        assert_eq!(parsed.modified_ts, Some(43));
        assert!(parsed.file_names.is_empty());
    }
}

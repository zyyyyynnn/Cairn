// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! NTFS MFT record attribute structures and parser.

use crate::mft::FRN_RECORD_NUMBER_MASK;
use thiserror::Error;

pub const ATTR_STANDARD_INFORMATION: u32 = 0x10;
pub const ATTR_ATTRIBUTE_LIST: u32 = 0x20;
pub const ATTR_FILE_NAME: u32 = 0x30;
pub const ATTR_DATA: u32 = 0x80;
pub const ATTR_BITMAP: u32 = 0xB0;
pub const ATTR_REPARSE_POINT: u32 = 0xC0;
const ATTR_END_MARKER: u32 = 0xFFFF_FFFF;
const ATTR_HEADER_RESIDENT_MIN_LEN: usize = 24;
const ATTR_HEADER_NON_RESIDENT_SIZE_MIN_LEN: usize = 56;
const ATTR_HEADER_NON_RESIDENT_RUNLIST_MIN_OFFSET: usize = 64;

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
pub struct NonResidentAttrExtent {
    pub lowest_vcn: u64,
    pub real_size: u64,
    pub runlist_bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttributeListSource {
    Resident(Vec<u8>),
    NonResident(NonResidentAttrExtent),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttributeListEntry {
    pub attr_type: u32,
    pub name_len: u8,
    pub starting_vcn: u64,
    pub mft_record_num: u64,
    pub mft_sequence: u16,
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
    pub has_attribute_list: bool,
}

impl ParsedAttributes {
    /// Merges attributes parsed from an extension MFT record into a base record.
    pub fn merge_extension(&mut self, ext: Self) {
        self.file_names.extend(ext.file_names);
        self.dos_file_names.extend(ext.dos_file_names);
        if self.default_data_size.is_none() {
            self.default_data_size = ext.default_data_size;
        }
        if self.created_ts.is_none() {
            self.created_ts = ext.created_ts;
        }
        if self.modified_ts.is_none() {
            self.modified_ts = ext.modified_ts;
        }
        if self.dos_flags.is_none() {
            self.dos_flags = ext.dos_flags;
        }
        self.has_reparse_point |= ext.has_reparse_point;
    }
}

#[derive(Clone, Debug, Default)]
pub struct ParsedControlAttributes {
    pub attribute_list: Option<AttributeListSource>,
    pub data_extents: Vec<NonResidentAttrExtent>,
    pub bitmap_resident: Option<Vec<u8>>,
    pub bitmap_extents: Vec<NonResidentAttrExtent>,
}

struct AttrHeader<'a> {
    type_id: u32,
    non_resident: bool,
    name_len: usize,
    cursor: usize,
    attr_end: usize,
    buf: &'a [u8],
}

fn attr_slice(buf: &[u8], cursor: usize, attr_end: usize, min_len: usize) -> Option<&[u8]> {
    cursor
        .checked_add(min_len)
        .filter(|&end| end <= attr_end)
        .map(|_| &buf[cursor..attr_end])
}

fn resident_value(buf: &[u8], cursor: usize, attr_end: usize) -> Option<&[u8]> {
    let raw = attr_slice(buf, cursor, attr_end, ATTR_HEADER_RESIDENT_MIN_LEN)?;
    let val_len = u32::from_le_bytes(raw[16..20].try_into().unwrap()) as usize;
    let val_offset = u16::from_le_bytes([raw[20], raw[21]]) as usize;
    if val_offset < ATTR_HEADER_RESIDENT_MIN_LEN {
        return None;
    }
    let val_end = val_offset
        .checked_add(val_len)
        .filter(|&end| end <= raw.len())?;
    Some(&raw[val_offset..val_end])
}

fn resident_struct_tail(
    buf: &[u8],
    cursor: usize,
    attr_end: usize,
    min_len: usize,
) -> Option<&[u8]> {
    let raw = attr_slice(buf, cursor, attr_end, ATTR_HEADER_RESIDENT_MIN_LEN)?;
    let val_offset = u16::from_le_bytes([raw[20], raw[21]]) as usize;
    if val_offset < ATTR_HEADER_RESIDENT_MIN_LEN {
        return None;
    }
    val_offset
        .checked_add(min_len)
        .filter(|&end| end <= raw.len())?;
    Some(&raw[val_offset..])
}

fn non_resident_extent(
    buf: &[u8],
    cursor: usize,
    attr_end: usize,
) -> Option<NonResidentAttrExtent> {
    let raw = attr_slice(
        buf,
        cursor,
        attr_end,
        ATTR_HEADER_NON_RESIDENT_RUNLIST_MIN_OFFSET,
    )?;
    let lowest_vcn = i64::from_le_bytes(raw[16..24].try_into().unwrap());
    let lowest_vcn = u64::try_from(lowest_vcn).ok()?;
    let runlist_offset = u16::from_le_bytes([raw[32], raw[33]]) as usize;
    if runlist_offset < ATTR_HEADER_NON_RESIDENT_RUNLIST_MIN_OFFSET || runlist_offset >= raw.len() {
        return None;
    }
    let real_size = u64::from_le_bytes(raw[48..56].try_into().unwrap());
    Some(NonResidentAttrExtent {
        lowest_vcn,
        real_size,
        runlist_bytes: raw[runlist_offset..].to_vec(),
    })
}

fn non_resident_vcn0_real_size(buf: &[u8], cursor: usize, attr_end: usize) -> Option<u64> {
    let raw = attr_slice(buf, cursor, attr_end, ATTR_HEADER_NON_RESIDENT_SIZE_MIN_LEN)?;
    let lowest_vcn = i64::from_le_bytes(raw[16..24].try_into().unwrap());
    (lowest_vcn == 0).then(|| u64::from_le_bytes(raw[48..56].try_into().unwrap()))
}

fn visit_attributes(
    buf: &[u8],
    first_attr_offset: usize,
    mut on_attr: impl FnMut(AttrHeader<'_>) -> Result<(), AttributeParseError>,
) -> Result<(), AttributeParseError> {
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
            return Ok(());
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

        on_attr(AttrHeader {
            type_id,
            non_resident,
            name_len,
            cursor,
            attr_end,
            buf,
        })?;

        cursor = attr_end;
    }
}

/// Parses file metadata attributes inside an MFT record starting from `first_attr_offset`.
///
/// The walk must reach the end marker inside `buf`; an impossible attribute length reports
/// `CorruptAttribute`. A malformed value span inside a known attribute skips that attribute and
/// keeps the rest of the record, so one bad hard-link name does not discard the file.
pub fn parse_attributes(
    buf: &[u8],
    first_attr_offset: usize,
) -> Result<ParsedAttributes, AttributeParseError> {
    let mut result = ParsedAttributes::default();

    visit_attributes(buf, first_attr_offset, |attr| {
        match attr.type_id {
            ATTR_STANDARD_INFORMATION => {
                if !attr.non_resident
                    && let Some(val) =
                        resident_struct_tail(attr.buf, attr.cursor, attr.attr_end, 48)
                {
                    result.created_ts = Some(i64::from_le_bytes(val[0..8].try_into().unwrap()));
                    result.modified_ts = Some(i64::from_le_bytes(val[8..16].try_into().unwrap()));
                    result.dos_flags = Some(u32::from_le_bytes(val[32..36].try_into().unwrap()));
                }
            }
            ATTR_ATTRIBUTE_LIST => {
                result.has_attribute_list = true;
            }
            ATTR_FILE_NAME => {
                if !attr.non_resident
                    && let Some(val) =
                        resident_struct_tail(attr.buf, attr.cursor, attr.attr_end, 66)
                {
                    let parent_frn = u64::from_le_bytes(val[0..8].try_into().unwrap());
                    let created = i64::from_le_bytes(val[8..16].try_into().unwrap());
                    let modified = i64::from_le_bytes(val[16..24].try_into().unwrap());
                    let flags = u32::from_le_bytes(val[56..60].try_into().unwrap());
                    let fn_len = val[64] as usize;
                    let namespace = val[65];

                    let Some(name_end) = 66usize
                        .checked_add(fn_len.saturating_mul(2))
                        .filter(|&end| end <= val.len())
                    else {
                        return Ok(());
                    };
                    let u16_chars: Vec<u16> = val[66..name_end]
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
            ATTR_DATA if attr.name_len == 0 => {
                if !attr.non_resident {
                    if attr
                        .cursor
                        .checked_add(ATTR_HEADER_RESIDENT_MIN_LEN)
                        .is_some_and(|end| end <= attr.attr_end)
                    {
                        let val_len = u32::from_le_bytes([
                            attr.buf[attr.cursor + 16],
                            attr.buf[attr.cursor + 17],
                            attr.buf[attr.cursor + 18],
                            attr.buf[attr.cursor + 19],
                        ]) as u64;
                        result.default_data_size = Some(val_len);
                    }
                } else if let Some(real_size) =
                    non_resident_vcn0_real_size(attr.buf, attr.cursor, attr.attr_end)
                {
                    result.default_data_size = Some(real_size);
                }
            }
            ATTR_REPARSE_POINT => {
                result.has_reparse_point = true;
            }
            _ => {}
        }
        Ok(())
    })?;

    Ok(result)
}

/// Parses control attributes (`$ATTRIBUTE_LIST`, unnamed `$DATA`, unnamed `$BITMAP`) inside `$MFT`
/// base or extension records without cloning ordinary file metadata.
pub fn parse_mft_control_attributes(
    buf: &[u8],
    first_attr_offset: usize,
) -> Result<ParsedControlAttributes, AttributeParseError> {
    let mut result = ParsedControlAttributes::default();

    visit_attributes(buf, first_attr_offset, |attr| {
        match attr.type_id {
            ATTR_ATTRIBUTE_LIST => {
                if !attr.non_resident {
                    let val = resident_value(attr.buf, attr.cursor, attr.attr_end)
                        .ok_or(AttributeParseError::CorruptAttribute(attr.cursor))?;
                    result.attribute_list = Some(AttributeListSource::Resident(val.to_vec()));
                } else {
                    let extent = non_resident_extent(attr.buf, attr.cursor, attr.attr_end)
                        .ok_or(AttributeParseError::CorruptAttribute(attr.cursor))?;
                    if extent.lowest_vcn == 0 {
                        result.attribute_list = Some(AttributeListSource::NonResident(extent));
                    }
                }
            }
            ATTR_DATA if attr.name_len == 0 && attr.non_resident => {
                let extent = non_resident_extent(attr.buf, attr.cursor, attr.attr_end)
                    .ok_or(AttributeParseError::CorruptAttribute(attr.cursor))?;
                result.data_extents.push(extent);
            }
            ATTR_BITMAP if attr.name_len == 0 => {
                if !attr.non_resident {
                    let val = resident_value(attr.buf, attr.cursor, attr.attr_end)
                        .ok_or(AttributeParseError::CorruptAttribute(attr.cursor))?;
                    result.bitmap_resident = Some(val.to_vec());
                } else {
                    let extent = non_resident_extent(attr.buf, attr.cursor, attr.attr_end)
                        .ok_or(AttributeParseError::CorruptAttribute(attr.cursor))?;
                    result.bitmap_extents.push(extent);
                }
            }
            _ => {}
        }
        Ok(())
    })?;

    Ok(result)
}

/// Parses sequential `$ATTRIBUTE_LIST` (`0x20`) entries from its resident or non-resident stream.
pub fn parse_attribute_list(bytes: &[u8]) -> Result<Vec<AttributeListEntry>, AttributeParseError> {
    let mut entries = Vec::new();
    let mut cursor = 0usize;

    while cursor < bytes.len() {
        let Some(head_end) = cursor.checked_add(26).filter(|&end| end <= bytes.len()) else {
            return Err(AttributeParseError::CorruptAttribute(cursor));
        };
        let _ = head_end;
        let attr_type = u32::from_le_bytes(bytes[cursor..cursor + 4].try_into().unwrap());
        let record_len = u16::from_le_bytes([bytes[cursor + 4], bytes[cursor + 5]]) as usize;
        let Some(entry_end) = cursor.checked_add(record_len) else {
            return Err(AttributeParseError::CorruptAttribute(cursor));
        };
        if record_len < 26 || entry_end > bytes.len() {
            return Err(AttributeParseError::CorruptAttribute(cursor));
        }

        let name_len = bytes[cursor + 6];
        let starting_vcn = u64::from_le_bytes(bytes[cursor + 8..cursor + 16].try_into().unwrap());
        let mft_ref = u64::from_le_bytes(bytes[cursor + 16..cursor + 24].try_into().unwrap());
        entries.push(AttributeListEntry {
            attr_type,
            name_len,
            starting_vcn,
            mft_record_num: mft_ref & FRN_RECORD_NUMBER_MASK,
            mft_sequence: (mft_ref >> 48) as u16,
        });

        cursor = entry_end;
    }

    Ok(entries)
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

    #[test]
    fn parse_mft_control_attributes_rejects_corrupt_control_spans() {
        let mut bad_runlist_offset = vec![0u8; 96];
        bad_runlist_offset[0..4].copy_from_slice(&ATTR_DATA.to_le_bytes());
        bad_runlist_offset[4..8].copy_from_slice(&80u32.to_le_bytes());
        bad_runlist_offset[8] = 1;
        bad_runlist_offset[32..34].copy_from_slice(&40u16.to_le_bytes());
        bad_runlist_offset[80..84].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        assert!(matches!(
            parse_mft_control_attributes(&bad_runlist_offset, 0),
            Err(AttributeParseError::CorruptAttribute(0))
        ));

        let mut bad_attr_list = vec![0u8; 40];
        bad_attr_list[0..4].copy_from_slice(&ATTR_ATTRIBUTE_LIST.to_le_bytes());
        bad_attr_list[4..8].copy_from_slice(&32u32.to_le_bytes());
        bad_attr_list[16..20].copy_from_slice(&64u32.to_le_bytes());
        bad_attr_list[20..22].copy_from_slice(&24u16.to_le_bytes());
        bad_attr_list[32..36].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        assert!(matches!(
            parse_mft_control_attributes(&bad_attr_list, 0),
            Err(AttributeParseError::CorruptAttribute(0))
        ));
    }
}

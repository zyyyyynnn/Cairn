// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! MFT Record parsing and entry generation.

use crate::attribute::{ParsedAttributes, parse_attributes};
use crate::fixup::{RECORD_FLAG_IN_USE, RECORD_FLAG_IS_DIR, apply_fixup};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum MftError {
    #[error("Fixup error: {0}")]
    Fixup(#[from] crate::fixup::FixupError),
    #[error("Attribute parse error: {0}")]
    Attribute(#[from] crate::attribute::AttributeParseError),
    #[error("In-use MFT record has no valid $FILE_NAME")]
    MissingFileName,
}

/// A parsed file or directory item extracted from an MFT record.
#[derive(Clone, Debug)]
pub struct ExtractedItem {
    pub frn: u64,
    pub parent_frn: u64,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub created_ts: i64,
    pub modified_ts: i64,
    pub flags: u16,
    pub is_reparse_point: bool,
}

/// Low 48 bits of a file reference number: the MFT record number. The high 16 bits carry
/// the sequence number.
pub const FRN_RECORD_NUMBER_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;

#[derive(Clone, Debug)]
pub struct PendingBaseRecord {
    pub frn: u64,
    pub record_num: u64,
    pub is_dir: bool,
    pub attrs: ParsedAttributes,
}

#[derive(Clone, Debug)]
pub struct ExtensionRecordAttrs {
    pub base_file_record: u64,
    pub attrs: ParsedAttributes,
}

#[derive(Clone, Debug)]
pub enum ParsedMftRecord {
    Unused,
    BaseComplete(Vec<ExtractedItem>),
    BasePending(PendingBaseRecord),
    Extension(ExtensionRecordAttrs),
}

/// Converts a base MFT record's attributes (after merging any extension records) into
/// indexable [`ExtractedItem`]s, rejecting records that still carry no valid `$FILE_NAME`.
pub fn build_extracted_items(
    frn: u64,
    is_dir: bool,
    mut attrs: ParsedAttributes,
) -> Result<Vec<ExtractedItem>, MftError> {
    let file_names = if attrs.file_names.is_empty() {
        std::mem::take(&mut attrs.dos_file_names)
    } else {
        std::mem::take(&mut attrs.file_names)
    };
    if file_names.is_empty() {
        return Err(MftError::MissingFileName);
    }

    let size = if is_dir {
        0
    } else {
        attrs.default_data_size.unwrap_or(0)
    };

    let mut items = Vec::with_capacity(file_names.len());

    for fn_attr in file_names {
        let win32_attrs = attrs.dos_flags.unwrap_or(fn_attr.flags);
        let mut core_flags = cairn_core::flags_from_win32_attributes(win32_attrs);
        if is_dir {
            core_flags |= cairn_core::FLAG_DIRECTORY;
        }
        if attrs.has_reparse_point {
            core_flags |= cairn_core::FLAG_REPARSE_POINT;
        }

        let created_ts = attrs.created_ts.unwrap_or(fn_attr.created_ts);
        let modified_ts = attrs.modified_ts.unwrap_or(fn_attr.modified_ts);

        items.push(ExtractedItem {
            frn,
            parent_frn: fn_attr.parent_frn,
            name: fn_attr.name,
            is_dir,
            size,
            created_ts,
            modified_ts,
            flags: core_flags,
            is_reparse_point: attrs.has_reparse_point,
        });
    }

    Ok(items)
}

/// Parses an MFT record into a base entry, pending `$ATTRIBUTE_LIST` base, extension fragment, or
/// unused slot so multi-record MFT entries can be assembled cleanly across an MFT scan.
pub fn parse_mft_record_raw(
    record_buf: &mut [u8],
    sector_size: usize,
    default_record_num: u64,
) -> Result<ParsedMftRecord, MftError> {
    apply_fixup(record_buf, sector_size)?;

    let flags = u16::from_le_bytes([record_buf[0x16], record_buf[0x17]]);
    if (flags & RECORD_FLAG_IN_USE) == 0 {
        return Ok(ParsedMftRecord::Unused);
    }

    let is_dir = (flags & RECORD_FLAG_IS_DIR) != 0;
    let base_file_record = record_buf
        .get(0x20..0x28)
        .map(|bytes| u64::from_le_bytes(bytes.try_into().expect("eight-byte base record")))
        .unwrap_or(0);

    let first_attr_offset = u16::from_le_bytes([record_buf[0x14], record_buf[0x15]]) as usize;
    let attrs = parse_attributes(record_buf, first_attr_offset)?;

    if base_file_record != 0 {
        return Ok(ParsedMftRecord::Extension(ExtensionRecordAttrs {
            base_file_record,
            attrs,
        }));
    }

    let record_num = if record_buf.len() >= 48 {
        let rec_num_32 = u32::from_le_bytes([
            record_buf[0x2C],
            record_buf[0x2D],
            record_buf[0x2E],
            record_buf[0x2F],
        ]);
        if rec_num_32 != 0 {
            rec_num_32 as u64
        } else {
            default_record_num
        }
    } else {
        default_record_num
    };

    let sequence_number = u16::from_le_bytes([record_buf[0x10], record_buf[0x11]]) as u64;
    let frn = (sequence_number << 48) | (record_num & FRN_RECORD_NUMBER_MASK);

    if attrs.has_attribute_list {
        return Ok(ParsedMftRecord::BasePending(PendingBaseRecord {
            frn,
            record_num,
            is_dir,
            attrs,
        }));
    }

    build_extracted_items(frn, is_dir, attrs).map(ParsedMftRecord::BaseComplete)
}

/// Parses an MFT record buffer (e.g. 1024 bytes), applying USA fixup and returning
/// all extracted items (one per valid non-DOS `$FILE_NAME`, supporting hard links).
pub fn parse_mft_record(
    record_buf: &mut [u8],
    sector_size: usize,
    default_record_num: u64,
) -> Result<Vec<ExtractedItem>, MftError> {
    match parse_mft_record_raw(record_buf, sector_size, default_record_num)? {
        ParsedMftRecord::Unused | ParsedMftRecord::Extension(_) => Ok(Vec::new()),
        ParsedMftRecord::BaseComplete(items) => Ok(items),
        ParsedMftRecord::BasePending(base) => {
            build_extracted_items(base.frn, base.is_dir, base.attrs)
        }
    }
}

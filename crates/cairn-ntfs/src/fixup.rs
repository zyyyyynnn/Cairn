// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Update Sequence Array (USA) Fixup validation and restoration for MFT records.

use thiserror::Error;

pub const FILE_SIGNATURE: &[u8; 4] = b"FILE";
pub const RECORD_FLAG_IN_USE: u16 = 0x0001;
pub const RECORD_FLAG_IS_DIR: u16 = 0x0002;

#[derive(Error, Debug)]
pub enum FixupError {
    #[error("Buffer too small for record header: {0} bytes")]
    BufferTooSmall(usize),
    #[error("Invalid record magic signature: expected FILE, found {0:?}")]
    InvalidSignature([u8; 4]),
    #[error("USA array out of bounds (offset {offset}, count {count})")]
    UsaOutOfBounds { offset: usize, count: usize },
    #[error(
        "Sector {sector_idx} fixup mismatch: expected USN {expected:#06x}, found {actual:#06x}"
    )]
    FixupMismatch {
        sector_idx: usize,
        expected: u16,
        actual: u16,
    },
}

/// Validates the `FILE` signature and restores sector-end bytes from the Update Sequence Array (USA).
///
/// Modifies `buf` in-place, restoring the bytes the record carried when it was written so a record
/// read from disk parses as stored.
pub fn apply_fixup(buf: &mut [u8], sector_size: usize) -> Result<(), FixupError> {
    if buf.len() < 48 || sector_size < 512 || !sector_size.is_power_of_two() {
        return Err(FixupError::BufferTooSmall(buf.len()));
    }

    if &buf[0..4] != FILE_SIGNATURE {
        let mut sig = [0u8; 4];
        sig.copy_from_slice(&buf[0..4]);
        return Err(FixupError::InvalidSignature(sig));
    }

    let usa_offset = u16::from_le_bytes([buf[0x04], buf[0x05]]) as usize;
    let usa_count = u16::from_le_bytes([buf[0x06], buf[0x07]]) as usize;

    let Some(usa_bytes) = usa_count.checked_mul(2) else {
        return Err(FixupError::UsaOutOfBounds {
            offset: usa_offset,
            count: usa_count,
        });
    };
    let Some(usa_end) = usa_offset.checked_add(usa_bytes) else {
        return Err(FixupError::UsaOutOfBounds {
            offset: usa_offset,
            count: usa_count,
        });
    };
    if usa_count < 2
        || usa_end > buf.len()
        || (usa_count - 1)
            .checked_mul(sector_size)
            .is_none_or(|covered| covered > buf.len())
    {
        return Err(FixupError::UsaOutOfBounds {
            offset: usa_offset,
            count: usa_count,
        });
    }

    let expected_usn = u16::from_le_bytes([buf[usa_offset], buf[usa_offset + 1]]);
    let num_sectors = usa_count - 1;

    for i in 1..=num_sectors {
        let sector_end = i * sector_size;
        let fixup_pos = sector_end - 2;
        let actual_usn = u16::from_le_bytes([buf[fixup_pos], buf[fixup_pos + 1]]);

        if actual_usn != expected_usn {
            return Err(FixupError::FixupMismatch {
                sector_idx: i,
                expected: expected_usn,
                actual: actual_usn,
            });
        }

        let saved_pos = usa_offset + i * 2;
        buf[fixup_pos] = buf[saved_pos];
        buf[fixup_pos + 1] = buf[saved_pos + 1];
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // See docs/engineering/testing.md#二进制夹具偏移

    const SIGNATURE_AT: usize = 0;
    const USA_OFFSET_AT: usize = 4;
    const USA_COUNT_AT: usize = 6;
    const USA_ARRAY_AT: usize = 48;
    const SECTOR_1_TAIL: usize = 510;
    const SECTOR_2_TAIL: usize = 1022;

    #[test]
    fn test_apply_fixup_success() {
        let mut record = vec![0u8; 1024];
        record[SIGNATURE_AT..SIGNATURE_AT + 4].copy_from_slice(b"FILE");
        record[USA_OFFSET_AT..USA_OFFSET_AT + 2].copy_from_slice(&48u16.to_le_bytes());
        record[USA_COUNT_AT..USA_COUNT_AT + 2].copy_from_slice(&3u16.to_le_bytes());

        let usn: u16 = 0x4242;
        record[USA_ARRAY_AT..USA_ARRAY_AT + 2].copy_from_slice(&usn.to_le_bytes());
        record[USA_ARRAY_AT + 2..USA_ARRAY_AT + 4].copy_from_slice(&[0x11, 0x22]);
        record[USA_ARRAY_AT + 4..USA_ARRAY_AT + 6].copy_from_slice(&[0x33, 0x44]);

        record[SECTOR_1_TAIL..SECTOR_1_TAIL + 2].copy_from_slice(&usn.to_le_bytes());
        record[SECTOR_2_TAIL..SECTOR_2_TAIL + 2].copy_from_slice(&usn.to_le_bytes());

        apply_fixup(&mut record, 512).expect("fixup should succeed");

        assert_eq!(&record[SECTOR_1_TAIL..SECTOR_1_TAIL + 2], &[0x11, 0x22]);
        assert_eq!(&record[SECTOR_2_TAIL..SECTOR_2_TAIL + 2], &[0x33, 0x44]);
    }

    #[test]
    fn apply_fixup_rejects_excessive_usa_count_and_undersized_sector() {
        let mut record = vec![0u8; 1024];
        record[SIGNATURE_AT..SIGNATURE_AT + 4].copy_from_slice(b"FILE");
        record[USA_OFFSET_AT..USA_OFFSET_AT + 2].copy_from_slice(&48u16.to_le_bytes());
        record[USA_COUNT_AT..USA_COUNT_AT + 2].copy_from_slice(&4u16.to_le_bytes());
        assert!(matches!(
            apply_fixup(&mut record, 512),
            Err(FixupError::UsaOutOfBounds { .. })
        ));

        record[USA_COUNT_AT..USA_COUNT_AT + 2].copy_from_slice(&1u16.to_le_bytes());
        assert!(matches!(
            apply_fixup(&mut record, 512),
            Err(FixupError::UsaOutOfBounds { .. })
        ));

        assert!(matches!(
            apply_fixup(&mut record, 128),
            Err(FixupError::BufferTooSmall(_))
        ));
    }
}

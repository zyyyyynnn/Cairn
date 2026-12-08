// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

// See docs/engineering/testing.md#二进制夹具偏移

use cairn_core::{
    FLAG_ARCHIVE, FLAG_DIRECTORY, FLAG_HIDDEN, FLAG_READONLY, FLAG_SYSTEM, WIN32_ATTR_ARCHIVE,
    WIN32_ATTR_HIDDEN, WIN32_ATTR_READONLY, WIN32_ATTR_SYSTEM,
};
use cairn_ntfs::attribute::{
    ATTR_ATTRIBUTE_LIST, ATTR_BITMAP, ATTR_DATA, ATTR_FILE_NAME, ATTR_STANDARD_INFORMATION,
    NAMESPACE_DOS,
};
use cairn_ntfs::mft_reader::{
    BlockReader, MAX_SCAN_RECORD_RETRIES, MftScanOptions, scan_mft_from_file, scan_mft_from_reader,
};
use cairn_ntfs::volume::VolumeError;
use cairn_ntfs::volume_identity::{enumerate_volumes, parse_volume_path_names};
use std::sync::Mutex;

const RECORD_SIZE: usize = 1024;
const SECTOR_SIZE: usize = 512;

fn seal_record_usa(rec: &mut [u8], usn: u16) {
    rec[4..6].copy_from_slice(&48u16.to_le_bytes());
    rec[6..8].copy_from_slice(&3u16.to_le_bytes());
    rec[48..50].copy_from_slice(&usn.to_le_bytes());
    rec.copy_within(510..512, 50);
    rec.copy_within(1022..1024, 52);
    rec[510..512].copy_from_slice(&usn.to_le_bytes());
    rec[1022..1024].copy_from_slice(&usn.to_le_bytes());
}

fn push_resident_attr(rec: &mut [u8], cursor: &mut usize, type_id: u32, payload: &[u8]) {
    let total_len = ((24 + payload.len() + 7) & !7).max(24);
    let pos = *cursor;
    rec[pos..pos + 4].copy_from_slice(&type_id.to_le_bytes());
    rec[pos + 4..pos + 8].copy_from_slice(&(total_len as u32).to_le_bytes());
    rec[pos + 8] = 0;
    rec[pos + 16..pos + 20].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    rec[pos + 20..pos + 22].copy_from_slice(&24u16.to_le_bytes());
    rec[pos + 24..pos + 24 + payload.len()].copy_from_slice(payload);
    *cursor += total_len;
}

fn push_non_resident_runlist_attr(
    rec: &mut [u8],
    cursor: &mut usize,
    type_id: u32,
    real_size: u64,
    runlist: &[u8],
) {
    let total_len = ((64 + runlist.len() + 7) & !7).max(72);
    let pos = *cursor;
    rec[pos..pos + 4].copy_from_slice(&type_id.to_le_bytes());
    rec[pos + 4..pos + 8].copy_from_slice(&(total_len as u32).to_le_bytes());
    rec[pos + 8] = 1;
    rec[pos + 32..pos + 34].copy_from_slice(&64u16.to_le_bytes());
    rec[pos + 40..pos + 48].copy_from_slice(&real_size.to_le_bytes());
    rec[pos + 48..pos + 56].copy_from_slice(&real_size.to_le_bytes());
    rec[pos + 64..pos + 64 + runlist.len()].copy_from_slice(runlist);
    *cursor += total_len;
}

struct FileRecordSpec<'a> {
    rec_num: u32,
    seq: u16,
    is_dir: bool,
    si_dos_flags: u32,
    fn_flags: u32,
    parent_frn: u64,
    name: &'a str,
    size: u64,
}

fn build_file_record(spec: FileRecordSpec<'_>) -> Vec<u8> {
    let mut rec = vec![0u8; RECORD_SIZE];
    rec[0..4].copy_from_slice(b"FILE");
    rec[0x10..0x12].copy_from_slice(&spec.seq.to_le_bytes());
    rec[0x14..0x16].copy_from_slice(&56u16.to_le_bytes());
    let mut flags = 0x0001u16;
    if spec.is_dir {
        flags |= 0x0002;
    }
    rec[0x16..0x18].copy_from_slice(&flags.to_le_bytes());
    rec[0x1C..0x20].copy_from_slice(&(RECORD_SIZE as u32).to_le_bytes());
    rec[0x2C..0x30].copy_from_slice(&spec.rec_num.to_le_bytes());

    let mut cursor = 56usize;

    let mut si = [0u8; 48];
    si[0..8].copy_from_slice(&1000i64.to_le_bytes());
    si[8..16].copy_from_slice(&2000i64.to_le_bytes());
    si[32..36].copy_from_slice(&spec.si_dos_flags.to_le_bytes());
    push_resident_attr(&mut rec, &mut cursor, ATTR_STANDARD_INFORMATION, &si);

    let utf16: Vec<u16> = spec.name.encode_utf16().collect();
    let mut fn_buf = vec![0u8; 66 + utf16.len() * 2];
    fn_buf[0..8].copy_from_slice(&spec.parent_frn.to_le_bytes());
    fn_buf[8..16].copy_from_slice(&900i64.to_le_bytes());
    fn_buf[16..24].copy_from_slice(&1900i64.to_le_bytes());
    fn_buf[56..60].copy_from_slice(&spec.fn_flags.to_le_bytes());
    fn_buf[64] = utf16.len() as u8;
    fn_buf[65] = 0x01;
    for (i, ch) in utf16.iter().enumerate() {
        fn_buf[66 + i * 2..66 + i * 2 + 2].copy_from_slice(&ch.to_le_bytes());
    }
    push_resident_attr(&mut rec, &mut cursor, ATTR_FILE_NAME, &fn_buf);

    if !spec.is_dir {
        let data_payload = vec![b'x'; spec.size.min(64) as usize];
        push_resident_attr(&mut rec, &mut cursor, ATTR_DATA, &data_payload);
    }

    rec[cursor..cursor + 4].copy_from_slice(&0xFFFFFFFFu32.to_le_bytes());
    seal_record_usa(&mut rec, 0x1337);
    rec
}

struct SliceReader<'a> {
    data: &'a [u8],
}

impl<'a> SliceReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data }
    }
}

impl BlockReader for SliceReader<'_> {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, std::io::Error> {
        let Ok(start) = usize::try_from(offset) else {
            return Ok(0);
        };
        if start >= self.data.len() {
            return Ok(0);
        }
        let avail = self.data.len() - start;
        let n = buf.len().min(avail);
        buf[..n].copy_from_slice(&self.data[start..start + n]);
        Ok(n)
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.data.len() as u64)
    }
}

struct TrackingReader<'a> {
    data: &'a [u8],
    reads: Mutex<Vec<(u64, usize)>>,
}

impl<'a> TrackingReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            reads: Mutex::new(Vec::new()),
        }
    }

    fn read_offsets(&self) -> Vec<(u64, usize)> {
        self.reads.lock().unwrap().clone()
    }
}

impl BlockReader for TrackingReader<'_> {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, std::io::Error> {
        self.reads.lock().unwrap().push((offset, buf.len()));
        if offset as usize >= self.data.len() {
            return Ok(0);
        }
        let avail = self.data.len() - offset as usize;
        let n = buf.len().min(avail);
        buf[..n].copy_from_slice(&self.data[offset as usize..offset as usize + n]);
        Ok(n)
    }
}

struct StreamingReader<'a> {
    data: &'a [u8],
}

impl BlockReader for StreamingReader<'_> {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, std::io::Error> {
        if offset as usize >= self.data.len() {
            return Ok(0);
        }
        let avail = self.data.len() - offset as usize;
        let n = buf.len().min(avail);
        buf[..n].copy_from_slice(&self.data[offset as usize..offset as usize + n]);
        Ok(n)
    }
}

#[test]
fn volume_image_skips_bitmap_zero_chunks_and_extracts_hidden_system_flags() {
    let mft_lcn: usize = 4;
    let mft_offset = mft_lcn * 4096;
    let total_clusters = 64;
    let mut disk = vec![0u8; total_clusters * 4096];

    disk[3..11].copy_from_slice(b"NTFS    ");
    disk[0x0B..0x0D].copy_from_slice(&(SECTOR_SIZE as u16).to_le_bytes());
    disk[0x0D] = 8;
    disk[0x40] = 0xF6;
    disk[0x30..0x38].copy_from_slice(&(mft_lcn as i64).to_le_bytes());

    let mut rec0 = vec![0u8; RECORD_SIZE];
    rec0[0..4].copy_from_slice(b"FILE");
    rec0[0x14..0x16].copy_from_slice(&56u16.to_le_bytes());
    rec0[0x16..0x18].copy_from_slice(&1u16.to_le_bytes());
    let mut cursor = 56usize;
    push_non_resident_runlist_attr(
        &mut rec0,
        &mut cursor,
        ATTR_DATA,
        (64 * RECORD_SIZE) as u64,
        &[0x11, 0x10, 0x04, 0x00],
    );
    push_non_resident_runlist_attr(
        &mut rec0,
        &mut cursor,
        ATTR_BITMAP,
        8,
        &[0x11, 0x01, 0x02, 0x00],
    );
    rec0[cursor..cursor + 4].copy_from_slice(&0xFFFFFFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0xAA55);
    disk[mft_offset..mft_offset + RECORD_SIZE].copy_from_slice(&rec0);

    let bitmap_offset = 2 * 4096;
    disk[bitmap_offset] = 0b0010_0001;
    disk[bitmap_offset + 3] = 0b0000_0011;
    disk[bitmap_offset + 7] = 0b0001_0000;

    let rec5 = build_file_record(FileRecordSpec {
        rec_num: 5,
        seq: 5,
        is_dir: true,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: ".",
        size: 0,
    });
    disk[mft_offset + 5 * RECORD_SIZE..mft_offset + 6 * RECORD_SIZE].copy_from_slice(&rec5);

    let rec24 = build_file_record(FileRecordSpec {
        rec_num: 24,
        seq: 1,
        is_dir: false,
        si_dos_flags: WIN32_ATTR_HIDDEN | WIN32_ATTR_READONLY,
        fn_flags: 0,
        parent_frn: 5,
        name: "secret.txt",
        size: 42,
    });
    disk[mft_offset + 24 * RECORD_SIZE..mft_offset + 25 * RECORD_SIZE].copy_from_slice(&rec24);

    let rec25 = build_file_record(FileRecordSpec {
        rec_num: 25,
        seq: 1,
        is_dir: true,
        si_dos_flags: WIN32_ATTR_SYSTEM | WIN32_ATTR_ARCHIVE,
        fn_flags: 0,
        parent_frn: 5,
        name: "System Volume Information",
        size: 0,
    });
    disk[mft_offset + 25 * RECORD_SIZE..mft_offset + 26 * RECORD_SIZE].copy_from_slice(&rec25);

    let rec26_stale = build_file_record(FileRecordSpec {
        rec_num: 26,
        seq: 9,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "deleted-ghost.txt",
        size: 12,
    });
    disk[mft_offset + 26 * RECORD_SIZE..mft_offset + 27 * RECORD_SIZE]
        .copy_from_slice(&rec26_stale);

    let rec60 = build_file_record(FileRecordSpec {
        rec_num: 60,
        seq: 1,
        is_dir: false,
        si_dos_flags: WIN32_ATTR_ARCHIVE,
        fn_flags: 0,
        parent_frn: 5,
        name: "tail.log",
        size: 7,
    });
    disk[mft_offset + 60 * RECORD_SIZE..mft_offset + 61 * RECORD_SIZE].copy_from_slice(&rec60);

    let mut reader = TrackingReader::new(&disk);
    let result = scan_mft_from_reader(
        &mut reader,
        MftScanOptions {
            chunk_records: 8,
            skip_system_records: true,
        },
    )
    .expect("scan synthetic volume");

    let names: Vec<&str> = result.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["secret.txt", "System Volume Information", "tail.log"]
    );

    let secret = &result.items[0];
    assert_eq!(
        secret.flags & (FLAG_HIDDEN | FLAG_READONLY),
        FLAG_HIDDEN | FLAG_READONLY
    );
    assert_eq!(secret.size, 42);

    let sysdir = &result.items[1];
    assert_eq!(
        sysdir.flags & (FLAG_DIRECTORY | FLAG_SYSTEM | FLAG_ARCHIVE),
        FLAG_DIRECTORY | FLAG_SYSTEM | FLAG_ARCHIVE
    );

    assert!(result.stats.bitmap_skipped_records >= 30);

    let offsets = reader.read_offsets();
    let chunk4_off = (mft_offset + 32 * RECORD_SIZE) as u64;
    let chunk5_off = (mft_offset + 40 * RECORD_SIZE) as u64;
    let chunk6_off = (mft_offset + 48 * RECORD_SIZE) as u64;
    assert!(!offsets.iter().any(|(o, _)| *o == chunk4_off));
    assert!(!offsets.iter().any(|(o, _)| *o == chunk5_off));
    assert!(!offsets.iter().any(|(o, _)| *o == chunk6_off));
}

#[test]
fn standalone_mft_image_and_file_build_without_boot_sector() {
    let mut mft_bytes = vec![0u8; 26 * RECORD_SIZE];
    let mut rec0 = vec![0u8; RECORD_SIZE];
    rec0[0..4].copy_from_slice(b"FILE");
    rec0[0x14..0x16].copy_from_slice(&56u16.to_le_bytes());
    rec0[0x16..0x18].copy_from_slice(&1u16.to_le_bytes());
    rec0[0x1C..0x20].copy_from_slice(&(RECORD_SIZE as u32).to_le_bytes());
    let mut cursor = 56usize;
    let bitmap = [0b0000_0001u8, 0, 0, 0b0000_0010u8];
    push_resident_attr(&mut rec0, &mut cursor, ATTR_BITMAP, &bitmap);
    rec0[cursor..cursor + 4].copy_from_slice(&0xFFFFFFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0x0042);
    mft_bytes[0..RECORD_SIZE].copy_from_slice(&rec0);

    let rec24_ignored = build_file_record(FileRecordSpec {
        rec_num: 24,
        seq: 1,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "ignored.txt",
        size: 1,
    });
    mft_bytes[24 * RECORD_SIZE..25 * RECORD_SIZE].copy_from_slice(&rec24_ignored);
    let rec25 = build_file_record(FileRecordSpec {
        rec_num: 25,
        seq: 2,
        is_dir: false,
        si_dos_flags: WIN32_ATTR_HIDDEN | WIN32_ATTR_SYSTEM,
        fn_flags: 0,
        parent_frn: 5,
        name: "kept.sys",
        size: 64,
    });
    mft_bytes[25 * RECORD_SIZE..26 * RECORD_SIZE].copy_from_slice(&rec25);

    let mut slice_reader = SliceReader::new(&mft_bytes);
    let from_slice = scan_mft_from_reader(&mut slice_reader, MftScanOptions::default())
        .expect("standalone slice image");
    assert_eq!(from_slice.items.len(), 1);
    assert!(from_slice.stats.is_complete());
    assert_eq!(from_slice.items[0].name, "kept.sys");
    assert_eq!(
        from_slice.items[0].flags & (FLAG_HIDDEN | FLAG_SYSTEM),
        FLAG_HIDDEN | FLAG_SYSTEM
    );

    let tmp = tempfile::NamedTempFile::new().expect("temp mft image");
    std::fs::write(tmp.path(), &mft_bytes).expect("write image");
    let from_file = scan_mft_from_file(tmp.path(), MftScanOptions::default()).expect("scan file");
    assert_eq!(from_file.items.len(), 1);
    assert_eq!(from_file.items[0].frn, from_slice.items[0].frn);
}

#[test]
fn corrupt_records_are_counted_while_valid_neighbours_survive() {
    let mut mft_bytes = vec![0u8; 27 * RECORD_SIZE];
    let mut rec0 = vec![0u8; RECORD_SIZE];
    rec0[0..4].copy_from_slice(b"FILE");
    rec0[0x14..0x16].copy_from_slice(&56u16.to_le_bytes());
    rec0[0x16..0x18].copy_from_slice(&1u16.to_le_bytes());
    let mut cursor = 56usize;
    let bitmap = [0b0000_0001u8, 0, 0, 0b0000_0110u8];
    push_resident_attr(&mut rec0, &mut cursor, ATTR_BITMAP, &bitmap);
    rec0[cursor..cursor + 4].copy_from_slice(&0xFFFFFFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0x0042);
    mft_bytes[0..RECORD_SIZE].copy_from_slice(&rec0);

    let kept = build_file_record(FileRecordSpec {
        rec_num: 25,
        seq: 1,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "kept.txt",
        size: 8,
    });
    mft_bytes[25 * RECORD_SIZE..26 * RECORD_SIZE].copy_from_slice(&kept);

    let mut corrupt = build_file_record(FileRecordSpec {
        rec_num: 26,
        seq: 1,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "corrupt.txt",
        size: 4,
    });
    corrupt[60..64].copy_from_slice(&u32::MAX.to_le_bytes());
    mft_bytes[26 * RECORD_SIZE..27 * RECORD_SIZE].copy_from_slice(&corrupt);

    let mut reader = SliceReader::new(&mft_bytes);
    let result = scan_mft_from_reader(&mut reader, MftScanOptions::default())
        .expect("scan must tolerate one corrupt record");

    let names: Vec<&str> = result.items.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, vec!["kept.txt"]);
    assert_eq!(result.stats.corrupt_records, 1);
    assert!(!result.stats.is_complete());
}

#[test]
fn in_use_records_without_a_valid_file_name_are_counted_as_corrupt() {
    let mut mft_bytes = vec![0u8; 27 * RECORD_SIZE];
    let mut rec0 = vec![0u8; RECORD_SIZE];
    rec0[0..4].copy_from_slice(b"FILE");
    rec0[0x14..0x16].copy_from_slice(&56u16.to_le_bytes());
    rec0[0x16..0x18].copy_from_slice(&1u16.to_le_bytes());
    let mut cursor = 56usize;
    let bitmap = [0b0000_0001u8, 0, 0, 0b0000_0010u8];
    push_resident_attr(&mut rec0, &mut cursor, ATTR_BITMAP, &bitmap);
    rec0[cursor..cursor + 4].copy_from_slice(&0xFFFFFFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0x0042);
    mft_bytes[0..RECORD_SIZE].copy_from_slice(&rec0);

    let mut missing_name = build_file_record(FileRecordSpec {
        rec_num: 25,
        seq: 1,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "missing.txt",
        size: 4,
    });
    let file_name_attr = 56 + 72;
    missing_name[file_name_attr + 20..file_name_attr + 22].copy_from_slice(&u16::MAX.to_le_bytes());
    mft_bytes[25 * RECORD_SIZE..26 * RECORD_SIZE].copy_from_slice(&missing_name);

    let mut reader = SliceReader::new(&mft_bytes);
    let result = scan_mft_from_reader(&mut reader, MftScanOptions::default())
        .expect("scan must tolerate a missing file name");

    assert!(result.items.is_empty());
    assert_eq!(result.stats.corrupt_records, 1);
    assert!(!result.stats.is_complete());
}

#[test]
fn extension_records_do_not_make_the_scan_incomplete() {
    let mut mft_bytes = vec![0u8; 26 * RECORD_SIZE];
    let mut rec0 = vec![0u8; RECORD_SIZE];
    rec0[0..4].copy_from_slice(b"FILE");
    rec0[0x14..0x16].copy_from_slice(&56u16.to_le_bytes());
    rec0[0x16..0x18].copy_from_slice(&1u16.to_le_bytes());
    let mut cursor = 56usize;
    push_resident_attr(&mut rec0, &mut cursor, ATTR_BITMAP, &[0, 0, 0, 0b0000_0010]);
    rec0[cursor..cursor + 4].copy_from_slice(&0xFFFFFFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0x0042);
    mft_bytes[0..RECORD_SIZE].copy_from_slice(&rec0);

    let mut extension = build_file_record(FileRecordSpec {
        rec_num: 25,
        seq: 1,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "extension.txt",
        size: 4,
    });
    extension[0x20..0x28].copy_from_slice(&5u64.to_le_bytes());
    mft_bytes[25 * RECORD_SIZE..26 * RECORD_SIZE].copy_from_slice(&extension);

    let mut reader = SliceReader::new(&mft_bytes);
    let result = scan_mft_from_reader(&mut reader, MftScanOptions::default())
        .expect("scan extension records");

    assert!(result.items.is_empty());
    assert_eq!(result.stats.corrupt_records, 0);
    assert!(result.stats.is_complete());
}

#[test]
fn dos_only_records_use_the_short_name_without_becoming_corrupt() {
    let mut mft_bytes = vec![0u8; 26 * RECORD_SIZE];
    let mut rec0 = vec![0u8; RECORD_SIZE];
    rec0[0..4].copy_from_slice(b"FILE");
    rec0[0x14..0x16].copy_from_slice(&56u16.to_le_bytes());
    rec0[0x16..0x18].copy_from_slice(&1u16.to_le_bytes());
    let mut cursor = 56usize;
    push_resident_attr(&mut rec0, &mut cursor, ATTR_BITMAP, &[0, 0, 0, 0b0000_0010]);
    rec0[cursor..cursor + 4].copy_from_slice(&0xFFFFFFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0x0042);
    mft_bytes[0..RECORD_SIZE].copy_from_slice(&rec0);

    let mut dos_only = build_file_record(FileRecordSpec {
        rec_num: 25,
        seq: 1,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "DOSNAME.TXT",
        size: 4,
    });
    dos_only[56 + 72 + 24 + 65] = NAMESPACE_DOS;
    mft_bytes[25 * RECORD_SIZE..26 * RECORD_SIZE].copy_from_slice(&dos_only);

    let mut reader = SliceReader::new(&mft_bytes);
    let result = scan_mft_from_reader(&mut reader, MftScanOptions::default())
        .expect("scan a DOS-only record");

    assert_eq!(result.items.len(), 1);
    assert_eq!(result.items[0].name, "DOSNAME.TXT");
    assert_eq!(result.stats.corrupt_records, 0);
    assert!(result.stats.is_complete());
}

#[test]
fn standalone_stream_without_byte_len_treats_bitmap_padding_as_complete() {
    let mut mft_bytes = vec![0u8; 26 * RECORD_SIZE];
    let mut rec0 = vec![0u8; RECORD_SIZE];
    rec0[0..4].copy_from_slice(b"FILE");
    rec0[0x14..0x16].copy_from_slice(&56u16.to_le_bytes());
    rec0[0x16..0x18].copy_from_slice(&1u16.to_le_bytes());
    let mut cursor = 56usize;
    push_resident_attr(&mut rec0, &mut cursor, ATTR_BITMAP, &[0, 0, 0, 0b0000_0010]);
    rec0[cursor..cursor + 4].copy_from_slice(&0xFFFFFFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0x0042);
    mft_bytes[0..RECORD_SIZE].copy_from_slice(&rec0);

    let kept = build_file_record(FileRecordSpec {
        rec_num: 25,
        seq: 1,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "kept.txt",
        size: 4,
    });
    mft_bytes[25 * RECORD_SIZE..26 * RECORD_SIZE].copy_from_slice(&kept);

    let mut reader = StreamingReader { data: &mft_bytes };
    let result = scan_mft_from_reader(&mut reader, MftScanOptions::default())
        .expect("scan a stream without a known byte length");

    assert_eq!(result.items.len(), 1);
    assert_eq!(result.items[0].name, "kept.txt");
    assert_eq!(result.stats.truncated_records, 0);
    assert!(result.stats.is_complete());
}

#[test]
fn standalone_mft_with_a_partial_trailing_record_is_incomplete() {
    let mut mft_bytes = vec![0u8; 26 * RECORD_SIZE];
    let mut rec0 = vec![0u8; RECORD_SIZE];
    rec0[0..4].copy_from_slice(b"FILE");
    rec0[0x14..0x16].copy_from_slice(&56u16.to_le_bytes());
    rec0[0x16..0x18].copy_from_slice(&1u16.to_le_bytes());
    let mut cursor = 56usize;
    push_resident_attr(&mut rec0, &mut cursor, ATTR_BITMAP, &[0, 0, 0, 0b0000_0001]);
    rec0[cursor..cursor + 4].copy_from_slice(&0xFFFFFFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0x0042);
    mft_bytes[0..RECORD_SIZE].copy_from_slice(&rec0);

    let kept = build_file_record(FileRecordSpec {
        rec_num: 24,
        seq: 1,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "kept.txt",
        size: 4,
    });
    mft_bytes[24 * RECORD_SIZE..25 * RECORD_SIZE].copy_from_slice(&kept);
    mft_bytes.extend_from_slice(&[0x5A; 117]);

    let mut reader = SliceReader::new(&mft_bytes);
    let result = scan_mft_from_reader(&mut reader, MftScanOptions::default())
        .expect("scan standalone MFT with trailing bytes");

    assert_eq!(
        result.items.len(),
        1,
        "items={:?}, stats={:?}",
        result
            .items
            .iter()
            .map(|item| &item.name)
            .collect::<Vec<_>>(),
        result.stats
    );
    assert_eq!(result.items[0].name, "kept.txt");
    assert_eq!(result.stats.truncated_records, 1);
    assert!(!result.stats.is_complete());
}

#[test]
fn volume_scan_short_reads_are_reported_as_truncated() {
    let mft_lcn: usize = 4;
    let mft_offset = mft_lcn * 4096;
    let mut disk = vec![0u8; mft_offset + 25 * RECORD_SIZE];

    disk[3..11].copy_from_slice(b"NTFS    ");
    disk[0x0B..0x0D].copy_from_slice(&(SECTOR_SIZE as u16).to_le_bytes());
    disk[0x0D] = 8;
    disk[0x40] = 0xF6;
    disk[0x30..0x38].copy_from_slice(&(mft_lcn as i64).to_le_bytes());

    let mut rec0 = vec![0u8; RECORD_SIZE];
    rec0[0..4].copy_from_slice(b"FILE");
    rec0[0x14..0x16].copy_from_slice(&56u16.to_le_bytes());
    rec0[0x16..0x18].copy_from_slice(&1u16.to_le_bytes());
    let mut cursor = 56usize;
    push_non_resident_runlist_attr(
        &mut rec0,
        &mut cursor,
        ATTR_DATA,
        (64 * RECORD_SIZE) as u64,
        &[0x11, 0x10, 0x04, 0x00],
    );
    push_non_resident_runlist_attr(
        &mut rec0,
        &mut cursor,
        ATTR_BITMAP,
        8,
        &[0x11, 0x01, 0x02, 0x00],
    );
    rec0[cursor..cursor + 4].copy_from_slice(&0xFFFFFFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0xAA55);
    disk[mft_offset..mft_offset + RECORD_SIZE].copy_from_slice(&rec0);

    let bitmap_offset = 2 * 4096;
    disk[bitmap_offset + 3] = 0b0000_0001;

    let kept = build_file_record(FileRecordSpec {
        rec_num: 24,
        seq: 1,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "kept.txt",
        size: 4,
    });
    disk[mft_offset + 24 * RECORD_SIZE..mft_offset + 25 * RECORD_SIZE].copy_from_slice(&kept);

    let mut reader = SliceReader::new(&disk);
    let result = scan_mft_from_reader(
        &mut reader,
        MftScanOptions {
            chunk_records: 8,
            skip_system_records: true,
        },
    )
    .expect("scan short volume image");

    assert_eq!(
        result.items.len(),
        1,
        "items={:?}, stats={:?}",
        result
            .items
            .iter()
            .map(|item| &item.name)
            .collect::<Vec<_>>(),
        result.stats
    );
    assert_eq!(result.items[0].name, "kept.txt");
    assert!(result.stats.truncated_records > 0);
    assert!(!result.stats.is_complete());
}

#[test]
fn volume_scan_reports_records_missing_from_the_declared_runlist() {
    let mft_lcn: usize = 4;
    let mft_offset = mft_lcn * 4096;
    let mut disk = vec![0u8; mft_offset + 32 * RECORD_SIZE];

    disk[3..11].copy_from_slice(b"NTFS    ");
    disk[0x0B..0x0D].copy_from_slice(&(SECTOR_SIZE as u16).to_le_bytes());
    disk[0x0D] = 8;
    disk[0x40] = 0xF6;
    disk[0x30..0x38].copy_from_slice(&(mft_lcn as i64).to_le_bytes());

    let mut rec0 = vec![0u8; RECORD_SIZE];
    rec0[0..4].copy_from_slice(b"FILE");
    rec0[0x14..0x16].copy_from_slice(&56u16.to_le_bytes());
    rec0[0x16..0x18].copy_from_slice(&1u16.to_le_bytes());
    let mut cursor = 56usize;
    push_non_resident_runlist_attr(
        &mut rec0,
        &mut cursor,
        ATTR_DATA,
        (64 * RECORD_SIZE) as u64,
        &[0x11, 0x08, 0x04, 0x00],
    );
    push_resident_attr(&mut rec0, &mut cursor, ATTR_BITMAP, &[0, 0, 0, 0b0000_0001]);
    rec0[cursor..cursor + 4].copy_from_slice(&0xFFFFFFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0xAA55);
    disk[mft_offset..mft_offset + RECORD_SIZE].copy_from_slice(&rec0);

    let kept = build_file_record(FileRecordSpec {
        rec_num: 24,
        seq: 1,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "kept.txt",
        size: 4,
    });
    disk[mft_offset + 24 * RECORD_SIZE..mft_offset + 25 * RECORD_SIZE].copy_from_slice(&kept);

    let mut reader = SliceReader::new(&disk);
    let result = scan_mft_from_reader(&mut reader, MftScanOptions::default())
        .expect("scan volume with a short runlist");

    assert_eq!(result.items.len(), 1);
    assert_eq!(result.items[0].name, "kept.txt");
    assert_eq!(result.stats.truncated_records, 32);
    assert!(!result.stats.is_complete());
}

#[test]
fn volume_identity_parses_multi_sz_and_enumerates_real_guids() {
    let raw: Vec<u16> = "C:\\\0C:\\Mounts\\Data\\\0\0".encode_utf16().collect();
    assert_eq!(
        parse_volume_path_names(&raw),
        vec!["C:\\".to_string(), "C:\\Mounts\\Data\\".to_string()]
    );

    let vols = enumerate_volumes();
    assert!(!vols.is_empty());
    #[cfg(windows)]
    {
        for vol in &vols {
            assert!(
                vol.volume_guid.starts_with(r"\\?\Volume{"),
                "expected real Win32 Volume GUID, got {:?}",
                vol.volume_guid
            );
            assert!(!vol.mount_point.is_empty());
        }
        assert!(vols.iter().any(|v| v.drive_letter == Some('C')));
    }
}

fn push_attr_list_entry(out: &mut Vec<u8>, attr_type: u32, starting_vcn: u64, mft_ref: u64) {
    let mut entry = [0u8; 32];
    entry[0..4].copy_from_slice(&attr_type.to_le_bytes());
    entry[4..6].copy_from_slice(&32u16.to_le_bytes());
    entry[8..16].copy_from_slice(&starting_vcn.to_le_bytes());
    entry[16..24].copy_from_slice(&mft_ref.to_le_bytes());
    out.extend_from_slice(&entry);
}

fn push_non_resident_extent_attr(
    rec: &mut [u8],
    cursor: &mut usize,
    type_id: u32,
    lowest_vcn: u64,
    highest_vcn: u64,
    real_size: u64,
    runlist: &[u8],
) {
    let total_len = ((64 + runlist.len() + 7) & !7).max(72);
    let pos = *cursor;
    rec[pos..pos + 4].copy_from_slice(&type_id.to_le_bytes());
    rec[pos + 4..pos + 8].copy_from_slice(&(total_len as u32).to_le_bytes());
    rec[pos + 8] = 1;
    rec[pos + 16..pos + 24].copy_from_slice(&lowest_vcn.to_le_bytes());
    rec[pos + 24..pos + 32].copy_from_slice(&highest_vcn.to_le_bytes());
    rec[pos + 32..pos + 34].copy_from_slice(&64u16.to_le_bytes());
    rec[pos + 40..pos + 48].copy_from_slice(&real_size.to_le_bytes());
    rec[pos + 48..pos + 56].copy_from_slice(&real_size.to_le_bytes());
    rec[pos + 64..pos + 64 + runlist.len()].copy_from_slice(runlist);
    *cursor += total_len;
}

fn init_mft_base_header(rec: &mut [u8], seq: u16, base_ref: u64, is_dir: bool) -> usize {
    rec[0..4].copy_from_slice(b"FILE");
    rec[0x10..0x12].copy_from_slice(&seq.to_le_bytes());
    rec[0x14..0x16].copy_from_slice(&56u16.to_le_bytes());
    let flags = 0x0001u16 | if is_dir { 0x0002 } else { 0 };
    rec[0x16..0x18].copy_from_slice(&flags.to_le_bytes());
    rec[0x1C..0x20].copy_from_slice(&(RECORD_SIZE as u32).to_le_bytes());
    rec[0x20..0x28].copy_from_slice(&base_ref.to_le_bytes());
    56usize
}

fn encode_utf16_file_name_payload(
    parent_frn: u64,
    flags: u32,
    name: &str,
    namespace: u8,
) -> Vec<u8> {
    let utf16: Vec<u16> = name.encode_utf16().collect();
    let mut fn_buf = vec![0u8; 66 + utf16.len() * 2];
    fn_buf[0..8].copy_from_slice(&parent_frn.to_le_bytes());
    fn_buf[8..16].copy_from_slice(&900i64.to_le_bytes());
    fn_buf[16..24].copy_from_slice(&1900i64.to_le_bytes());
    fn_buf[56..60].copy_from_slice(&flags.to_le_bytes());
    fn_buf[64] = utf16.len() as u8;
    fn_buf[65] = namespace;
    for (i, ch) in utf16.iter().enumerate() {
        fn_buf[66 + i * 2..66 + i * 2 + 2].copy_from_slice(&ch.to_le_bytes());
    }
    fn_buf
}

#[test]
fn volume_scan_follows_mft_record0_attribute_list_and_extension_data_runs() {
    let cluster_size = 4096usize;
    let first_mft_lcn = 4usize;
    let ext_mft_lcn = 14usize;
    let attr_list_lcn = 12usize;
    let bitmap_lcn = 13usize;
    let mut disk = vec![0u8; 24 * cluster_size];

    disk[3..11].copy_from_slice(b"NTFS    ");
    disk[0x0B..0x0D].copy_from_slice(&(SECTOR_SIZE as u16).to_le_bytes());
    disk[0x0D] = 8;
    disk[0x40] = 0xF6;
    disk[0x30..0x38].copy_from_slice(&(first_mft_lcn as i64).to_le_bytes());

    let mut attr_list = Vec::new();
    push_attr_list_entry(&mut attr_list, ATTR_DATA, 0, 0);
    push_attr_list_entry(&mut attr_list, ATTR_DATA, 8, (1u64 << 48) | 15);
    push_attr_list_entry(&mut attr_list, ATTR_BITMAP, 0, (1u64 << 48) | 15);
    disk[attr_list_lcn * cluster_size..attr_list_lcn * cluster_size + attr_list.len()]
        .copy_from_slice(&attr_list);

    let mut rec0 = vec![0u8; RECORD_SIZE];
    let mut cursor0 = init_mft_base_header(&mut rec0, 1, 0, false);
    push_non_resident_extent_attr(
        &mut rec0,
        &mut cursor0,
        ATTR_ATTRIBUTE_LIST,
        0,
        0,
        attr_list.len() as u64,
        &[0x11, 0x01, attr_list_lcn as u8, 0x00],
    );
    push_non_resident_extent_attr(
        &mut rec0,
        &mut cursor0,
        ATTR_DATA,
        0,
        7,
        (48 * RECORD_SIZE) as u64,
        &[0x11, 0x08, first_mft_lcn as u8, 0x00],
    );
    rec0[cursor0..cursor0 + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0x0001);
    disk[first_mft_lcn * cluster_size..first_mft_lcn * cluster_size + RECORD_SIZE]
        .copy_from_slice(&rec0);

    let mut rec15 = vec![0u8; RECORD_SIZE];
    let mut cursor15 = init_mft_base_header(&mut rec15, 1, 1u64 << 48, false);
    push_non_resident_extent_attr(
        &mut rec15,
        &mut cursor15,
        ATTR_DATA,
        8,
        11,
        0,
        &[0x11, 0x04, ext_mft_lcn as u8, 0x00],
    );
    push_non_resident_extent_attr(
        &mut rec15,
        &mut cursor15,
        ATTR_BITMAP,
        0,
        0,
        6,
        &[0x11, 0x01, bitmap_lcn as u8, 0x00],
    );
    rec15[cursor15..cursor15 + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    seal_record_usa(&mut rec15, 0x0002);
    let rec15_off = first_mft_lcn * cluster_size + 15 * RECORD_SIZE;
    disk[rec15_off..rec15_off + RECORD_SIZE].copy_from_slice(&rec15);

    let mut bitmap = [0u8; 6];
    bitmap[0] = 0b0000_0001;
    bitmap[1] = 0b1000_0000;
    bitmap[3] = 0b0000_0001;
    bitmap[4] = 0b0000_0100;
    disk[bitmap_lcn * cluster_size..bitmap_lcn * cluster_size + 6].copy_from_slice(&bitmap);

    let first_ext_file = build_file_record(FileRecordSpec {
        rec_num: 24,
        seq: 1,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "first-extent.txt",
        size: 10,
    });
    let rec24_off = first_mft_lcn * cluster_size + 24 * RECORD_SIZE;
    disk[rec24_off..rec24_off + RECORD_SIZE].copy_from_slice(&first_ext_file);

    let second_ext_file = build_file_record(FileRecordSpec {
        rec_num: 34,
        seq: 1,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "second-extent.txt",
        size: 20,
    });
    let rec34_off = ext_mft_lcn * cluster_size + 2 * RECORD_SIZE;
    disk[rec34_off..rec34_off + RECORD_SIZE].copy_from_slice(&second_ext_file);

    let mut reader = SliceReader::new(&disk);
    let result = scan_mft_from_reader(&mut reader, MftScanOptions::default())
        .expect("volume scan with Record 0 $ATTRIBUTE_LIST must succeed");

    let names: Vec<&str> = result.items.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, vec!["first-extent.txt", "second-extent.txt"]);
    assert_eq!(result.stats.corrupt_records, 0);
    assert_eq!(result.stats.truncated_records, 0);
    assert!(result.stats.is_complete());
}

#[test]
fn base_and_extension_records_merge_file_names_and_keep_vcn0_size() {
    let mut mft_bytes = vec![0u8; 28 * RECORD_SIZE];
    let mut rec0 = vec![0u8; RECORD_SIZE];
    let mut cursor0 = init_mft_base_header(&mut rec0, 1, 0, false);
    push_resident_attr(
        &mut rec0,
        &mut cursor0,
        ATTR_BITMAP,
        &[0b0000_0001, 0, 0, 0b0000_0111],
    );
    rec0[cursor0..cursor0 + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0x0042);
    mft_bytes[0..RECORD_SIZE].copy_from_slice(&rec0);

    let mut ext_before = vec![0u8; RECORD_SIZE];
    let mut cur_ext = init_mft_base_header(&mut ext_before, 1, (3u64 << 48) | 26, false);
    let fn_ext = encode_utf16_file_name_payload(5, 0, "split-ext.bin", 0x01);
    push_resident_attr(&mut ext_before, &mut cur_ext, ATTR_FILE_NAME, &fn_ext);
    push_non_resident_extent_attr(
        &mut ext_before,
        &mut cur_ext,
        ATTR_DATA,
        4,
        7,
        0,
        &[0x11, 0x04, 0x08, 0x00],
    );
    ext_before[cur_ext..cur_ext + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    seal_record_usa(&mut ext_before, 0x0043);
    mft_bytes[24 * RECORD_SIZE..25 * RECORD_SIZE].copy_from_slice(&ext_before);

    let mut ext_data = vec![0u8; RECORD_SIZE];
    let mut cur_data = init_mft_base_header(&mut ext_data, 1, (3u64 << 48) | 26, false);
    push_non_resident_extent_attr(
        &mut ext_data,
        &mut cur_data,
        ATTR_DATA,
        0,
        3,
        65_536,
        &[0x11, 0x04, 0x04, 0x00],
    );
    ext_data[cur_data..cur_data + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    seal_record_usa(&mut ext_data, 0x0044);
    mft_bytes[25 * RECORD_SIZE..26 * RECORD_SIZE].copy_from_slice(&ext_data);

    let mut base = vec![0u8; RECORD_SIZE];
    let mut cur_base = init_mft_base_header(&mut base, 3, 0, false);
    let mut si = [0u8; 48];
    si[0..8].copy_from_slice(&123i64.to_le_bytes());
    si[8..16].copy_from_slice(&456i64.to_le_bytes());
    si[32..36].copy_from_slice(&WIN32_ATTR_ARCHIVE.to_le_bytes());
    push_resident_attr(&mut base, &mut cur_base, ATTR_STANDARD_INFORMATION, &si);
    let mut al = Vec::new();
    push_attr_list_entry(&mut al, ATTR_FILE_NAME, 0, (1u64 << 48) | 24);
    push_attr_list_entry(&mut al, ATTR_DATA, 0, (1u64 << 48) | 25);
    push_attr_list_entry(&mut al, ATTR_DATA, 4, (1u64 << 48) | 24);
    push_resident_attr(&mut base, &mut cur_base, ATTR_ATTRIBUTE_LIST, &al);
    push_non_resident_extent_attr(
        &mut base,
        &mut cur_base,
        ATTR_DATA,
        8,
        9,
        0,
        &[0x11, 0x02, 0x0C, 0x00],
    );
    base[cur_base..cur_base + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    seal_record_usa(&mut base, 0x0045);
    mft_bytes[26 * RECORD_SIZE..27 * RECORD_SIZE].copy_from_slice(&base);

    let mut reader = SliceReader::new(&mft_bytes);
    let result = scan_mft_from_reader(&mut reader, MftScanOptions::default())
        .expect("merged extension record scan must succeed");

    assert_eq!(result.items.len(), 1);
    assert_eq!(result.items[0].name, "split-ext.bin");
    assert_eq!(result.items[0].size, 65_536);
    assert_eq!(result.items[0].created_ts, 123);
    assert_eq!(result.items[0].modified_ts, 456);
    assert_eq!(result.items[0].flags, FLAG_ARCHIVE);
    assert_eq!(result.stats.corrupt_records, 0);
    assert!(result.stats.is_complete());
}

struct TornOnceReader {
    clean: Vec<u8>,
    torn_offset: u64,
    reads_at_torn: Mutex<usize>,
}

impl BlockReader for TornOnceReader {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, std::io::Error> {
        let start = offset as usize;
        if start >= self.clean.len() {
            return Ok(0);
        }
        let n = buf.len().min(self.clean.len() - start);
        buf[..n].copy_from_slice(&self.clean[start..start + n]);

        let end = offset.saturating_add(n as u64);
        if self.torn_offset >= offset && self.torn_offset + SECTOR_SIZE as u64 <= end {
            let mut count = self.reads_at_torn.lock().unwrap();
            if *count == 0 && buf.len() > RECORD_SIZE {
                let rel = (self.torn_offset - offset) as usize;
                buf[rel + 510] ^= 0xFF;
            }
            *count += 1;
        }
        Ok(n)
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.clean.len() as u64)
    }

    fn is_live(&self) -> bool {
        true
    }
}

#[test]
fn transient_torn_sector_read_recovers_via_single_record_retry() {
    let mut mft_bytes = vec![0u8; 26 * RECORD_SIZE];
    let mut rec0 = vec![0u8; RECORD_SIZE];
    let mut cursor0 = init_mft_base_header(&mut rec0, 1, 0, false);
    push_resident_attr(
        &mut rec0,
        &mut cursor0,
        ATTR_BITMAP,
        &[0b0000_0001, 0, 0, 0b0000_0010],
    );
    rec0[cursor0..cursor0 + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0x0042);
    mft_bytes[0..RECORD_SIZE].copy_from_slice(&rec0);

    let clean_rec = build_file_record(FileRecordSpec {
        rec_num: 25,
        seq: 1,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "healed.txt",
        size: 42,
    });
    mft_bytes[25 * RECORD_SIZE..26 * RECORD_SIZE].copy_from_slice(&clean_rec);

    let mut reader = TornOnceReader {
        clean: mft_bytes,
        torn_offset: (25 * RECORD_SIZE) as u64,
        reads_at_torn: Mutex::new(0),
    };
    let result = scan_mft_from_reader(&mut reader, MftScanOptions::default())
        .expect("single-record retry should heal transient tear");

    assert_eq!(result.items.len(), 1);
    assert_eq!(result.items[0].name, "healed.txt");
    assert_eq!(result.stats.corrupt_records, 0);
    assert!(result.stats.is_complete());
}

#[test]
fn record0_extension_with_zero_base_file_record_is_rejected() {
    let mft_lcn: usize = 4;
    let mft_offset = mft_lcn * 4096;
    let mut disk = vec![0u8; 32 * 4096];

    disk[3..11].copy_from_slice(b"NTFS    ");
    disk[0x0B..0x0D].copy_from_slice(&(SECTOR_SIZE as u16).to_le_bytes());
    disk[0x0D] = 8;
    disk[0x40] = 0xF6;
    disk[0x30..0x38].copy_from_slice(&(mft_lcn as i64).to_le_bytes());

    let mut rec0 = vec![0u8; RECORD_SIZE];
    let mut cur0 = init_mft_base_header(&mut rec0, 1, 0, false);
    push_non_resident_extent_attr(
        &mut rec0,
        &mut cur0,
        ATTR_DATA,
        0,
        1,
        (28 * RECORD_SIZE) as u64,
        &[0x11, 0x02, 0x04, 0x00],
    );
    let mut al = Vec::new();
    push_attr_list_entry(&mut al, ATTR_DATA, 0, 1u64 << 48);
    push_attr_list_entry(&mut al, ATTR_DATA, 2, (1u64 << 48) | 1);
    push_resident_attr(&mut rec0, &mut cur0, ATTR_ATTRIBUTE_LIST, &al);
    rec0[cur0..cur0 + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0x0050);
    disk[mft_offset..mft_offset + RECORD_SIZE].copy_from_slice(&rec0);

    let mut rogue = vec![0u8; RECORD_SIZE];
    let mut cur1 = init_mft_base_header(&mut rogue, 1, 0, false);
    push_non_resident_extent_attr(
        &mut rogue,
        &mut cur1,
        ATTR_DATA,
        2,
        4,
        0,
        &[0x11, 0x03, 0x08, 0x00],
    );
    rogue[cur1..cur1 + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    seal_record_usa(&mut rogue, 0x0051);
    disk[mft_offset + RECORD_SIZE..mft_offset + 2 * RECORD_SIZE].copy_from_slice(&rogue);

    let mut reader = SliceReader::new(&disk);
    let err = scan_mft_from_reader(&mut reader, MftScanOptions::default())
        .expect_err("stray base record referencing record 0 slot must be rejected");
    assert!(matches!(err, VolumeError::MissingMftDataAttribute));
}

struct CountingSingleReadReader {
    data: Vec<u8>,
    corrupt_start_offset: u64,
    corrupt_end_offset: u64,
    single_record_reads: usize,
}

impl BlockReader for CountingSingleReadReader {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, std::io::Error> {
        if buf.len() == RECORD_SIZE
            && offset >= self.corrupt_start_offset
            && offset < self.corrupt_end_offset
        {
            self.single_record_reads += 1;
        }
        let start = offset as usize;
        if start >= self.data.len() {
            return Ok(0);
        }
        let n = buf.len().min(self.data.len() - start);
        buf[..n].copy_from_slice(&self.data[start..start + n]);
        Ok(n)
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.data.len() as u64)
    }

    fn is_live(&self) -> bool {
        true
    }
}

#[test]
fn scan_caps_total_corrupt_record_retries_at_scan_budget() {
    let corrupt_count = MAX_SCAN_RECORD_RETRIES + 10;
    let first_corrupt = 24usize;
    let healthy_rec = first_corrupt + corrupt_count;
    let total_records = healthy_rec + 1;
    let mut mft_bytes = vec![0u8; total_records * RECORD_SIZE];

    let bitmap_bytes = total_records.div_ceil(8);
    let mut bitmap = vec![0u8; bitmap_bytes];
    bitmap[0] |= 0b0000_0001;
    for rec_num in first_corrupt..total_records {
        bitmap[rec_num / 8] |= 1u8 << (rec_num % 8);
    }

    let mut rec0 = vec![0u8; RECORD_SIZE];
    let mut cursor0 = init_mft_base_header(&mut rec0, 1, 0, false);
    push_resident_attr(&mut rec0, &mut cursor0, ATTR_BITMAP, &bitmap);
    rec0[cursor0..cursor0 + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    seal_record_usa(&mut rec0, 0x0046);
    mft_bytes[0..RECORD_SIZE].copy_from_slice(&rec0);

    for rec_num in first_corrupt..healthy_rec {
        let mut corrupt = vec![0u8; RECORD_SIZE];
        let _ = init_mft_base_header(&mut corrupt, 1, 0, false);
        seal_record_usa(&mut corrupt, 0x0047);
        corrupt[510] ^= 0xFF;
        mft_bytes[rec_num * RECORD_SIZE..(rec_num + 1) * RECORD_SIZE].copy_from_slice(&corrupt);
    }

    let clean_rec = build_file_record(FileRecordSpec {
        rec_num: healthy_rec as u32,
        seq: 1,
        is_dir: false,
        si_dos_flags: 0,
        fn_flags: 0,
        parent_frn: 5,
        name: "beyond-budget.txt",
        size: 128,
    });
    mft_bytes[healthy_rec * RECORD_SIZE..(healthy_rec + 1) * RECORD_SIZE]
        .copy_from_slice(&clean_rec);

    let mut reader = CountingSingleReadReader {
        data: mft_bytes,
        corrupt_start_offset: (first_corrupt * RECORD_SIZE) as u64,
        corrupt_end_offset: (healthy_rec * RECORD_SIZE) as u64,
        single_record_reads: 0,
    };
    let result = scan_mft_from_reader(
        &mut reader,
        MftScanOptions {
            chunk_records: 32,
            skip_system_records: true,
        },
    )
    .expect("scan must complete once single-record retry budget is exhausted");

    assert_eq!(result.stats.corrupt_records, corrupt_count as u64);
    assert_eq!(reader.single_record_reads, 128);
    assert_eq!(result.items.len(), 1);
    assert_eq!(result.items[0].name, "beyond-budget.txt");
}

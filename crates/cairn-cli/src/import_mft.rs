// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Offline `$MFT` import (IDX-10): parse an image file, build the compact record set, and
//! report or export the result. The command runs entirely locally and never contacts the
//! service, so verifying a standalone `$MFT` extract needs neither the installed service
//! nor administrator rights.

use crate::format::{write_io_result, write_json_output};
use cairn_core::DirectorySizeIndex;
use cairn_core::arena::NamePool;
use cairn_core::frn_index::FrnLookup;
use cairn_core::model::FileRecord;
use cairn_core::path_cache::DirectoryPathCache;
use cairn_ntfs::{ExtractedItem, FRN_RECORD_NUMBER_MASK, MftScanOptions, scan_mft_from_file};
use std::collections::HashSet;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::process::ExitCode;

/// `$MFT` record number of the volume root. The scan skips it with the other system records,
/// so items it parents stay `ROOT_PARENT` instead of counting as orphans.
const NTFS_ROOT_RECORD_NUMBER: u64 = 5;

/// Offline records carry no drive identity; this value must never reach the query engine or
/// the protocol layer.
const NO_VOLUME_ID: u16 = u16::MAX;

/// Extracted offline index plus the verification counters reported by `import-mft`.
struct OfflineIndex {
    records: Vec<FileRecord>,
    /// The parsed `$FILE_NAME` parent reference of every record, parallel to `records`.
    parent_frns: Vec<u64>,
    arena: NamePool,
    path_cache: DirectoryPathCache,
    stats: ImportStats,
}

#[derive(Default)]
struct ImportStats {
    extracted_items: usize,
    unique_frns: usize,
    files: usize,
    directories: usize,
    reparse_points: usize,
    root_items: usize,
    orphan_items: usize,
    total_file_bytes: u64,
    bitmap_skipped_records: u64,
}

impl OfflineIndex {
    /// Reconstructs the volume-relative path of one record under the image root.
    fn full_path_for(&self, index: u32) -> String {
        self.path_cache
            .get_full_path_for_root(&self.records, &self.arena, "\\", index)
    }
}

pub(super) fn run_import(
    image: &Path,
    export_csv: Option<&Path>,
    json: bool,
    out: &mut impl Write,
    err: &mut impl Write,
) -> ExitCode {
    let scanned = match scan_mft_from_file(image, MftScanOptions::default()) {
        Ok(scanned) => scanned,
        Err(error) => {
            let _ = writeln!(err, "Error reading {}: {error}", image.display());
            return ExitCode::from(1);
        }
    };

    let imported = build_offline_index(scanned.items, scanned.stats.bitmap_skipped_records);

    if let Some(csv_path) = export_csv
        && let Err(error) = export_records_csv(&imported, csv_path)
    {
        let _ = writeln!(err, "Error writing {}: {error}", csv_path.display());
        return ExitCode::from(1);
    }

    if json {
        write_json_output(&stats_json(&imported.stats, image), out, err)
    } else {
        write_stats_report(&imported.stats, image, out, err)
    }
}

/// Builds the record set the live volume index would hold from the same scan: arena-backed
/// names, resolved parent links, and recursively aggregated directory sizes.
fn build_offline_index(items: Vec<ExtractedItem>, bitmap_skipped_records: u64) -> OfflineIndex {
    let name_bytes: usize = items
        .iter()
        .map(|item| item.name.len().min(u16::MAX as usize))
        .sum();
    let mut records = Vec::with_capacity(items.len());
    let mut arena = NamePool::with_capacity(name_bytes);
    let mut frn_to_idx = FrnLookup::with_capacity(items.len());
    let mut parent_frns = Vec::with_capacity(items.len());

    for item in &items {
        let (name_offset, name_len, ext_offset) = arena.insert(&item.name);
        let index = records.len() as u32;
        records.push(FileRecord {
            frn: item.frn,
            parent_idx: FileRecord::ROOT_PARENT,
            name_offset,
            name_len,
            ext_offset,
            volume_id: NO_VOLUME_ID,
            flags: item.flags,
            size: item.size,
            modified_ts: item.modified_ts,
            created_ts: item.created_ts,
        });
        frn_to_idx.push(item.frn, index);
        parent_frns.push(item.parent_frn);
    }

    let mut root_items = 0usize;
    let mut orphan_items = 0usize;
    for (offset, &parent_frn) in parent_frns.iter().enumerate() {
        if let Some(parent_idx) = frn_to_idx.first(parent_frn) {
            records[offset].parent_idx = parent_idx;
        } else if parent_frn & FRN_RECORD_NUMBER_MASK == NTFS_ROOT_RECORD_NUMBER {
            root_items += 1;
        } else {
            orphan_items += 1;
        }
    }

    DirectorySizeIndex::apply_directory_sizes(&mut records, &arena);

    let unique_frns = items
        .iter()
        .map(|item| item.frn)
        .collect::<HashSet<_>>()
        .len();
    let files = items.iter().filter(|item| !item.is_dir).count();
    let directories = items.iter().filter(|item| item.is_dir).count();
    let reparse_points = items.iter().filter(|item| item.is_reparse_point).count();
    let total_file_bytes = items
        .iter()
        .filter(|item| !item.is_dir)
        .map(|item| item.size)
        .fold(0u64, u64::saturating_add);

    OfflineIndex {
        stats: ImportStats {
            extracted_items: items.len(),
            unique_frns,
            files,
            directories,
            reparse_points,
            root_items,
            orphan_items,
            total_file_bytes,
            bitmap_skipped_records,
        },
        records,
        parent_frns,
        arena,
        path_cache: DirectoryPathCache::default(),
    }
}

fn export_records_csv(imported: &OfflineIndex, csv_path: &Path) -> std::io::Result<()> {
    let mut writer = csv::Writer::from_writer(BufWriter::new(std::fs::File::create(csv_path)?));
    writer.write_record([
        "Name",
        "Path",
        "Frn",
        "ParentFrn",
        "IsDir",
        "Size",
        "Modified",
        "Created",
        "Reparse",
    ])?;
    for (index, record) in imported.records.iter().enumerate() {
        let name = imported.arena.get_name(record.name_offset, record.name_len);
        let path = imported.full_path_for(index as u32);
        // Names stay byte-exact so two exports of the same image diff cleanly; the csv writer
        // quotes whatever the raw value would otherwise break.
        writer.write_record([
            name,
            path.as_str(),
            &record.frn.to_string(),
            &imported.parent_frns[index].to_string(),
            &record.is_dir().to_string(),
            &record.size.to_string(),
            &record.modified_ts.to_string(),
            &record.created_ts.to_string(),
            &record.is_reparse_point().to_string(),
        ])?;
    }
    writer.flush()
}

fn stats_json(stats: &ImportStats, image: &Path) -> serde_json::Value {
    serde_json::json!({
        "image": image.display().to_string(),
        "extracted_items": stats.extracted_items,
        "unique_frns": stats.unique_frns,
        "files": stats.files,
        "directories": stats.directories,
        "reparse_points": stats.reparse_points,
        "root_items": stats.root_items,
        "orphan_items": stats.orphan_items,
        "total_file_bytes": stats.total_file_bytes,
        "bitmap_skipped_records": stats.bitmap_skipped_records,
    })
}

fn write_stats_report(
    stats: &ImportStats,
    image: &Path,
    out: &mut impl Write,
    err: &mut impl Write,
) -> ExitCode {
    let written = (|| -> std::io::Result<()> {
        let mut buf = BufWriter::new(out);
        writeln!(buf, "Image: {}", image.display())?;
        writeln!(
            buf,
            "Extracted items: {} (unique FRNs {})",
            stats.extracted_items, stats.unique_frns
        )?;
        writeln!(
            buf,
            "Files: {}  Directories: {}  Reparse points: {}",
            stats.files, stats.directories, stats.reparse_points
        )?;
        writeln!(
            buf,
            "Root-level items: {}  Orphaned items: {}",
            stats.root_items, stats.orphan_items
        )?;
        writeln!(buf, "Total file bytes: {}", stats.total_file_bytes)?;
        writeln!(
            buf,
            "Bitmap-skipped records: {}",
            stats.bitmap_skipped_records
        )?;
        buf.flush()
    })();
    write_io_result(written, err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cairn_ntfs::attribute::{
        ATTR_BITMAP, ATTR_DATA, ATTR_FILE_NAME, ATTR_STANDARD_INFORMATION,
    };

    const RECORD_SIZE: usize = 1024;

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

    /// The standalone-image layout reads the allocation bitmap from the first record's resident
    /// `$BITMAP`; this carrier record sits at record number 0, which the scan never parses.
    fn build_bitmap_carrier_record() -> Vec<u8> {
        let mut rec = vec![0u8; RECORD_SIZE];
        rec[0..4].copy_from_slice(b"FILE");
        rec[0x14..0x16].copy_from_slice(&56u16.to_le_bytes());
        rec[0x16..0x18].copy_from_slice(&1u16.to_le_bytes());
        rec[0x1C..0x20].copy_from_slice(&(RECORD_SIZE as u32).to_le_bytes());
        let mut cursor = 56usize;
        push_resident_attr(&mut rec, &mut cursor, ATTR_BITMAP, &[0, 0, 0, 0b0001_1111]);
        rec[cursor..cursor + 4].copy_from_slice(&0xFFFFFFFFu32.to_le_bytes());
        seal_record_usa(&mut rec, 0x1337);
        rec
    }

    struct RecordSpec<'a> {
        rec_num: u32,
        is_dir: bool,
        names: &'a [(&'a str, u64)],
        size: u64,
    }

    /// Real `$FILE_NAME` parent references carry the parent's sequence number in bits 48-63.
    fn parent_ref(record_number: u64) -> u64 {
        (1u64 << 48) | record_number
    }

    fn build_record(spec: RecordSpec<'_>) -> Vec<u8> {
        let mut rec = vec![0u8; RECORD_SIZE];
        rec[0..4].copy_from_slice(b"FILE");
        rec[0x10..0x12].copy_from_slice(&1u16.to_le_bytes());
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
        push_resident_attr(&mut rec, &mut cursor, ATTR_STANDARD_INFORMATION, &si);

        for (name, parent_frn) in spec.names {
            let utf16: Vec<u16> = name.encode_utf16().collect();
            let mut fn_buf = vec![0u8; 66 + utf16.len() * 2];
            fn_buf[0..8].copy_from_slice(&parent_frn.to_le_bytes());
            fn_buf[8..16].copy_from_slice(&900i64.to_le_bytes());
            fn_buf[16..24].copy_from_slice(&1900i64.to_le_bytes());
            fn_buf[64] = utf16.len() as u8;
            fn_buf[65] = 0x01;
            for (i, ch) in utf16.iter().enumerate() {
                fn_buf[66 + i * 2..66 + i * 2 + 2].copy_from_slice(&ch.to_le_bytes());
            }
            push_resident_attr(&mut rec, &mut cursor, ATTR_FILE_NAME, &fn_buf);
        }

        if !spec.is_dir {
            let payload = vec![b'x'; spec.size.min(64) as usize];
            push_resident_attr(&mut rec, &mut cursor, ATTR_DATA, &payload);
        }

        rec[cursor..cursor + 4].copy_from_slice(&0xFFFFFFFFu32.to_le_bytes());
        seal_record_usa(&mut rec, 0x1337);
        rec
    }

    /// A bitmap carrier at record 0 plus records 24-28: `24` is a directory at the volume root,
    /// `25` a file inside it, `26` a hard-linked file with one name under `24` and one under
    /// `27`, `27` an empty directory, and `28` a file whose parent reference points outside the
    /// image. Records 1-23 stay zero-filled.
    fn write_sample_image(dir: &Path) -> std::path::PathBuf {
        let records = [
            build_record(RecordSpec {
                rec_num: 24,
                is_dir: true,
                names: &[("docs", parent_ref(5))],
                size: 0,
            }),
            build_record(RecordSpec {
                rec_num: 25,
                is_dir: false,
                names: &[("notes.txt", parent_ref(24))],
                size: 40,
            }),
            build_record(RecordSpec {
                rec_num: 26,
                is_dir: false,
                names: &[
                    ("alias-a.bin", parent_ref(24)),
                    ("alias-b.bin", parent_ref(27)),
                ],
                size: 24,
            }),
            build_record(RecordSpec {
                rec_num: 27,
                is_dir: true,
                names: &[("empty", parent_ref(5))],
                size: 0,
            }),
            build_record(RecordSpec {
                rec_num: 28,
                is_dir: false,
                names: &[("orphan.log", parent_ref(999))],
                size: 8,
            }),
        ];
        let mut image = vec![0u8; 29 * RECORD_SIZE];
        image[0..RECORD_SIZE].copy_from_slice(&build_bitmap_carrier_record());
        for (offset, record) in records.iter().enumerate() {
            let base = (24 + offset) * RECORD_SIZE;
            image[base..base + RECORD_SIZE].copy_from_slice(record);
        }
        let image_path = dir.join("sample.mft");
        std::fs::write(&image_path, image).expect("write image");
        image_path
    }

    fn scanned_items(image: &Path) -> OfflineIndex {
        let scanned = scan_mft_from_file(image, MftScanOptions::default()).expect("scan image");
        build_offline_index(scanned.items, scanned.stats.bitmap_skipped_records)
    }

    fn record_index_by_name(imported: &OfflineIndex, name: &str) -> usize {
        imported
            .records
            .iter()
            .position(|record| imported.arena.get_name(record.name_offset, record.name_len) == name)
            .expect("record exists")
    }

    #[test]
    fn build_aggregates_directory_sizes_and_counts_orphans() {
        let dir = tempfile::tempdir().expect("temp dir");
        let image = write_sample_image(dir.path());

        let imported = scanned_items(&image);
        let stats = &imported.stats;

        assert_eq!(
            stats.extracted_items, 6,
            "hard links emit one item per name"
        );
        assert_eq!(stats.unique_frns, 5);
        assert_eq!(stats.files, 4);
        assert_eq!(stats.directories, 2);
        assert_eq!(stats.root_items, 2, "the skipped root record parents them");
        assert_eq!(stats.orphan_items, 1);
        assert_eq!(stats.total_file_bytes, 40 + 24 + 24 + 8);

        assert_eq!(
            imported.records[record_index_by_name(&imported, "docs")].size,
            40 + 24,
            "directory aggregates its children"
        );
        assert_eq!(
            imported.records[record_index_by_name(&imported, "empty")].size,
            24
        );
        assert_eq!(
            imported.records[record_index_by_name(&imported, "notes.txt")].size,
            40,
            "files keep their own size"
        );
    }

    #[test]
    fn csv_export_lists_every_record_with_resolved_paths() {
        let dir = tempfile::tempdir().expect("temp dir");
        let image = write_sample_image(dir.path());
        let imported = scanned_items(&image);
        let csv_path = dir.path().join("records.csv");
        export_records_csv(&imported, &csv_path).expect("write csv");

        let mut rows = csv::Reader::from_path(&csv_path).expect("read csv");
        let rows: Vec<(String, String, String, String)> = rows
            .records()
            .map(|row| {
                let row = row.expect("row");
                (
                    row[0].to_string(),
                    row[1].to_string(),
                    row[2].to_string(),
                    row[3].to_string(),
                )
            })
            .collect();

        let frn_of = |name: &str| -> String {
            imported.records[record_index_by_name(&imported, name)]
                .frn
                .to_string()
        };

        let notes = rows
            .iter()
            .find(|(name, ..)| name == "notes.txt")
            .expect("notes row");
        assert_eq!(notes.1, "\\docs\\notes.txt");
        assert_eq!(notes.2, frn_of("notes.txt"));
        assert_eq!(notes.3, parent_ref(24).to_string());

        let alias_b = rows
            .iter()
            .find(|(name, ..)| name == "alias-b.bin")
            .expect("alias row");
        assert_eq!(alias_b.1, "\\empty\\alias-b.bin");
        assert_eq!(
            alias_b.3,
            parent_ref(27).to_string(),
            "each hard-link alias carries its own parent"
        );

        let orphan = rows
            .iter()
            .find(|(name, ..)| name == "orphan.log")
            .expect("orphan row");
        assert_eq!(orphan.1, "\\orphan.log", "unresolved parent stays at root");
        assert_eq!(
            orphan.3,
            parent_ref(999).to_string(),
            "the parsed parent reference is preserved"
        );
        assert_eq!(rows.len(), 6, "one row per extracted item");
    }

    #[test]
    fn run_import_reports_stats_as_json() {
        let dir = tempfile::tempdir().expect("temp dir");
        let image = write_sample_image(dir.path());

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_import(&image, None, true, &mut out, &mut err);
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(err.is_empty());

        let stats: serde_json::Value = serde_json::from_slice(&out).expect("json stats");
        assert_eq!(stats["extracted_items"], 6);
        assert_eq!(stats["unique_frns"], 5);
        assert_eq!(stats["directories"], 2);
        assert_eq!(stats["orphan_items"], 1);
        assert_eq!(stats["total_file_bytes"], 96);
    }
}

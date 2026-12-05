// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Block-reader MFT scanner supporting full NTFS volumes, `$BITMAP` zero-window skipping, and
//! standalone offline `$MFT` images.
//!
//! A standalone stream without a `byte_len()` bounds its record count from the bitmap byte length
//! alone. The records such a padded bitmap covers beyond the end of the stream are padding, not
//! truncation, so only a short read inside a record proves the stream was cut.

use crate::attribute::{
    ATTR_BITMAP, ATTR_DATA, AttributeListSource, NonResidentAttrExtent, parse_attribute_list,
    parse_mft_control_attributes,
};
use crate::boot_sector::{BootSectorError, NtfsBootSector};
use crate::fixup::{RECORD_FLAG_IN_USE, apply_fixup};
use crate::mft::{
    ExtensionRecordAttrs, ExtractedItem, FRN_RECORD_NUMBER_MASK, MftError, ParsedMftRecord,
    PendingBaseRecord, build_extracted_items, parse_mft_record_raw,
};
use crate::runlist::{DataRun, RunlistError, parse_runlist};
use crate::volume::VolumeError;
use rayon::prelude::*;
use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const MAX_BITMAP_BYTES: usize = 256 * 1024 * 1024;
const MAX_ATTRIBUTE_LIST_BYTES: usize = 16 * 1024 * 1024;
const STANDALONE_DEFAULT_RECORD_SIZE: usize = 1024;
const STANDALONE_DEFAULT_SECTOR_SIZE: usize = 512;
const LIVE_RECORD_RETRY_ATTEMPTS: usize = 2;
/// Maximum number of corrupt records per scan allowed to trigger single-record retry reads.
pub const MAX_SCAN_RECORD_RETRIES: usize = 64;

/// Random-access block reader abstraction used across live volumes, offline images, and tests.
pub trait BlockReader {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, std::io::Error>;

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

/// In-memory [`BlockReader`] backed by a byte slice.
pub struct SliceBlockReader<'a> {
    data: &'a [u8],
}

impl<'a> SliceBlockReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data }
    }
}

impl BlockReader for SliceBlockReader<'_> {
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

/// File-backed [`BlockReader`] for offline NTFS disk images and standalone `$MFT` extracts.
pub struct FileBlockReader {
    file: File,
    len: u64,
}

impl FileBlockReader {
    pub fn open(path: &Path) -> Result<Self, VolumeError> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self { file, len })
    }
}

impl BlockReader for FileBlockReader {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, std::io::Error> {
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.read(buf)
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

/// Controls chunk sizing and system-record filtering during `$MFT` scanning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MftScanOptions {
    pub chunk_records: usize,
    pub skip_system_records: bool,
}

impl Default for MftScanOptions {
    fn default() -> Self {
        Self {
            chunk_records: 4096,
            skip_system_records: true,
        }
    }
}

impl MftScanOptions {
    pub fn with_chunk_records(mut self, chunk_records: usize) -> Self {
        self.chunk_records = chunk_records.max(1);
        self
    }
}

/// Accounting metrics emitted by [`scan_mft_from_reader`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MftScanStats {
    pub bitmap_skipped_records: u64,
    /// In-use records whose fixup or attribute data failed to parse. Their valid neighbours are
    /// still extracted; a non-zero count makes the scan incomplete.
    pub corrupt_records: u64,
    /// Expected records missing because the reader ended early, including a partial trailing record.
    pub truncated_records: u64,
}

impl MftScanStats {
    /// True when every in-use record in scope parsed without corruption or truncation.
    pub fn is_complete(&self) -> bool {
        self.corrupt_records == 0 && self.truncated_records == 0
    }
}

/// Extracted `$MFT` records together with scan statistics.
#[derive(Clone, Debug, Default)]
pub struct MftScanResult {
    pub items: Vec<ExtractedItem>,
    pub stats: MftScanStats,
}

struct MftLayout {
    record_size: usize,
    sector_size: usize,
    bitmap: Option<Vec<u8>>,
    source: MftSourceLayout,
}

enum MftSourceLayout {
    VolumeRuns {
        bytes_per_cluster: u64,
        runs: Vec<DataRun>,
        total_records_cap: Option<u64>,
    },
    StandaloneLinear {
        known_records: Option<u64>,
        truncated_tail: bool,
    },
}

fn read_at_exact_or_eof<R: BlockReader + ?Sized>(
    reader: &mut R,
    mut offset: u64,
    buf: &mut [u8],
) -> Result<usize, std::io::Error> {
    let mut total = 0usize;
    while total < buf.len() {
        let n = reader.read_at(offset, &mut buf[total..])?;
        if n == 0 {
            break;
        }
        total += n;
        offset = offset.saturating_add(n as u64);
    }
    Ok(total)
}

#[inline]
fn bitmap_has_bit(bits: &[u8], rec_num: u64) -> bool {
    let byte_idx = (rec_num / 8) as usize;
    byte_idx < bits.len() && (bits[byte_idx] & (1u8 << (rec_num % 8))) != 0
}

#[inline]
fn should_parse_record(rec_num: u64, bitmap: Option<&[u8]>, skip_system_records: bool) -> bool {
    if skip_system_records && rec_num < 24 {
        return false;
    }
    bitmap.is_none_or(|bits| bitmap_has_bit(bits, rec_num))
}

struct ResolvedExtent {
    lowest_vcn: u64,
    cluster_count: u64,
    real_size: u64,
    runs: Vec<DataRun>,
}

fn parse_extents(extents: Vec<NonResidentAttrExtent>) -> Result<Vec<ResolvedExtent>, VolumeError> {
    let mut resolved = Vec::with_capacity(extents.len());
    for extent in extents {
        let runs = parse_runlist(&extent.runlist_bytes, 0)?;
        let cluster_count = runs
            .iter()
            .try_fold(0u64, |acc, run| acc.checked_add(run.cluster_count))
            .ok_or(VolumeError::Runlist(RunlistError::InvalidOffset))?;
        resolved.push(ResolvedExtent {
            lowest_vcn: extent.lowest_vcn,
            cluster_count,
            real_size: extent.real_size,
            runs,
        });
    }
    resolved.sort_by_key(|extent| extent.lowest_vcn);
    Ok(resolved)
}

fn resolve_extent_runs(
    extents: &[ResolvedExtent],
    stop_on_gap: bool,
) -> Result<(Vec<DataRun>, u64, Option<u64>), VolumeError> {
    let mut merged = Vec::new();
    let mut expected_vcn = 0u64;
    let mut real_size = None;

    for extent in extents {
        if extent.lowest_vcn < expected_vcn {
            return Err(VolumeError::Runlist(RunlistError::InvalidOffset));
        }
        if extent.lowest_vcn > expected_vcn {
            if stop_on_gap {
                break;
            }
            return Err(VolumeError::Runlist(RunlistError::InvalidOffset));
        }
        if extent.lowest_vcn == 0 {
            real_size = Some(extent.real_size);
        }
        expected_vcn = expected_vcn
            .checked_add(extent.cluster_count)
            .ok_or(VolumeError::Runlist(RunlistError::InvalidOffset))?;
        merged.extend_from_slice(&extent.runs);
    }

    Ok((merged, expected_vcn, real_size))
}

fn read_non_resident_runs<R: BlockReader + ?Sized>(
    reader: &mut R,
    bytes_per_cluster: u64,
    runs: &[DataRun],
    declared_size: u64,
    max_bytes: usize,
    stream_name: &str,
) -> Result<Vec<u8>, VolumeError> {
    let target_len = usize::try_from(declared_size)
        .ok()
        .filter(|&len| len <= max_bytes)
        .ok_or(VolumeError::Runlist(RunlistError::InvalidOffset))?;
    let mut out = vec![0u8; target_len];

    let cluster_len = usize::try_from(bytes_per_cluster).unwrap_or(4096).max(512);
    let chunk_cap = ((64 * 1024) / cluster_len).max(1) * cluster_len;
    let mut staging = vec![0u8; chunk_cap];
    let mut written = 0usize;

    for run in runs {
        if written >= target_len {
            break;
        }
        let run_bytes_total = run.cluster_count.saturating_mul(bytes_per_cluster);
        let run_needed =
            (target_len - written).min(usize::try_from(run_bytes_total).unwrap_or(usize::MAX));
        match run.lcn {
            None => {
                written += run_needed;
            }
            Some(lcn) => {
                if lcn < 0 {
                    return Err(VolumeError::Runlist(RunlistError::UnexpectedEnd(0)));
                }
                let mut offset = (lcn as u64).saturating_mul(bytes_per_cluster);
                let mut remaining_in_run = run_needed;
                while remaining_in_run > 0 {
                    let clusters_for_rem =
                        (remaining_in_run.div_ceil(cluster_len) * cluster_len).min(chunk_cap);
                    let read_bytes =
                        read_at_exact_or_eof(reader, offset, &mut staging[..clusters_for_rem])?;
                    if read_bytes == 0 {
                        break;
                    }
                    let take = remaining_in_run.min(read_bytes);
                    out[written..written + take].copy_from_slice(&staging[..take]);
                    written += take;
                    remaining_in_run -= take;
                    offset = offset.saturating_add(read_bytes as u64);
                }
            }
        }
    }

    if written < target_len {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            format!("non-resident {stream_name} read {written} of {target_len} bytes"),
        )
        .into());
    }

    Ok(out)
}

fn read_aligned_mft_record<R: BlockReader + ?Sized>(
    reader: &mut R,
    offset: u64,
    rec_size: usize,
    sector_size: usize,
) -> Result<Vec<u8>, VolumeError> {
    let sector = sector_size.max(512) as u64;
    let aligned_offset = offset - (offset % sector);
    let delta = (offset - aligned_offset) as usize;
    let aligned_len = (delta + rec_size).next_multiple_of(sector as usize);
    let mut aligned_buf = vec![0u8; aligned_len];
    let read_n = read_at_exact_or_eof(reader, aligned_offset, &mut aligned_buf)?;
    if read_n < delta + rec_size {
        return Err(VolumeError::TruncatedMftRecord {
            read: read_n.saturating_sub(delta),
            expected: rec_size,
        });
    }
    Ok(aligned_buf[delta..delta + rec_size].to_vec())
}

fn locate_physical_record_offset(
    runs: &[DataRun],
    bytes_per_cluster: u64,
    rec_num: u64,
    rec_size: usize,
) -> Option<u64> {
    let target_byte = rec_num.checked_mul(rec_size as u64)?;
    let rec_bytes = rec_size as u64;
    let mut vcn_byte = 0u64;

    for run in runs {
        let span = run.cluster_count.checked_mul(bytes_per_cluster)?;
        let run_end = vcn_byte.checked_add(span)?;
        if target_byte >= vcn_byte && target_byte.checked_add(rec_bytes)? <= run_end {
            let lcn = run.lcn?;
            if lcn < 0 {
                return None;
            }
            let physical_base = (lcn as u64).checked_mul(bytes_per_cluster)?;
            return physical_base.checked_add(target_byte - vcn_byte);
        }
        vcn_byte = run_end;
    }

    None
}

struct VolumeRuns {
    boot_sector: NtfsBootSector,
    runs: Vec<DataRun>,
    bitmap: Option<Vec<u8>>,
    total_records_cap: Option<u64>,
}

fn locate_volume_runs<R: BlockReader + ?Sized>(
    reader: &mut R,
    boot_sector_bytes: &[u8],
) -> Result<VolumeRuns, VolumeError> {
    let boot_sector = NtfsBootSector::parse(boot_sector_bytes)?;
    let bytes_per_cluster = boot_sector.bytes_per_cluster();
    let rec_size = boot_sector.mft_record_size as usize;
    let sector_size = boot_sector.bytes_per_sector as usize;
    if bytes_per_cluster == 0
        || sector_size == 0
        || rec_size < 256
        || !rec_size.is_power_of_two()
        || boot_sector.mft_start_lcn < 0
    {
        return Err(VolumeError::BootSector(BootSectorError::SectorTooSmall(
            boot_sector_bytes.len(),
        )));
    }

    let mft_start_offset = (boot_sector.mft_start_lcn as u64).saturating_mul(bytes_per_cluster);
    let mut record0_buf = read_aligned_mft_record(reader, mft_start_offset, rec_size, sector_size)?;
    apply_fixup(&mut record0_buf, sector_size)?;
    let record0_seq = u16::from_le_bytes([record0_buf[0x10], record0_buf[0x11]]);
    let first_attr_offset = u16::from_le_bytes([record0_buf[0x14], record0_buf[0x15]]) as usize;
    let attrs0 = parse_mft_control_attributes(&record0_buf, first_attr_offset)?;

    let mut data_extents = attrs0.data_extents;
    let mut bitmap_resident = attrs0.bitmap_resident;
    let mut bitmap_extents = attrs0.bitmap_extents;

    if let Some(attr_list_src) = attrs0.attribute_list {
        let attr_list_bytes = match attr_list_src {
            AttributeListSource::Resident(bytes) => bytes,
            AttributeListSource::NonResident(extent) => {
                let runs = parse_runlist(&extent.runlist_bytes, 0)?;
                read_non_resident_runs(
                    reader,
                    bytes_per_cluster,
                    &runs,
                    extent.real_size,
                    MAX_ATTRIBUTE_LIST_BYTES,
                    "$ATTRIBUTE_LIST",
                )?
            }
        };
        let entries = parse_attribute_list(&attr_list_bytes)?;
        let mut pending_ext_recs: BTreeSet<u64> = entries
            .into_iter()
            .filter(|entry| {
                entry.mft_record_num != 0
                    && entry.name_len == 0
                    && matches!(entry.attr_type, ATTR_DATA | ATTR_BITMAP)
            })
            .map(|entry| entry.mft_record_num)
            .collect();

        while !pending_ext_recs.is_empty() {
            let resolved = parse_extents(data_extents.clone())?;
            let (frontier_runs, _, _) = resolve_extent_runs(&resolved, true)?;
            let resolvable: Vec<(u64, u64)> = pending_ext_recs
                .iter()
                .filter_map(|&rec_num| {
                    locate_physical_record_offset(
                        &frontier_runs,
                        bytes_per_cluster,
                        rec_num,
                        rec_size,
                    )
                    .map(|offset| (rec_num, offset))
                })
                .collect();
            if resolvable.is_empty() {
                return Err(VolumeError::MissingMftDataAttribute);
            }

            for (ext_rec_num, offset) in resolvable {
                pending_ext_recs.remove(&ext_rec_num);
                let mut ext_buf = read_aligned_mft_record(reader, offset, rec_size, sector_size)?;
                apply_fixup(&mut ext_buf, sector_size)?;
                let flags = u16::from_le_bytes([ext_buf[0x16], ext_buf[0x17]]);
                let base_file_record = u64::from_le_bytes(ext_buf[0x20..0x28].try_into().unwrap());
                let base_seq = (base_file_record >> 48) as u16;
                if (flags & RECORD_FLAG_IN_USE) == 0
                    || base_file_record == 0
                    || (base_file_record & FRN_RECORD_NUMBER_MASK) != 0
                    || (record0_seq != 0 && base_seq != 0 && base_seq != record0_seq)
                {
                    return Err(VolumeError::MissingMftDataAttribute);
                }
                let ext_first_attr = u16::from_le_bytes([ext_buf[0x14], ext_buf[0x15]]) as usize;
                let ext_attrs = parse_mft_control_attributes(&ext_buf, ext_first_attr)?;
                if ext_attrs.attribute_list.is_some() {
                    return Err(VolumeError::MissingMftDataAttribute);
                }
                data_extents.extend(ext_attrs.data_extents);
                if bitmap_resident.is_none() {
                    bitmap_resident = ext_attrs.bitmap_resident;
                }
                bitmap_extents.extend(ext_attrs.bitmap_extents);
            }
        }
    }

    let resolved_data = parse_extents(data_extents)?;
    let (runs, _, real_size) = resolve_extent_runs(&resolved_data, false)?;
    if runs.is_empty() {
        return Err(VolumeError::MissingMftDataAttribute);
    }
    let total_records_cap = real_size.map(|sz| sz / rec_size as u64).filter(|&n| n > 0);

    let bitmap = if let Some(res) = bitmap_resident {
        Some(res)
    } else if !bitmap_extents.is_empty() {
        let resolved_bitmap = parse_extents(bitmap_extents)?;
        let (bitmap_runs, _, bitmap_real_size) = resolve_extent_runs(&resolved_bitmap, false)?;
        let target_size =
            bitmap_real_size.ok_or(VolumeError::Runlist(RunlistError::InvalidOffset))?;
        Some(read_non_resident_runs(
            reader,
            bytes_per_cluster,
            &bitmap_runs,
            target_size,
            MAX_BITMAP_BYTES,
            "$BITMAP",
        )?)
    } else {
        None
    };

    Ok(VolumeRuns {
        boot_sector,
        runs,
        bitmap,
        total_records_cap,
    })
}

fn infer_standalone_geometry(header: &[u8]) -> (usize, usize) {
    let raw_rec = if header.len() >= 0x20 {
        u32::from_le_bytes(header[0x1C..0x20].try_into().unwrap()) as usize
    } else {
        STANDALONE_DEFAULT_RECORD_SIZE
    };
    let record_size = if (512..=16384).contains(&raw_rec) && raw_rec.is_power_of_two() {
        raw_rec
    } else {
        STANDALONE_DEFAULT_RECORD_SIZE
    };

    let usa_count = if header.len() >= 8 {
        u16::from_le_bytes([header[6], header[7]]) as usize
    } else {
        0
    };
    let sector_size = if usa_count > 1 {
        let candidate = record_size / (usa_count - 1);
        if candidate >= 512 && candidate.is_power_of_two() && record_size.is_multiple_of(candidate)
        {
            candidate
        } else {
            STANDALONE_DEFAULT_SECTOR_SIZE
        }
    } else {
        STANDALONE_DEFAULT_SECTOR_SIZE
    };
    (record_size, sector_size)
}

fn detect_mft_layout<R: BlockReader + ?Sized>(reader: &mut R) -> Result<MftLayout, VolumeError> {
    let mut header = [0u8; 4096];
    let head_len = read_at_exact_or_eof(reader, 0, &mut header)?;

    if head_len >= 512 && &header[3..11] == b"NTFS    " {
        let found = locate_volume_runs(reader, &header[..512])?;
        let bytes_per_cluster = found.boot_sector.bytes_per_cluster();
        return Ok(MftLayout {
            record_size: found.boot_sector.mft_record_size as usize,
            sector_size: found.boot_sector.bytes_per_sector as usize,
            bitmap: found.bitmap,
            source: MftSourceLayout::VolumeRuns {
                bytes_per_cluster,
                runs: found.runs,
                total_records_cap: found.total_records_cap,
            },
        });
    }

    if head_len >= 48 && &header[0..4] == b"FILE" {
        let (record_size, sector_size) = infer_standalone_geometry(&header[..head_len]);
        let mut rec0 = vec![0u8; record_size];
        if head_len >= record_size {
            rec0.copy_from_slice(&header[..record_size]);
        } else {
            let n = read_at_exact_or_eof(reader, 0, &mut rec0)?;
            if n < record_size {
                return Err(VolumeError::TruncatedMftRecord {
                    read: n,
                    expected: record_size,
                });
            }
        }
        apply_fixup(&mut rec0, sector_size)?;
        let first_attr_offset = u16::from_le_bytes([rec0[0x14], rec0[0x15]]) as usize;
        let attrs = parse_mft_control_attributes(&rec0, first_attr_offset)?;
        let byte_len = reader.byte_len();
        let known_records = byte_len.map(|len| len / record_size as u64);
        let truncated_tail = byte_len.is_some_and(|len| len % record_size as u64 != 0);

        return Ok(MftLayout {
            record_size,
            sector_size,
            bitmap: attrs.bitmap_resident,
            source: MftSourceLayout::StandaloneLinear {
                known_records,
                truncated_tail,
            },
        });
    }

    if head_len < 512 {
        Err(VolumeError::BootSector(BootSectorError::SectorTooSmall(
            head_len,
        )))
    } else {
        let mut oem_id = [0u8; 8];
        oem_id.copy_from_slice(&header[3..11]);
        Err(VolumeError::BootSector(BootSectorError::InvalidOemId(
            oem_id,
        )))
    }
}

struct ContiguousRange<'a> {
    start_offset: u64,
    start_rec_num: u64,
    num_records: u64,
    record_size: usize,
    sector_size: usize,
    options: MftScanOptions,
    bitmap: Option<&'a [u8]>,
    allow_eof: bool,
}

struct MultiRecordAssembly {
    skip_system_records: bool,
    pending_bases: HashMap<u64, PendingBaseRecord>,
    extensions: HashMap<u64, Vec<ExtensionRecordAttrs>>,
}

impl MultiRecordAssembly {
    fn new(skip_system_records: bool) -> Self {
        Self {
            skip_system_records,
            pending_bases: HashMap::new(),
            extensions: HashMap::new(),
        }
    }

    fn apply_record(&mut self, record: ParsedMftRecord, result: &mut MftScanResult) {
        match record {
            ParsedMftRecord::Unused => {}
            ParsedMftRecord::BaseComplete(items) => result.items.extend(items),
            ParsedMftRecord::BasePending(base) => {
                self.pending_bases.insert(base.record_num, base);
            }
            ParsedMftRecord::Extension(ext) => {
                let base_rec_num = ext.base_file_record & FRN_RECORD_NUMBER_MASK;
                if !(self.skip_system_records && base_rec_num < 24) {
                    self.extensions.entry(base_rec_num).or_default().push(ext);
                }
            }
        }
    }

    fn finalize(mut self, result: &mut MftScanResult) {
        let mut rec_nums: Vec<u64> = self.pending_bases.keys().copied().collect();
        rec_nums.sort_unstable();
        for rec_num in rec_nums {
            let Some(mut base) = self.pending_bases.remove(&rec_num) else {
                continue;
            };
            if let Some(exts) = self.extensions.remove(&rec_num) {
                for ext in exts {
                    let seq_matches =
                        (ext.base_file_record >> 48) == 0 || ext.base_file_record == base.frn;
                    if seq_matches {
                        base.attrs.merge_extension(ext.attrs);
                    }
                }
            }
            match build_extracted_items(base.frn, base.is_dir, base.attrs) {
                Ok(items) => result.items.extend(items),
                Err(_) => result.stats.corrupt_records += 1,
            }
        }
    }
}

fn retry_corrupt_record<R: BlockReader + ?Sized>(
    reader: &mut R,
    offset: u64,
    record_size: usize,
    sector_size: usize,
    rec_num: u64,
    remaining_retries: &mut usize,
) -> Option<ParsedMftRecord> {
    let Some(next_remaining) = remaining_retries.checked_sub(1) else {
        return None;
    };
    *remaining_retries = next_remaining;
    for _ in 0..LIVE_RECORD_RETRY_ATTEMPTS {
        let Ok(mut single_buf) = read_aligned_mft_record(reader, offset, record_size, sector_size)
        else {
            return None;
        };
        if let Ok(parsed) = parse_mft_record_raw(&mut single_buf, sector_size, rec_num) {
            return Some(parsed);
        }
    }
    None
}

fn scan_contiguous_range<R: BlockReader + ?Sized>(
    reader: &mut R,
    range: ContiguousRange<'_>,
    buffer: &mut Vec<u8>,
    assembly: &mut MultiRecordAssembly,
    result: &mut MftScanResult,
    remaining_retries: &mut usize,
) -> Result<bool, VolumeError> {
    let record_size = range.record_size;
    if record_size == 0 {
        return Err(VolumeError::BootSector(BootSectorError::InvalidGeometry));
    }
    let sector_size = range.sector_size;
    let options = range.options;
    let bitmap = range.bitmap;
    let chunk_records = options.chunk_records.max(1) as u64;
    let chunk_bytes = usize::try_from(chunk_records)
        .ok()
        .and_then(|n| n.checked_mul(record_size))
        .ok_or(VolumeError::BootSector(BootSectorError::InvalidGeometry))?;
    if buffer.len() < chunk_bytes {
        buffer.resize(chunk_bytes, 0);
    }

    let mut remaining = range.num_records;
    let mut rec_cursor = range.start_rec_num;
    let mut offset_cursor = range.start_offset;

    while remaining > 0 {
        let win_recs = remaining.min(chunk_records) as usize;
        let win_end = rec_cursor + win_recs as u64;

        let any_needed = (rec_cursor..win_end)
            .any(|r| should_parse_record(r, bitmap, options.skip_system_records));

        if !any_needed {
            if let Some(bits) = bitmap {
                let unallocated = (rec_cursor..win_end)
                    .filter(|&r| !bitmap_has_bit(bits, r))
                    .count() as u64;
                result.stats.bitmap_skipped_records += unallocated;
            }
            rec_cursor = win_end;
            remaining -= win_recs as u64;
            offset_cursor = offset_cursor.saturating_add((win_recs * record_size) as u64);
            continue;
        }

        let to_read = win_recs * record_size;
        let read_bytes = read_at_exact_or_eof(reader, offset_cursor, &mut buffer[..to_read])?;
        let records_in_buf = read_bytes / record_size;
        let partial_record = read_bytes % record_size != 0;

        if records_in_buf == 0 && !partial_record {
            if !range.allow_eof {
                result.stats.truncated_records =
                    result.stats.truncated_records.saturating_add(remaining);
            }
            return Ok(true);
        }

        let actual_end = rec_cursor + records_in_buf as u64;
        if let Some(bits) = bitmap {
            let unallocated = (rec_cursor..actual_end)
                .filter(|&r| !bitmap_has_bit(bits, r))
                .count() as u64;
            result.stats.bitmap_skipped_records += unallocated;
        }

        let parsed: Vec<(u64, usize, Result<ParsedMftRecord, MftError>)> = buffer
            [..records_in_buf * record_size]
            .par_chunks_exact_mut(record_size)
            .enumerate()
            .filter(|(i, _)| {
                should_parse_record(rec_cursor + *i as u64, bitmap, options.skip_system_records)
            })
            .map(|(i, rec_buf)| {
                let rec_num = rec_cursor + i as u64;
                (
                    rec_num,
                    i,
                    parse_mft_record_raw(rec_buf, sector_size, rec_num),
                )
            })
            .collect();

        for (rec_num, chunk_idx, parsed_record) in parsed {
            match parsed_record {
                Ok(record) => assembly.apply_record(record, result),
                Err(_) => {
                    let rec_offset = offset_cursor.saturating_add((chunk_idx * record_size) as u64);
                    if let Some(recovered) = retry_corrupt_record(
                        reader,
                        rec_offset,
                        record_size,
                        sector_size,
                        rec_num,
                        remaining_retries,
                    ) {
                        assembly.apply_record(recovered, result);
                    } else {
                        result.stats.corrupt_records += 1;
                    }
                }
            }
        }

        rec_cursor = actual_end;
        remaining -= records_in_buf as u64;
        offset_cursor = offset_cursor.saturating_add((records_in_buf * record_size) as u64);

        if records_in_buf < win_recs {
            if range.allow_eof {
                if partial_record {
                    result.stats.truncated_records =
                        result.stats.truncated_records.saturating_add(1);
                }
            } else {
                result.stats.truncated_records =
                    result.stats.truncated_records.saturating_add(remaining);
            }
            return Ok(true);
        }
    }

    Ok(false)
}

/// Scans an NTFS `$MFT` stream (full volume image, live handle, or standalone `$MFT` extract)
/// from `reader`, skipping zero-bitmap windows before issuing I/O.
pub fn scan_mft_from_reader<R: BlockReader + ?Sized>(
    reader: &mut R,
    options: MftScanOptions,
) -> Result<MftScanResult, VolumeError> {
    let layout = detect_mft_layout(reader)?;
    let chunk_records = options.chunk_records.max(1);
    let mut buffer = vec![0u8; chunk_records * layout.record_size];
    let mut result = MftScanResult::default();
    let mut assembly = MultiRecordAssembly::new(options.skip_system_records);
    let mut remaining_retries = MAX_SCAN_RECORD_RETRIES;
    let bitmap = layout.bitmap.as_deref();

    match layout.source {
        MftSourceLayout::VolumeRuns {
            bytes_per_cluster,
            runs,
            total_records_cap,
        } => {
            let mut current_record_num = 0u64;
            for run in runs {
                if let Some(cap) = total_records_cap
                    && current_record_num >= cap
                {
                    break;
                }
                let run_bytes = run.cluster_count.saturating_mul(bytes_per_cluster);
                let mut run_records = run_bytes / layout.record_size as u64;
                if let Some(cap) = total_records_cap {
                    run_records = run_records.min(cap.saturating_sub(current_record_num));
                }
                if run_records == 0 {
                    continue;
                }

                let Some(lcn) = run.lcn else {
                    if let Some(bits) = bitmap {
                        result.stats.bitmap_skipped_records +=
                            (current_record_num..current_record_num + run_records)
                                .filter(|&r| !bitmap_has_bit(bits, r))
                                .count() as u64;
                    }
                    current_record_num += run_records;
                    continue;
                };
                if lcn < 0 {
                    return Err(VolumeError::Runlist(RunlistError::UnexpectedEnd(0)));
                }

                let run_offset = (lcn as u64).saturating_mul(bytes_per_cluster);
                let _hit_eof = scan_contiguous_range(
                    reader,
                    ContiguousRange {
                        start_offset: run_offset,
                        start_rec_num: current_record_num,
                        num_records: run_records,
                        record_size: layout.record_size,
                        sector_size: layout.sector_size,
                        options,
                        bitmap,
                        allow_eof: false,
                    },
                    &mut buffer,
                    &mut assembly,
                    &mut result,
                    &mut remaining_retries,
                )?;
                current_record_num += run_records;
            }
            if let Some(cap) = total_records_cap {
                result.stats.truncated_records = result
                    .stats
                    .truncated_records
                    .saturating_add(cap.saturating_sub(current_record_num));
            }
        }
        MftSourceLayout::StandaloneLinear {
            known_records,
            truncated_tail,
        } => {
            if truncated_tail {
                result.stats.truncated_records = result.stats.truncated_records.saturating_add(1);
            }
            let max_records =
                known_records.or_else(|| bitmap.map(|bits| (bits.len() as u64).saturating_mul(8)));
            if let Some(total) = max_records {
                let _ = scan_contiguous_range(
                    reader,
                    ContiguousRange {
                        start_offset: 0,
                        start_rec_num: 0,
                        num_records: total,
                        record_size: layout.record_size,
                        sector_size: layout.sector_size,
                        options,
                        bitmap,
                        allow_eof: known_records.is_none(),
                    },
                    &mut buffer,
                    &mut assembly,
                    &mut result,
                    &mut remaining_retries,
                )?;
            } else {
                let mut rec_cursor = 0u64;
                let mut offset_cursor = 0u64;
                let step = chunk_records as u64;
                loop {
                    let hit_eof = scan_contiguous_range(
                        reader,
                        ContiguousRange {
                            start_offset: offset_cursor,
                            start_rec_num: rec_cursor,
                            num_records: step,
                            record_size: layout.record_size,
                            sector_size: layout.sector_size,
                            options,
                            bitmap,
                            allow_eof: true,
                        },
                        &mut buffer,
                        &mut assembly,
                        &mut result,
                        &mut remaining_retries,
                    )?;
                    if hit_eof {
                        break;
                    }
                    rec_cursor += step;
                    offset_cursor =
                        offset_cursor.saturating_add((chunk_records * layout.record_size) as u64);
                }
            }
        }
    }

    assembly.finalize(&mut result);
    Ok(result)
}

/// Scans an offline NTFS volume image or standalone `$MFT` file at `path`.
pub fn scan_mft_from_file(
    path: &Path,
    options: MftScanOptions,
) -> Result<MftScanResult, VolumeError> {
    let mut reader = FileBlockReader::open(path)?;
    scan_mft_from_reader(&mut reader, options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_record0_runlist_and_non_resident_bitmap_fail_without_panicking() {
        let mut reader = SliceBlockReader::new(&[]);
        read_non_resident_runs(
            &mut reader,
            4096,
            &[DataRun {
                lcn: Some(2),
                cluster_count: 1,
            }],
            8,
            MAX_BITMAP_BYTES,
            "$BITMAP",
        )
        .expect_err("a short non-resident bitmap read must fail");

        read_non_resident_runs(
            &mut reader,
            4096,
            &[DataRun {
                lcn: Some(2),
                cluster_count: 1,
            }],
            (MAX_BITMAP_BYTES + 1) as u64,
            MAX_BITMAP_BYTES,
            "$BITMAP",
        )
        .expect_err("oversized non-resident streams must error rather than truncate");

        assert!(parse_runlist(&[0x11, 0x01], 0).is_err());

        let mut malformed_file = vec![0u8; 1024];
        malformed_file[0..4].copy_from_slice(b"FILE");
        malformed_file[4..6].copy_from_slice(&48u16.to_le_bytes());
        malformed_file[6..8].copy_from_slice(&99u16.to_le_bytes());
        let mut reader = SliceBlockReader::new(&malformed_file);
        assert!(scan_mft_from_reader(&mut reader, MftScanOptions::default()).is_err());
    }
}

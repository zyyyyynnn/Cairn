// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Extent resolution and non-resident stream reading for the MFT scanner.

use crate::attribute::NonResidentAttrExtent;
use crate::runlist::{DataRun, parse_runlist};
use crate::volume::VolumeError;

use super::{BlockReader, add_offset, invalid_offset, mul_offset, read_at_exact_or_eof};
pub(super) struct ResolvedExtent {
    pub(super) lowest_vcn: u64,
    pub(super) cluster_count: u64,
    pub(super) real_size: u64,
    pub(super) runs: Vec<DataRun>,
}

pub(super) fn parse_extents(
    extents: Vec<NonResidentAttrExtent>,
) -> Result<Vec<ResolvedExtent>, VolumeError> {
    let mut resolved = Vec::with_capacity(extents.len());
    for extent in extents {
        let runs = parse_runlist(&extent.runlist_bytes, 0)?;
        let cluster_count = runs
            .iter()
            .try_fold(0u64, |acc, run| acc.checked_add(run.cluster_count))
            .ok_or_else(invalid_offset)?;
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

pub(super) fn resolve_extent_runs(
    extents: &[ResolvedExtent],
    stop_on_gap: bool,
) -> Result<(Vec<DataRun>, Option<u64>), VolumeError> {
    let mut merged = Vec::new();
    let mut expected_vcn = 0u64;
    let mut real_size = None;

    for extent in extents {
        if extent.lowest_vcn < expected_vcn {
            return Err(invalid_offset());
        }
        if extent.lowest_vcn > expected_vcn {
            if stop_on_gap {
                break;
            }
            return Err(invalid_offset());
        }
        if extent.lowest_vcn == 0 {
            real_size = Some(extent.real_size);
        }
        expected_vcn = add_offset(expected_vcn, extent.cluster_count)?;
        merged.extend_from_slice(&extent.runs);
    }

    Ok((merged, real_size))
}

pub(super) fn read_non_resident_runs<R: BlockReader + ?Sized>(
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
        .ok_or_else(invalid_offset)?;
    let mut out = vec![0u8; target_len];

    let cluster_len = usize::try_from(bytes_per_cluster).unwrap_or(4096).max(512);
    let chunk_cap = ((64 * 1024) / cluster_len).max(1) * cluster_len;
    let mut staging = vec![0u8; chunk_cap];
    let mut written = 0usize;

    'runs: for run in runs {
        if written >= target_len {
            break;
        }
        let run_bytes_total = mul_offset(run.cluster_count, bytes_per_cluster)?;
        let run_needed =
            (target_len - written).min(usize::try_from(run_bytes_total).unwrap_or(usize::MAX));
        match run.lcn {
            None => {
                written = written.checked_add(run_needed).ok_or_else(invalid_offset)?;
            }
            Some(lcn) => {
                let mut offset = mul_offset(lcn, bytes_per_cluster)?;
                let mut remaining_in_run = run_needed;
                while remaining_in_run > 0 {
                    let clusters_for_rem = remaining_in_run
                        .div_ceil(cluster_len)
                        .saturating_mul(cluster_len)
                        .min(chunk_cap);
                    let read_bytes =
                        read_at_exact_or_eof(reader, offset, &mut staging[..clusters_for_rem])?;
                    if read_bytes == 0 {
                        break 'runs;
                    }
                    let take = remaining_in_run.min(read_bytes);
                    let write_end = written.checked_add(take).ok_or_else(invalid_offset)?;
                    out[written..write_end].copy_from_slice(&staging[..take]);
                    written = write_end;
                    remaining_in_run -= take;
                    offset = add_offset(offset, read_bytes as u64)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    struct ShortRunReader;

    impl BlockReader for ShortRunReader {
        fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, std::io::Error> {
            match offset {
                4096 => {
                    let take = buf.len().min(2048);
                    buf[..take].fill(0xAA);
                    Ok(take)
                }
                6144 => Ok(0),
                16384 => {
                    buf.fill(0xBB);
                    Ok(buf.len())
                }
                _ => Ok(0),
            }
        }
    }

    #[test]
    fn premature_eof_in_earlier_run_fails_instead_of_stitching_later_runs() {
        let mut reader = ShortRunReader;
        let runs = [
            DataRun {
                lcn: Some(1),
                cluster_count: 1,
            },
            DataRun {
                lcn: Some(4),
                cluster_count: 2,
            },
        ];
        let err = read_non_resident_runs(&mut reader, 4096, &runs, 4096, 16384, "$BITMAP")
            .expect_err("premature EOF in run 1 must not stitch run 2 into earlier offsets");
        match err {
            VolumeError::Io(io_err) => assert_eq!(io_err.kind(), std::io::ErrorKind::UnexpectedEof),
            other => panic!("expected UnexpectedEof, got {other:?}"),
        }
    }
}

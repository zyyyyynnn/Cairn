// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Volume access, sector reading, and MFT stream parsing.

use crate::mft_reader::{BlockReader, MftScanOptions, MftScanResult, scan_mft_from_reader};
use thiserror::Error;

#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE};
#[cfg(windows)]
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_BEGIN, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAGS_AND_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile,
    SetFilePointerEx,
};
#[cfg(windows)]
use windows::core::PCWSTR;

#[derive(Error, Debug)]
pub enum VolumeError {
    #[error("Failed to open volume {path}: Win32 error {code:#x}")]
    OpenFailed { path: String, code: u32 },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Boot sector error: {0}")]
    BootSector(#[from] crate::boot_sector::BootSectorError),
    #[error("Runlist error: {0}")]
    Runlist(#[from] crate::runlist::RunlistError),
    #[error("MFT error: {0}")]
    Mft(#[from] crate::mft::MftError),
    #[error("Fixup error: {0}")]
    Fixup(#[from] crate::fixup::FixupError),
    #[error("Attribute parse error: {0}")]
    Attribute(#[from] crate::attribute::AttributeParseError),
    #[error(
        "MFT record 0 read {read} of {expected} bytes: the stream ends before the first record"
    )]
    TruncatedMftRecord { read: usize, expected: usize },
    #[error("$MFT record 0 carries no non-resident $DATA attribute")]
    MissingMftDataAttribute,
}

/// Enumerates all local fixed NTFS drive letters (e.g. ['C', 'D']).
pub fn enumerate_fixed_drives() -> Vec<char> {
    crate::volume_identity::enumerate_volumes()
        .into_iter()
        .filter_map(|vol| vol.drive_letter)
        .collect()
}

/// An open raw volume device handle; the stored path has no trailing separator.
#[cfg(windows)]
pub struct RawVolumeHandle {
    handle: HANDLE,
    pub path: String,
}

#[cfg(windows)]
impl RawVolumeHandle {
    /// Opens a drive root handle such as `\\.\C:`.
    pub fn open(drive_letter: char) -> Result<Self, VolumeError> {
        let dev_path = format!(r"\\.\{}:", drive_letter.to_ascii_uppercase());
        Self::open_volume(&dev_path)
    }

    /// Opens a raw volume handle from a device path or Win32 Volume GUID (`\\?\Volume{...}`).
    pub fn open_volume(volume_path: &str) -> Result<Self, VolumeError> {
        let trimmed = volume_path.trim_end_matches(['\\', '/']);
        let dev_path = trimmed.to_string();
        let wide_path: Vec<u16> = dev_path.encode_utf16().chain(std::iter::once(0)).collect();

        // SAFETY: CreateFileW called with explicitly permitted sharing flags and valid null-terminated string.
        let handle_res = unsafe {
            CreateFileW(
                PCWSTR(wide_path.as_ptr()),
                GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(FILE_FLAG_BACKUP_SEMANTICS.0),
                None,
            )
        };

        match handle_res {
            Ok(handle) if handle != INVALID_HANDLE_VALUE => Ok(Self {
                handle,
                path: dev_path,
            }),
            Ok(_) | Err(_) => {
                // SAFETY: GetLastError retrieves thread's last Win32 error code.
                let err = unsafe { windows::Win32::Foundation::GetLastError() };
                Err(VolumeError::OpenFailed {
                    path: dev_path,
                    code: err.0,
                })
            }
        }
    }

    /// Reads raw bytes at `offset` using `SetFilePointerEx` and `ReadFile`.
    pub fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, std::io::Error> {
        let signed_offset = i64::try_from(offset).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "raw volume read offset exceeds i64::MAX",
            )
        })?;
        let mut moved_offset = 0i64;
        // SAFETY: SetFilePointerEx moves file pointer to specified 64-bit physical offset.
        let seek_ok = unsafe {
            SetFilePointerEx(
                self.handle,
                signed_offset,
                Some(&mut moved_offset),
                FILE_BEGIN,
            )
        };
        if seek_ok.is_err() {
            return Err(std::io::Error::last_os_error());
        }

        let mut bytes_read = 0u32;
        // SAFETY: ReadFile takes a writable slice and a pointer to the byte counter.
        let read_ok = unsafe { ReadFile(self.handle, Some(buf), Some(&mut bytes_read), None) };
        if read_ok.is_err() {
            return Err(std::io::Error::last_os_error());
        }

        Ok(bytes_read as usize)
    }

    /// Queries the volume's USN journal metadata (`FSCTL_QUERY_USN_JOURNAL`).
    pub fn query_usn_journal(
        &self,
    ) -> Result<crate::usn::USN_JOURNAL_DATA_V0, crate::usn::UsnError> {
        let mut out_buf = [0u8; 80];
        let mut bytes_returned = 0u32;
        // SAFETY: DeviceIoControl with FSCTL_QUERY_USN_JOURNAL on opened volume handle.
        let res = unsafe {
            windows::Win32::System::IO::DeviceIoControl(
                self.handle,
                crate::usn::FSCTL_QUERY_USN_JOURNAL,
                None,
                0,
                Some(out_buf.as_mut_ptr() as *mut _),
                out_buf.len() as u32,
                Some(&mut bytes_returned),
                None,
            )
        };
        if res.is_err() {
            // SAFETY: GetLastError reads thread-local error state set by the failing DeviceIoControl call.
            let err = unsafe { windows::Win32::Foundation::GetLastError() };
            return Err(crate::usn::UsnError::QueryFailed(err.0));
        }
        crate::usn::parse_journal_data(&out_buf[..bytes_returned as usize])
    }

    /// Reads USN change journal records starting from `start_usn` (`FSCTL_READ_USN_JOURNAL`).
    pub fn read_usn_journal(
        &self,
        journal_id: u64,
        start_usn: i64,
        out_buf: &mut [u8],
    ) -> Result<(i64, Vec<crate::usn::UsnChange>), crate::usn::UsnError> {
        let in_data = crate::usn::READ_USN_JOURNAL_DATA_V0 {
            StartUsn: start_usn,
            ReasonMask: 0xFFFF_FFFF,
            ReturnOnlyOnClose: 0,
            Timeout: 0,
            BytesToWaitFor: 0,
            UsnJournalID: journal_id,
        };
        let mut bytes_returned = 0u32;
        // SAFETY: DeviceIoControl with FSCTL_READ_USN_JOURNAL on opened volume handle.
        let res = unsafe {
            windows::Win32::System::IO::DeviceIoControl(
                self.handle,
                crate::usn::FSCTL_READ_USN_JOURNAL,
                Some(&in_data as *const _ as *const _),
                size_of::<crate::usn::READ_USN_JOURNAL_DATA_V0>() as u32,
                Some(out_buf.as_mut_ptr() as *mut _),
                out_buf.len() as u32,
                Some(&mut bytes_returned),
                None,
            )
        };
        if res.is_err() {
            // SAFETY: GetLastError reads thread-local error state set by the failing DeviceIoControl call.
            let err = unsafe { windows::Win32::Foundation::GetLastError() };
            return Err(crate::usn::UsnError::ReadFailed(err.0));
        }
        crate::usn::parse_usn_records(&out_buf[..bytes_returned as usize])
    }
}

#[cfg(windows)]
impl Drop for RawVolumeHandle {
    fn drop(&mut self) {
        if self.handle != INVALID_HANDLE_VALUE {
            // SAFETY: CloseHandle closes the opened device handle.
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(windows)]
impl BlockReader for RawVolumeHandle {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, std::io::Error> {
        RawVolumeHandle::read_at(self, offset, buf)
    }
}

/// Scans a live NTFS volume by reading raw MFT clusters via `RawVolumeHandle`.
#[cfg(windows)]
pub fn scan_live_volume_mft(
    drive_letter: char,
    chunk_records: usize,
) -> Result<MftScanResult, VolumeError> {
    let mut raw_vol = RawVolumeHandle::open(drive_letter)?;
    scan_mft_from_reader(
        &mut raw_vol,
        MftScanOptions::default().with_chunk_records(chunk_records),
    )
}

#[cfg(not(windows))]
pub fn scan_live_volume_mft(
    _drive_letter: char,
    _chunk_records: usize,
) -> Result<MftScanResult, VolumeError> {
    Ok(MftScanResult::default())
}

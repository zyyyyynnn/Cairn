// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Volume access, sector reading, and MFT stream parsing.

use crate::mft_reader::{BlockReader, MftScanOptions, MftScanResult, scan_mft_from_reader};
use thiserror::Error;

#[cfg(windows)]
use windows_sys::Win32::Foundation::{
    CloseHandle, GENERIC_READ, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_BEGIN, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, SetFilePointerEx,
};
#[cfg(windows)]
use windows_sys::Win32::System::IO::DeviceIoControl;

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

#[cfg(windows)]
fn journal_returned_len(
    buf_len: usize,
    bytes_returned: u32,
) -> Result<usize, crate::usn::UsnError> {
    let returned = usize::try_from(bytes_returned)
        .map_err(|_| crate::usn::UsnError::BufferTooSmall(buf_len))?;
    if returned > buf_len {
        return Err(crate::usn::UsnError::BufferTooSmall(buf_len));
    }
    Ok(returned)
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

        // SAFETY: `wide_path` is null-terminated UTF-16 that outlives the call, the optional
        // security attributes and template handle are explicitly null, and every other argument
        // is a constant accepted by `CreateFileW`.
        let handle = unsafe {
            CreateFileW(
                wide_path.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            // SAFETY: `CreateFileW` just failed, so the thread-local last-error value describes
            // this call and no intervening Win32 call can have overwritten it.
            let code = unsafe { GetLastError() };
            return Err(VolumeError::OpenFailed {
                path: dev_path,
                code,
            });
        }
        Ok(Self {
            handle,
            path: dev_path,
        })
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
        // SAFETY: `self.handle` is a live handle owned by `self`, `moved_offset` is a valid
        // out pointer, and `FILE_BEGIN` makes `signed_offset` an absolute stream position.
        let seek_ok = unsafe {
            SetFilePointerEx(
                self.handle,
                signed_offset,
                &raw mut moved_offset,
                FILE_BEGIN,
            )
        };
        if seek_ok == 0 {
            return Err(std::io::Error::last_os_error());
        }

        let buf_len = u32::try_from(buf.len()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "raw volume read buffer exceeds u32::MAX bytes",
            )
        })?;
        let mut bytes_read = 0u32;
        // SAFETY: `buf` is exclusively borrowed for the call and `bytes_read` is a valid out
        // pointer; a null `OVERLAPPED` selects synchronous I/O on this handle.
        let read_ok = unsafe {
            ReadFile(
                self.handle,
                buf.as_mut_ptr(),
                buf_len,
                &raw mut bytes_read,
                std::ptr::null_mut(),
            )
        };
        if read_ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let bytes_read = bytes_read as usize;
        if bytes_read > buf.len() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "raw volume read reported {bytes_read} bytes for a {}-byte buffer",
                    buf.len()
                ),
            ));
        }

        Ok(bytes_read)
    }

    /// Queries the volume's USN journal metadata (`FSCTL_QUERY_USN_JOURNAL`).
    pub fn query_usn_journal(
        &self,
    ) -> Result<crate::usn::USN_JOURNAL_DATA_V0, crate::usn::UsnError> {
        let mut out_buf = [0u8; 80];
        let out_len = u32::try_from(out_buf.len())
            .map_err(|_| crate::usn::UsnError::BufferTooSmall(out_buf.len()))?;
        let mut bytes_returned = 0u32;
        // SAFETY: `self.handle` is an open volume handle, the control code takes no input, and
        // `out_buf` with `bytes_returned` are valid output storage for this synchronous IOCTL.
        let ok = unsafe {
            DeviceIoControl(
                self.handle,
                crate::usn::FSCTL_QUERY_USN_JOURNAL,
                std::ptr::null(),
                0,
                out_buf.as_mut_ptr().cast(),
                out_len,
                &raw mut bytes_returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            // SAFETY: the failed `DeviceIoControl` call set the thread-local last-error value.
            let code = unsafe { GetLastError() };
            return Err(crate::usn::UsnError::QueryFailed(code));
        }
        let returned = journal_returned_len(out_buf.len(), bytes_returned)?;
        crate::usn::parse_journal_data(&out_buf[..returned])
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
        let in_len = u32::try_from(size_of::<crate::usn::READ_USN_JOURNAL_DATA_V0>())
            .map_err(|_| crate::usn::UsnError::BufferTooSmall(out_buf.len()))?;
        let out_len = u32::try_from(out_buf.len())
            .map_err(|_| crate::usn::UsnError::BufferTooSmall(out_buf.len()))?;
        let mut bytes_returned = 0u32;
        // SAFETY: `self.handle` is an open volume handle, `in_data` is a fully initialized
        // input struct of the stated size, and `out_buf` with `bytes_returned` are valid output
        // storage for this synchronous IOCTL.
        let ok = unsafe {
            DeviceIoControl(
                self.handle,
                crate::usn::FSCTL_READ_USN_JOURNAL,
                std::ptr::from_ref(&in_data).cast(),
                in_len,
                out_buf.as_mut_ptr().cast(),
                out_len,
                &raw mut bytes_returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            // SAFETY: the failed `DeviceIoControl` call set the thread-local last-error value.
            let code = unsafe { GetLastError() };
            return Err(crate::usn::UsnError::ReadFailed(code));
        }
        let returned = journal_returned_len(out_buf.len(), bytes_returned)?;
        crate::usn::parse_usn_records(&out_buf[..returned])
    }
}

#[cfg(windows)]
impl Drop for RawVolumeHandle {
    fn drop(&mut self) {
        if self.handle != INVALID_HANDLE_VALUE && !self.handle.is_null() {
            // SAFETY: the handle is owned by `self` and this is its only close.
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

    fn is_live(&self) -> bool {
        true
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

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn journal_returned_len_rejects_lengths_beyond_the_buffer() {
        assert_eq!(journal_returned_len(80, 0).ok(), Some(0));
        assert_eq!(journal_returned_len(80, 80).ok(), Some(80));
        let err = journal_returned_len(80, 81).expect_err("returned length beyond the buffer");
        assert!(matches!(err, crate::usn::UsnError::BufferTooSmall(80)));
        let err =
            journal_returned_len(80, u32::MAX).expect_err("returned length beyond the buffer");
        assert!(matches!(err, crate::usn::UsnError::BufferTooSmall(80)));
    }
}

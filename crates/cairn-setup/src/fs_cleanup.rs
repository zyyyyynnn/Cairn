// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Handle-verified deletion shared by the gui platform layer and the always-compiled
//! payload reader, so both feature builds delete through the same checked path.
//!
//! ## Design notes
//! - A tree is emptied in one pass without following a reparse point: an entry that cannot be removed now is reported instead of ending the pass.
//! - A deleted file keeps its directory entry until the last handle on it closes, so the pass reports such a file, and every folder that holds it, as still in use.

use std::path::{Path, PathBuf};

#[cfg(all(windows, feature = "gui"))]
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
#[cfg(all(windows, feature = "gui"))]
use windows_sys::Win32::Security::Authorization::{SE_FILE_OBJECT, SetSecurityInfo};
#[cfg(all(windows, feature = "gui"))]
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSID,
};
#[cfg(all(windows, feature = "gui"))]
use windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION;
#[cfg(all(windows, feature = "gui"))]
use windows_sys::Win32::Storage::FileSystem::GetFileInformationByHandle;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_TAG_INFO, FILE_DISPOSITION_FLAG_DELETE,
    FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FileAttributeTagInfo, FileDispositionInfoEx, GetFileInformationByHandleEx,
    GetFinalPathNameByHandleW, OPEN_EXISTING, SYNCHRONIZE, SetFileInformationByHandle,
    VOLUME_NAME_DOS,
};

#[cfg(windows)]
pub(crate) fn query_utf16_path<F>(query: F) -> std::io::Result<Vec<u16>>
where
    F: FnMut(*mut u16, u32) -> u32,
{
    crate::win32_path::call_wide_path_api(query)
}

#[cfg(windows)]
pub(crate) struct OwnedHandle(HANDLE);

#[cfg(windows)]
impl OwnedHandle {
    /// # Safety
    ///
    /// `handle` must be an open Win32 kernel handle exclusively owned by this guard and safe to
    /// close with `CloseHandle` on drop.
    #[cfg(feature = "gui")]
    pub(crate) unsafe fn from_raw(handle: HANDLE) -> Self {
        Self(handle)
    }

    #[cfg(feature = "gui")]
    pub(crate) fn raw(&self) -> HANDLE {
        self.0
    }

    pub(crate) fn verify(&self, expected: &Path) -> std::io::Result<u32> {
        let attributes = self.staging_attributes()?;
        let buffer = query_utf16_path(|pointer, capacity| {
            // SAFETY: the handle is open and `pointer` is writable for `capacity` code units.
            unsafe {
                GetFinalPathNameByHandleW(
                    self.0,
                    pointer,
                    capacity,
                    FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
                )
            }
        })?;
        let actual_text = String::from_utf16(&buffer).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "cleanup handle path is not valid UTF-16",
            )
        })?;
        let actual = crate::win32_path::normalized_dos_path(&actual_text);
        if actual != crate::win32_path::expand_long_dos_path(expected)? {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "cleanup handle for {} resolved to {}",
                    expected.display(),
                    actual
                ),
            ));
        }
        Ok(attributes)
    }

    pub(crate) fn delete(&self, is_dir: bool) -> std::io::Result<()> {
        // SAFETY: the handle is owned by this guard and the information structure matches the class.
        let ok = unsafe {
            if is_dir {
                let info = FILE_DISPOSITION_INFO_EX {
                    Flags: FILE_DISPOSITION_FLAG_DELETE
                        | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
                        | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
                };
                SetFileInformationByHandle(
                    self.0,
                    FileDispositionInfoEx,
                    (&raw const info).cast(),
                    size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
                )
            } else {
                let info = FILE_DISPOSITION_INFO_EX {
                    Flags: FILE_DISPOSITION_FLAG_DELETE
                        | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
                };
                SetFileInformationByHandle(
                    self.0,
                    FileDispositionInfoEx,
                    (&raw const info).cast(),
                    size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
                )
            }
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(feature = "gui")]
    pub(crate) fn file_identity(&self) -> std::io::Result<(u32, u32, u32)> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is open and `info` is the structure the call writes.
        if unsafe { GetFileInformationByHandle(self.raw(), &raw mut info) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }

    #[cfg(feature = "gui")]
    pub(crate) fn set_security(&self, owner: PSID, dacl: *mut ACL) -> std::io::Result<()> {
        // SAFETY: the handle is open with WRITE_DAC/WRITE_OWNER; `owner` and `dacl` belong to the
        // live descriptor built by `secure_staging_root`.
        let error = unsafe {
            SetSecurityInfo(
                self.raw(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION
                    | DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION,
                owner,
                std::ptr::null_mut(),
                dacl,
                std::ptr::null_mut(),
            )
        };
        if error != ERROR_SUCCESS {
            return Err(std::io::Error::from_raw_os_error(error as i32));
        }
        Ok(())
    }

    pub(crate) fn staging_attributes(&self) -> std::io::Result<u32> {
        let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
        // SAFETY: the handle is open and `info` is writable storage for the exact structure the class writes.
        if unsafe {
            GetFileInformationByHandleEx(
                self.0,
                FileAttributeTagInfo,
                (&raw mut info).cast(),
                size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(info.FileAttributes)
    }
}

#[cfg(windows)]
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: the handle was opened for this guard alone.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
pub(crate) fn open_handle(
    path: &Path,
    access: u32,
    share_mode: u32,
) -> std::io::Result<OwnedHandle> {
    let wide_path = crate::win32_wide::to_wide_path_nul_checked(path).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("path contains an embedded NUL: {}", path.display()),
        )
    })?;
    // SAFETY: `wide_path` is null-terminated and null security attributes select the defaults;
    // the returned handle is owned by the guard.
    let handle = unsafe {
        CreateFileW(
            wide_path.as_ptr(),
            access,
            share_mode,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    Ok(OwnedHandle(handle))
}

#[cfg(windows)]
pub(crate) fn open_cleanup_handle(path: &Path) -> std::io::Result<OwnedHandle> {
    open_handle(
        path,
        DELETE | SYNCHRONIZE,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
    )
}

#[cfg(windows)]
fn remove_opened_tree(
    handle: OwnedHandle,
    path: &Path,
    allow_reparse: bool,
    held: &mut Vec<PathBuf>,
) -> std::io::Result<()> {
    let attributes = handle.verify(path)?;
    let is_reparse = attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    let is_dir = attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
    if is_reparse && !allow_reparse {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "refusing to recurse into reparse directory {}",
                path.display()
            ),
        ));
    }
    if is_reparse || !is_dir {
        return delete_or_hold(handle, path, is_dir, held);
    }
    for entry in std::fs::read_dir(path)? {
        let child = match entry {
            Ok(child) => child,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let child_path = child.path();
        match open_cleanup_handle(&child_path) {
            Ok(handle) => match remove_opened_tree(handle, &child_path, true, held) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => held.push(child_path),
        }
    }
    match handle.delete(true) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => held.push(path.to_path_buf()),
    }
    Ok(())
}

#[cfg(windows)]
fn delete_or_hold(
    handle: OwnedHandle,
    path: &Path,
    is_dir: bool,
    held: &mut Vec<PathBuf>,
) -> std::io::Result<()> {
    match handle.delete(is_dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => {
            held.push(path.to_path_buf());
            return Ok(());
        }
    }
    drop(handle);
    let pending = !is_dir
        && !matches!(open_cleanup_handle(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound);
    if pending {
        held.push(path.to_path_buf());
    }
    Ok(())
}

pub(crate) fn remove_dir_tree_safe(expected_root: &Path, target: &Path) -> std::io::Result<()> {
    target.strip_prefix(expected_root).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "{} escapes expected root {}",
                target.display(),
                expected_root.display()
            ),
        )
    })?;
    remove_tree(target)
}

pub(crate) fn remove_tree(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let held = remove_tree_leftovers(path)?;
        if held.is_empty() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "still in use: {}",
                held.iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join("; ")
            )))
        }
    }
    #[cfg(not(windows))]
    {
        remove_tree_nonwindows(path)
    }
}

#[cfg(windows)]
pub(crate) fn remove_tree_leftovers(path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut held = Vec::new();
    match open_cleanup_handle(path) {
        Ok(handle) => remove_opened_tree(handle, path, false, &mut held)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => held.push(path.to_path_buf()),
    }
    Ok(held)
}

#[cfg(not(windows))]
fn remove_tree_nonwindows(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            std::fs::remove_file(path)
        }
        Ok(_) => {
            for entry in std::fs::read_dir(path)? {
                remove_tree_nonwindows(&entry?.path())?;
            }
            std::fs::remove_dir(path)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

pub(crate) struct CleanupGuard {
    path: Option<PathBuf>,
}

impl CleanupGuard {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    pub(crate) fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = remove_tree(&path);
        }
    }
}

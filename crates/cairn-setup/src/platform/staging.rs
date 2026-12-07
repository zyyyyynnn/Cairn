// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Securing the installer's staging directories and the handle-guarded deletion inside them.
//!
//! A staging root is created with a protected DACL admitting only SYSTEM and Administrators;
//! a pre-existing root is re-secured only after its attributes prove it is a real directory,
//! never a reparse point. Cleanup opens every entry by handle and verifies the resolved path
//! before deleting, so a junction planted inside the tree cannot redirect deletion outside it.

use crate::registry::{pwstr_to_string, wide};
use std::path::Path;
use std::time::SystemTime;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GENERIC_READ, GetLastError, HANDLE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetNamedSecurityInfoW, SE_FILE_OBJECT, SetSecurityInfo,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
    GetSecurityDescriptorOwner, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, CreateFileW, DELETE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_DISPOSITION_FLAG_DELETE,
    FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FileAttributeTagInfo, FileDispositionInfo, FileDispositionInfoEx,
    GetFileInformationByHandle, GetFileInformationByHandleEx, GetFinalPathNameByHandleW,
    GetFullPathNameW, GetLongPathNameW, OPEN_EXISTING, READ_CONTROL, SYNCHRONIZE,
    SetFileInformationByHandle, VOLUME_NAME_DOS, WRITE_DAC, WRITE_OWNER,
};

const STAGING_SDDL: &str = "O:BAD:P(A;OICI;GA;;;SY)(A;OICI;GA;;;BA)";

struct OwnedDescriptor(PSECURITY_DESCRIPTOR);

impl Drop for OwnedDescriptor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: LocalAlloc'd by ConvertStringSecurityDescriptorToSecurityDescriptorW or
            // GetNamedSecurityInfoW; every pointer derived from it is gone by this point.
            unsafe {
                let _ = LocalFree(self.0);
            }
        }
    }
}

pub(super) fn secure_staging_root(root: &Path) -> std::io::Result<()> {
    let sddl: Vec<u16> = STAGING_SDDL
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `sddl` is a valid null-terminated SDDL string; `descriptor` receives the allocation.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &raw mut descriptor,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let descriptor = OwnedDescriptor(descriptor);

    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut present: windows_sys::core::BOOL = 0;
    let mut defaulted: windows_sys::core::BOOL = 0;
    // SAFETY: `descriptor` is alive for the whole block, and the out-parameters point at locals.
    unsafe {
        if GetSecurityDescriptorOwner(descriptor.0, &raw mut owner, &raw mut defaulted) == 0
            || GetSecurityDescriptorDacl(
                descriptor.0,
                &raw mut present,
                &raw mut dacl,
                &raw mut defaulted,
            ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    if owner.is_null() || present == 0 || dacl.is_null() {
        return Err(std::io::Error::other(
            "the staging security descriptor is incomplete",
        ));
    }

    let path = wide(root.as_os_str());
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    // SAFETY: `path` is null-terminated and `security` stays alive across the call.
    let created = unsafe { CreateDirectoryW(path.as_ptr(), &raw const security) };
    if created == 0 {
        // SAFETY: reads the error left by the failed CreateDirectoryW.
        let error = unsafe { GetLastError() };
        if error != ERROR_ALREADY_EXISTS {
            return Err(std::io::Error::from_raw_os_error(error as i32));
        }
        secure_existing_staging_root(root, owner, dacl)?;
    }

    verify_staging_root(root)
}

pub(crate) struct OwnedHandle(HANDLE);

impl OwnedHandle {
    pub(crate) fn verify(&self, expected: &Path) -> std::io::Result<u32> {
        verify_cleanup_handle(self.0, expected)
    }

    pub(crate) fn delete(&self, is_dir: bool) -> std::io::Result<()> {
        delete_cleanup_handle(self.0, is_dir)
    }

    pub(crate) fn staging_attributes(&self) -> std::io::Result<u32> {
        staging_attributes(self.0)
    }

    pub(crate) fn file_identity(&self) -> std::io::Result<(u32, u32, u32)> {
        file_identity(self.0)
    }

    pub(crate) fn set_security(&self, owner: PSID, dacl: *mut ACL) -> std::io::Result<()> {
        // SAFETY: the handle is open with WRITE_DAC/WRITE_OWNER; `owner` and `dacl` belong to the
        // live descriptor built by `secure_staging_root`.
        let error = unsafe {
            SetSecurityInfo(
                self.0,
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
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle was opened by CreateFileW for this guard alone.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub(crate) fn open_cleanup_handle(path: &Path) -> std::io::Result<OwnedHandle> {
    let wide_path = wide(path.as_os_str());
    // SAFETY: `wide_path` is null-terminated and null security attributes select the defaults;
    // the returned handle is owned by the guard.
    let handle = unsafe {
        CreateFileW(
            wide_path.as_ptr(),
            DELETE | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(OwnedHandle(handle))
}

fn normalized_cleanup_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_start_matches(r"\\?\")
        .to_lowercase()
}

fn expand_expected_cleanup_path(path: &Path) -> std::io::Result<String> {
    let raw_wide = wide(path.as_os_str());
    let mut full_buf = vec![0u16; 32_768];
    let full_len = loop {
        // SAFETY: `raw_wide` is NUL-terminated and `full_buf` is writable for its full length.
        let len = unsafe {
            GetFullPathNameW(
                raw_wide.as_ptr(),
                full_buf.len() as u32,
                full_buf.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        };
        if len == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if (len as usize) < full_buf.len() {
            break len as usize;
        }
        full_buf.resize(len as usize + 1, 0);
    };
    full_buf[full_len] = 0;

    let mut long_buf = vec![0u16; full_len.max(32_768) + 1];
    let long_len = loop {
        // SAFETY: `full_buf` is NUL-terminated at `full_len` and `long_buf` is writable.
        let len = unsafe {
            GetLongPathNameW(
                full_buf.as_ptr(),
                long_buf.as_mut_ptr(),
                long_buf.len() as u32,
            )
        };
        if len == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if (len as usize) < long_buf.len() {
            break len as usize;
        }
        long_buf.resize(len as usize + 1, 0);
    };

    Ok(normalized_cleanup_path(Path::new(
        &String::from_utf16_lossy(&long_buf[..long_len]),
    )))
}

fn verify_cleanup_handle(handle: HANDLE, expected: &Path) -> std::io::Result<u32> {
    let attributes = staging_attributes(handle)?;
    let mut buf = vec![0u16; 32_768];
    let actual = loop {
        // SAFETY: the handle remains open and `buf` is writable for its full length.
        let len = unsafe {
            GetFinalPathNameByHandleW(
                handle,
                buf.as_mut_ptr(),
                buf.len() as u32,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        };
        if len == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if len < buf.len() as u32 {
            break normalized_cleanup_path(Path::new(&String::from_utf16_lossy(
                &buf[..len as usize],
            )));
        }
        buf.resize(len as usize + 1, 0);
    };
    if actual != expand_expected_cleanup_path(expected)? {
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

fn delete_cleanup_handle(handle: HANDLE, is_dir: bool) -> std::io::Result<()> {
    // SAFETY: the handle is owned by the caller and the information structure matches the class.
    let ok = unsafe {
        if is_dir {
            let info = FILE_DISPOSITION_INFO_EX {
                Flags: FILE_DISPOSITION_FLAG_DELETE
                    | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
                    | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
            };
            SetFileInformationByHandle(
                handle,
                FileDispositionInfoEx,
                (&raw const info).cast(),
                size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
            )
        } else {
            let info = FILE_DISPOSITION_INFO { DeleteFile: 1 };
            SetFileInformationByHandle(
                handle,
                FileDispositionInfo,
                (&raw const info).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        }
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn remove_opened_tree(
    handle: OwnedHandle,
    path: &Path,
    allow_reparse: bool,
) -> std::io::Result<()> {
    let attributes = handle.verify(path)?;
    let is_reparse = attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    let is_dir = attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
    if is_reparse {
        if !allow_reparse {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "refusing to recurse into reparse directory {}",
                    path.display()
                ),
            ));
        }
        return handle.delete(is_dir);
    }
    if !is_dir {
        return handle.delete(false);
    }
    for entry in std::fs::read_dir(path)? {
        let child = entry?;
        let child_handle = open_cleanup_handle(&child.path())?;
        remove_opened_tree(child_handle, &child.path(), true)?;
    }
    handle.delete(true)
}

pub(super) fn open_staging_directory(path: &Path, write: bool) -> std::io::Result<OwnedHandle> {
    let wide_path = wide(path.as_os_str());
    let access = if write {
        GENERIC_READ | READ_CONTROL | WRITE_DAC | WRITE_OWNER
    } else {
        GENERIC_READ | READ_CONTROL
    };
    // SAFETY: `wide_path` is null-terminated and null security attributes select the defaults;
    // the returned handle is owned by the guard.
    let handle = unsafe {
        CreateFileW(
            wide_path.as_ptr(),
            access,
            FILE_SHARE_READ,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(OwnedHandle(handle))
}

fn staging_attributes(handle: HANDLE) -> std::io::Result<u32> {
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: the handle is open and `info` is the exact structure the class writes.
    // SAFETY: the handle is open and `info` is writable for the structure the class writes.
    if unsafe {
        GetFileInformationByHandleEx(
            handle,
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

fn file_identity(handle: HANDLE) -> std::io::Result<(u32, u32, u32)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open and `info` is the structure the call writes.
    // SAFETY: the handle is open and `info` is the structure the call writes.
    if unsafe { GetFileInformationByHandle(handle, &raw mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

fn secure_existing_staging_root(root: &Path, owner: PSID, dacl: *mut ACL) -> std::io::Result<()> {
    let handle = open_staging_directory(root, true)?;
    check_staging_attributes(handle.staging_attributes()?)?;
    handle.set_security(owner, dacl)?;
    let secured = handle.file_identity()?;
    let named = open_staging_directory(root, false)?;
    check_staging_attributes(named.staging_attributes()?)?;
    if named.file_identity()? != secured {
        return Err(std::io::Error::other(
            "the installer staging directory changed while it was secured",
        ));
    }
    Ok(())
}

pub(super) fn check_staging_attributes(attributes: u32) -> std::io::Result<()> {
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(std::io::Error::other(
            "the installer staging directory is a reparse point",
        ));
    }
    if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(std::io::Error::other(
            "the installer staging path is not a directory",
        ));
    }
    Ok(())
}

fn verify_staging_root(root: &Path) -> std::io::Result<()> {
    let path = wide(root.as_os_str());
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `path` is null-terminated and the descriptor is freed by the guard below; null
    // out-parameters skip the owner/group/DACL/SACL slots this check does not need.
    let error = unsafe {
        GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if error != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(error as i32));
    }
    let descriptor = OwnedDescriptor(descriptor);

    let mut owner: PSID = std::ptr::null_mut();
    let mut defaulted: windows_sys::core::BOOL = 0;
    let mut present: windows_sys::core::BOOL = 0;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut control: u16 = 0;
    let mut revision = 0u32;
    // SAFETY: `descriptor` is alive for the whole block; the pointers are read-only views into it.
    unsafe {
        if GetSecurityDescriptorOwner(descriptor.0, &raw mut owner, &raw mut defaulted) == 0
            || GetSecurityDescriptorDacl(
                descriptor.0,
                &raw mut present,
                &raw mut dacl,
                &raw mut defaulted,
            ) == 0
            || GetSecurityDescriptorControl(descriptor.0, &raw mut control, &raw mut revision) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    if present == 0 || dacl.is_null() || control & SE_DACL_PROTECTED == 0 {
        return Err(std::io::Error::other(
            "the staging directory lost its protected DACL",
        ));
    }

    let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: `owner` points into `descriptor`; the returned string is released below.
    if unsafe { ConvertSidToStringSidW(owner, &raw mut text) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if text.is_null() {
        return Err(std::io::Error::other("the staging owner SID is unreadable"));
    }
    // SAFETY: `text` is the null-terminated string returned by ConvertSidToStringSidW above.
    let owner_text = unsafe { pwstr_to_string(text) };
    // SAFETY: `text` is the LocalAlloc'd string returned by ConvertSidToStringSidW.
    unsafe {
        let _ = LocalFree(text as *mut std::ffi::c_void);
    }
    if owner_text != "S-1-5-32-544" && owner_text != "S-1-5-18" {
        return Err(std::io::Error::other(format!(
            "the staging directory is owned by {owner_text}"
        )));
    }
    Ok(())
}

pub(super) fn sweep_stale_staging(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let age = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .unwrap_or_default();
        if !is_stale_staging_entry(&name, age) {
            continue;
        }
        if metadata.is_dir() {
            let _ = std::fs::remove_dir_all(entry.path());
        } else {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub(super) fn is_stale_staging_entry(name: &str, age: std::time::Duration) -> bool {
    const A_DAY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
    age >= A_DAY && name.starts_with("payload-")
}

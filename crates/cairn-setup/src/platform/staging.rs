// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Securing the installer's staging directories and the handle-guarded deletion inside them.
//!
//! A staging root is created with a protected DACL admitting only SYSTEM and Administrators;
//! a pre-existing root is re-secured only after its attributes prove it is a real directory,
//! never a reparse point. Cleanup opens every entry by handle and verifies the resolved path
//! before deleting, so a junction planted inside the tree cannot redirect deletion outside it.

use super::handles::LocalAllocGuard;
use crate::fs_cleanup::OwnedHandle;
use crate::registry::pwstr_to_string;
use crate::win32_descriptor::OwnedDescriptor;
use std::path::Path;
use std::time::SystemTime;
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GENERIC_READ, GetLastError,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
    GetSecurityDescriptorOwner, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SE_DACL_PROTECTED, SECURITY_ATTRIBUTES,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ,
    READ_CONTROL, WRITE_DAC, WRITE_OWNER,
};

const STAGING_SDDL: &str = "O:BAD:P(A;OICI;GA;;;SY)(A;OICI;GA;;;BA)";

pub(super) fn secure_staging_root(root: &Path) -> std::io::Result<()> {
    let sddl: Vec<u16> = crate::win32_wide::to_wide_nul(STAGING_SDDL);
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
    // SAFETY: `descriptor` was allocated by the producing API above for this guard alone.
    let descriptor = unsafe { OwnedDescriptor::from_raw(descriptor) };

    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut present: windows_sys::core::BOOL = 0;
    let mut defaulted: windows_sys::core::BOOL = 0;
    // SAFETY: `descriptor` is alive for the whole block, and the out-parameters point at locals.
    unsafe {
        if GetSecurityDescriptorOwner(descriptor.as_raw(), &raw mut owner, &raw mut defaulted) == 0
            || GetSecurityDescriptorDacl(
                descriptor.as_raw(),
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

    let path = crate::win32_wide::to_wide_path_nul_checked(root).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("staging path contains an embedded NUL: {}", root.display()),
        )
    })?;
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.as_raw(),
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

pub(super) fn open_staging_directory(path: &Path, write: bool) -> std::io::Result<OwnedHandle> {
    let access = if write {
        GENERIC_READ | READ_CONTROL | WRITE_DAC | WRITE_OWNER
    } else {
        GENERIC_READ | READ_CONTROL
    };
    crate::fs_cleanup::open_handle(path, access, FILE_SHARE_READ)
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
    let handle = open_staging_directory(root, false)?;
    let attributes = handle.verify(root)?;
    check_staging_attributes(attributes)?;
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `handle` is the verified staging directory opened with READ_CONTROL, and the
    // descriptor is freed by the guard below; null out-parameters skip the
    // owner/group/DACL/SACL slots this check does not need.
    let error = unsafe {
        GetSecurityInfo(
            handle.raw(),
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
    // SAFETY: `descriptor` was allocated by the producing API above for this guard alone.
    let descriptor = unsafe { OwnedDescriptor::from_raw(descriptor) };

    let mut owner: PSID = std::ptr::null_mut();
    let mut defaulted: windows_sys::core::BOOL = 0;
    let mut present: windows_sys::core::BOOL = 0;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut control: u16 = 0;
    let mut revision = 0u32;
    // SAFETY: `descriptor` is alive for the whole block; the pointers are read-only views into it.
    unsafe {
        if GetSecurityDescriptorOwner(descriptor.as_raw(), &raw mut owner, &raw mut defaulted) == 0
            || GetSecurityDescriptorDacl(
                descriptor.as_raw(),
                &raw mut present,
                &raw mut dacl,
                &raw mut defaulted,
            ) == 0
            || GetSecurityDescriptorControl(
                descriptor.as_raw(),
                &raw mut control,
                &raw mut revision,
            ) == 0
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
    // SAFETY: `text` was allocated by `ConvertSidToStringSidW` and must be freed with `LocalFree`.
    let text_guard = unsafe { LocalAllocGuard::new(text.cast()) };
    // SAFETY: `text` is the null-terminated string returned by ConvertSidToStringSidW above
    // and stays alive until the guard drops at the end of this function.
    let owner_text = unsafe { pwstr_to_string(text_guard.as_ptr() as *const u16) };
    if owner_text != "S-1-5-32-544" && owner_text != "S-1-5-18" {
        return Err(std::io::Error::other(format!(
            "the staging directory is owned by {owner_text}"
        )));
    }
    Ok(())
}

pub(super) fn sweep_stale_entries<F>(root: &Path, mut is_stale: F)
where
    F: FnMut(&str, std::time::Duration, &std::fs::Metadata) -> bool,
{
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
        if !is_stale(&name, age, &metadata) {
            continue;
        }
        if let Err(error) = crate::fs_cleanup::remove_tree(&entry.path()) {
            tracing::warn!(
                "stale staging cleanup failed for {}: {error}",
                entry.path().display()
            );
        }
    }
}

pub(super) fn sweep_stale_staging(root: &Path) {
    sweep_stale_entries(root, |name, age, _metadata| {
        is_stale_staging_entry(name, age)
    });
}

pub(super) fn is_stale_staging_entry(name: &str, age: std::time::Duration) -> bool {
    const A_DAY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
    age >= A_DAY && name.starts_with("payload-")
}

#[cfg(test)]
mod tests {
    use super::STAGING_SDDL;

    #[test]
    fn staging_sddl_admits_only_system_and_administrators() {
        assert_eq!(STAGING_SDDL, "O:BAD:P(A;OICI;GA;;;SY)(A;OICI;GA;;;BA)");
        assert!(
            !STAGING_SDDL.contains("(D;"),
            "no deny ACEs: {STAGING_SDDL}"
        );
        assert!(
            !STAGING_SDDL.contains("(AU;"),
            "no audit ACEs: {STAGING_SDDL}"
        );
    }
}

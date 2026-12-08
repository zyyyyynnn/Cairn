// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Windows DACL inspection, privilege adjustment, and restricted-descriptor enforcement.

use super::{DataDirectoryError, PathTrust, RESTRICTED_SDDL};
use crate::win32_descriptor::OwnedDescriptor;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_NOT_ALL_ASSIGNED, ERROR_SUCCESS, GetLastError, HANDLE, LUID, LocalFree,
    SetLastError, WIN32_ERROR,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    ConvertStringSidToSidW, GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
    SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, AdjustTokenPrivileges, DACL_SECURITY_INFORMATION,
    EqualSid, GetAce, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
    GetSecurityDescriptorOwner, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SE_DACL_PROTECTED, SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME, SE_TAKE_OWNERSHIP_NAME,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ALL_ACCESS, FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const GENERIC_ALL: u32 = 0x1000_0000;
const FILE_ALL_ACCESS_MASK: u32 = FILE_ALL_ACCESS;

fn is_full_control(mask: u32) -> bool {
    mask == GENERIC_ALL || mask == FILE_ALL_ACCESS_MASK
}
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const SID_LOCAL_SYSTEM: &str = "S-1-5-18";
const SID_BUILTIN_ADMINISTRATORS: &str = "S-1-5-32-544";
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;

struct OwnedSid(PSID);

impl Drop for OwnedSid {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the block was allocated by `ConvertStringSidToSidW` and the SID is not
            // used after this point.
            unsafe {
                let _ = LocalFree(self.0);
            }
        }
    }
}

struct OwnedToken(HANDLE);

impl Drop for OwnedToken {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle is the one `OpenProcessToken` wrote for this guard alone and
            // no other handle is wrapped here, so closing it cannot invalidate anything in use.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn to_wide(path: &Path) -> Option<Vec<u16>> {
    crate::win32_wide::to_wide_path_nul_checked(path)
}

fn wide_or_inspect_error(path: &Path) -> Result<Vec<u16>, DataDirectoryError> {
    to_wide(path).ok_or_else(|| DataDirectoryError::Inspect {
        path: path.to_path_buf(),
        reason: "path contains an embedded NUL".to_string(),
    })
}

fn wide_or_repair_error(path: &Path) -> Result<Vec<u16>, DataDirectoryError> {
    to_wide(path).ok_or_else(|| DataDirectoryError::Repair {
        path: path.to_path_buf(),
        reason: "path contains an embedded NUL".to_string(),
    })
}

fn describe_win32(code: WIN32_ERROR) -> String {
    std::io::Error::from_raw_os_error(code as i32).to_string()
}

fn last_os_error() -> String {
    // SAFETY: reads the calling thread's last-error value, set by the call that just failed.
    let code = unsafe { GetLastError() };
    describe_win32(code)
}

fn wide_to_string(ptr: *const u16) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let mut len = 0usize;
    // SAFETY: the caller passes a null-terminated string, so the loop stops at its terminator.
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: the loop established `len` readable UTF-16 units.
    Some(String::from_utf16_lossy(unsafe {
        std::slice::from_raw_parts(ptr, len)
    }))
}

fn is_reparse_point(path: &Path) -> bool {
    let Some(wide) = to_wide(path) else {
        return false;
    };
    // SAFETY: `wide` is a null-terminated UTF-16 path kept alive across the call.
    let attributes = unsafe { GetFileAttributesW(wide.as_ptr()) };
    attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

fn trusted_sid(text: &str) -> Option<OwnedSid> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let mut sid: PSID = std::ptr::null_mut();
    // SAFETY: `wide` holds a valid null-terminated SID string; the LocalAlloc'd result is owned
    // by `OwnedSid` from here on.
    if unsafe { ConvertStringSidToSidW(wide.as_ptr(), &raw mut sid) } == 0 {
        return None;
    }
    Some(OwnedSid(sid))
}

fn sid_to_string(sid: PSID) -> String {
    let mut wide: *mut u16 = std::ptr::null_mut();
    // SAFETY: `sid` points at a valid SID inside a descriptor that outlives this call. The
    // converted string is copied into a Rust String and its LocalAlloc'd buffer is freed.
    unsafe {
        if ConvertSidToStringSidW(sid, &raw mut wide) == 0 || wide.is_null() {
            return "<unrenderable-sid>".to_string();
        }
        let text = wide_to_string(wide).unwrap_or_default();
        let _ = LocalFree(wide.cast());
        text
    }
}

fn is_trusted_sid(sid: PSID, trusted: &[OwnedSid]) -> bool {
    if sid.is_null() {
        return false;
    }
    trusted.iter().any(|candidate| {
        // SAFETY: both `sid` and `candidate.0` are valid SIDs and `EqualSid` only reads them.
        let equal = unsafe { EqualSid(sid, candidate.0) };
        equal != 0
    })
}

fn read_descriptor(path: &Path) -> Result<Option<OwnedDescriptor>, DataDirectoryError> {
    let wide = wide_or_inspect_error(path)?;
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `wide` is a null-terminated path. Only the descriptor pointer is written here; the
    // SID and ACL pointers it yields are read while the descriptor is alive.
    let error = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if error == ERROR_SUCCESS {
        // SAFETY: descriptor was allocated by the producing API above.
        return Ok(Some(unsafe { OwnedDescriptor::from_raw(descriptor) }));
    }
    if error == ERROR_FILE_NOT_FOUND || error == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    Err(DataDirectoryError::Inspect {
        path: path.to_path_buf(),
        reason: describe_win32(error),
    })
}

pub fn inspect(path: &Path) -> Result<Option<PathTrust>, DataDirectoryError> {
    let Some(descriptor) = read_descriptor(path)? else {
        return Ok(None);
    };
    let trusted: Vec<OwnedSid> = [SID_LOCAL_SYSTEM, SID_BUILTIN_ADMINISTRATORS]
        .into_iter()
        .filter_map(trusted_sid)
        .collect();

    let mut owner: PSID = std::ptr::null_mut();
    let mut owner_defaulted = 0i32;
    // SAFETY: `descriptor` is a live self-describing descriptor owned by the guard; `owner` is a
    // writable out-parameter.
    if unsafe {
        GetSecurityDescriptorOwner(
            descriptor.as_raw(),
            &raw mut owner,
            &raw mut owner_defaulted,
        )
    } == 0
    {
        return Err(DataDirectoryError::Inspect {
            path: path.to_path_buf(),
            reason: "descriptor carries no owner".to_string(),
        });
    }

    let mut dacl_present = 0i32;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut dacl_defaulted = 0i32;
    // SAFETY: as above; the returned DACL pointer lives as long as `descriptor`.
    if unsafe {
        GetSecurityDescriptorDacl(
            descriptor.as_raw(),
            &raw mut dacl_present,
            &raw mut dacl,
            &raw mut dacl_defaulted,
        )
    } == 0
    {
        return Err(DataDirectoryError::Inspect {
            path: path.to_path_buf(),
            reason: "descriptor DACL could not be read".to_string(),
        });
    }

    let mut control = 0u16;
    let mut revision = 0u32;
    // SAFETY: as above; both out-parameters are writable and the descriptor stays alive.
    if unsafe {
        GetSecurityDescriptorControl(descriptor.as_raw(), &raw mut control, &raw mut revision)
    } == 0
    {
        return Err(DataDirectoryError::Inspect {
            path: path.to_path_buf(),
            reason: "descriptor control flags could not be read".to_string(),
        });
    }

    let mut grants = Vec::new();
    let ace_count = if dacl_present == 0 {
        grants.push("no DACL present".to_string());
        0
    } else if dacl.is_null() {
        grants.push("NULL DACL grants universal access".to_string());
        0
    } else {
        // SAFETY: a non-null DACL returned by the descriptor is live for this borrow.
        unsafe { (*dacl).AceCount as usize }
    };

    for index in 0..ace_count {
        let mut entry: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: `dacl` is non-null and `index` indexes its `AceCount` entries.
        if unsafe { GetAce(dacl as *const ACL, index as u32, &raw mut entry) } == 0 {
            grants.push(format!("ACE #{index} could not be read"));
            continue;
        }
        // SAFETY: GetAce returned a pointer to a well-formed ACE inside `dacl`.
        let header = unsafe { &*(entry as *const ACE_HEADER) };
        if header.AceType != ACCESS_ALLOWED_ACE_TYPE {
            grants.push(format!("ACE #{index} type {}", header.AceType));
            continue;
        }
        if header.AceFlags != 0 {
            grants.push(format!("ACE #{index} flags {:#04x}", header.AceFlags));
            continue;
        }
        // SAFETY: the entry was validated as an ACCESS_ALLOWED_ACE just above.
        let ace = unsafe { &*(entry as *const ACCESS_ALLOWED_ACE) };
        let sid =
            entry.wrapping_byte_add(core::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart)) as PSID;
        if !is_trusted_sid(sid, &trusted) {
            grants.push(format!("{} holds {:#010x}", sid_to_string(sid), ace.Mask));
        } else if !is_full_control(ace.Mask) {
            grants.push(format!(
                "{} holds a partial mask {:#010x}",
                sid_to_string(sid),
                ace.Mask
            ));
        }
    }

    let acl_compliant =
        ace_count == trusted.len() && grants.is_empty() && (control & SE_DACL_PROTECTED) != 0;

    Ok(Some(PathTrust {
        path: path.to_path_buf(),
        owner: sid_to_string(owner),
        owner_trusted: is_trusted_sid(owner, &trusted),
        acl_compliant,
        untrusted_grants: grants,
    }))
}

struct ParsedDescriptor {
    descriptor: OwnedDescriptor,
}

impl ParsedDescriptor {
    fn dacl(&self) -> Option<*const ACL> {
        let mut present = 0i32;
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut defaulted = 0i32;
        // SAFETY: `self.descriptor` is a valid self-relative descriptor and the ACL it yields
        // lives as long as the borrow of self.
        if unsafe {
            GetSecurityDescriptorDacl(
                self.descriptor.as_raw(),
                &raw mut present,
                &raw mut dacl,
                &raw mut defaulted,
            )
        } == 0
        {
            return None;
        }
        (!dacl.is_null() && present != 0).then_some(dacl as *const ACL)
    }

    fn owner(&self) -> Option<PSID> {
        let mut owner: PSID = std::ptr::null_mut();
        let mut defaulted = 0i32;
        // SAFETY: as in `dacl`; the SID pointer belongs to the borrowed descriptor.
        if unsafe {
            GetSecurityDescriptorOwner(self.descriptor.as_raw(), &raw mut owner, &raw mut defaulted)
        } == 0
        {
            return None;
        }
        (!owner.is_null()).then_some(owner)
    }
}

fn parse_descriptor(path: &Path, sddl: &str) -> Result<ParsedDescriptor, DataDirectoryError> {
    let wide_sddl: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let mut raw_descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `wide_sddl` is a valid null-terminated SDDL string and `raw_descriptor` is a
    // writable out pointer; the optional size out-parameter is explicitly null.
    let parsed_ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide_sddl.as_ptr(),
            SDDL_REVISION_1,
            &raw mut raw_descriptor,
            std::ptr::null_mut(),
        )
    };
    if parsed_ok == 0 {
        return Err(DataDirectoryError::Repair {
            path: path.to_path_buf(),
            reason: format!("{sddl} could not be parsed"),
        });
    }
    let parsed = ParsedDescriptor {
        // SAFETY: raw_descriptor was allocated by the producing API above.
        descriptor: unsafe { OwnedDescriptor::from_raw(raw_descriptor) },
    };
    if parsed.dacl().is_none() {
        return Err(DataDirectoryError::Repair {
            path: path.to_path_buf(),
            reason: format!("{sddl} carries no readable DACL"),
        });
    }
    Ok(parsed)
}

fn apply_dacl(
    path: &Path,
    parsed: &ParsedDescriptor,
) -> Result<Option<String>, DataDirectoryError> {
    let wide_path = wide_or_repair_error(path)?;
    let dacl = parsed.dacl().ok_or_else(|| DataDirectoryError::Repair {
        path: path.to_path_buf(),
        reason: "descriptor built from the SDDL holds no DACL".to_string(),
    })?;
    // SAFETY: `wide_path` is a null-terminated path; `parsed` is borrowed across the call, so the
    // ACL pointer stays valid. Owner and group are NULL and their bits are clear, so the stored
    // identity is untouched.
    let error = unsafe {
        SetNamedSecurityInfoW(
            wide_path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            dacl,
            std::ptr::null(),
        )
    };
    Ok(if error == ERROR_SUCCESS {
        None
    } else {
        Some(describe_win32(error))
    })
}

fn adjust_privilege(
    label: &str,
    name: windows_sys::core::PCWSTR,
    enable: bool,
) -> Result<bool, String> {
    let mut luid = LUID {
        LowPart: 0,
        HighPart: 0,
    };
    // SAFETY: `luid` is a writable out-parameter kept alive across the call; a null system name
    // selects the local machine, and `name` is a static wide string.
    if unsafe { LookupPrivilegeValueW(std::ptr::null(), name, &raw mut luid) } == 0 {
        return Err(format!(
            "{label} could not be resolved: {}",
            last_os_error()
        ));
    }

    let mut raw_token: HANDLE = std::ptr::null_mut();
    // SAFETY: `GetCurrentProcess` yields the current-process pseudo-handle, which is what
    // `OpenProcessToken` expects and must never be closed; `raw_token` is written only on
    // success and the real handle it then holds is moved into the guard below.
    if unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY | TOKEN_ADJUST_PRIVILEGES,
            &raw mut raw_token,
        )
    } == 0
    {
        return Err(format!(
            "this process token could not be opened: {}",
            last_os_error()
        ));
    }
    let token = OwnedToken(raw_token);

    let request = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: if enable { SE_PRIVILEGE_ENABLED } else { 0 },
        }],
    };
    let mut previous = TOKEN_PRIVILEGES::default();
    let mut previous_length = 0u32;

    // SAFETY: `token.0` stays live because the guard owns it for the whole call; `request` and
    // `previous` are one-entry `TOKEN_PRIVILEGES` values that outlive it, and the buffer length
    // passed is the exact size of `previous`, so nothing is written outside it.
    // See docs/engineering/ipc-security.md#4-权限使用
    let adjusted = unsafe {
        SetLastError(ERROR_SUCCESS);
        AdjustTokenPrivileges(
            token.0,
            0,
            &request,
            size_of::<TOKEN_PRIVILEGES>() as u32,
            &raw mut previous,
            &raw mut previous_length,
        )
    };
    if adjusted == 0 {
        return Err(format!(
            "{label} could not be adjusted: {}",
            last_os_error()
        ));
    }

    // SAFETY: reads the calling thread's last error, which since it was cleared can only have been
    // set by the adjustment above.
    let code = unsafe { GetLastError() };
    if code != ERROR_SUCCESS {
        return Err(if code == ERROR_NOT_ALL_ASSIGNED {
            "it is not part of this process token".to_string()
        } else {
            describe_win32(code)
        });
    }

    Ok(previous.Privileges[0].Attributes & SE_PRIVILEGE_ENABLED == SE_PRIVILEGE_ENABLED)
}

pub fn enable_take_ownership_privilege() -> Result<bool, String> {
    adjust_privilege("SeTakeOwnershipPrivilege", SE_TAKE_OWNERSHIP_NAME, true)
}

pub fn enable_restore_privilege() -> Result<bool, String> {
    adjust_privilege("SeRestorePrivilege", SE_RESTORE_NAME, true)
}

pub fn disable_restore_privilege() -> Result<(), String> {
    adjust_privilege("SeRestorePrivilege", SE_RESTORE_NAME, false).map(|_| ())
}

fn apply_owner(
    path: &Path,
    parsed: &ParsedDescriptor,
) -> Result<Option<String>, DataDirectoryError> {
    let wide_path = wide_or_repair_error(path)?;
    let Some(owner) = parsed.owner() else {
        return Ok(Some(
            "the descriptor of this path exposes no owner SID".to_string(),
        ));
    };
    // SAFETY: as in `apply_dacl`; the borrowed descriptor keeps the owner SID valid.
    let error = unsafe {
        SetNamedSecurityInfoW(
            wide_path.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            owner,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    Ok(if error == ERROR_SUCCESS {
        None
    } else {
        Some(describe_win32(error))
    })
}

// See docs/engineering/ipc-security.md#4-权限使用.
pub fn enforce(path: &Path) -> Result<(), DataDirectoryError> {
    if is_reparse_point(path) {
        return Err(DataDirectoryError::ReparsePoint {
            path: path.to_path_buf(),
        });
    }

    let before = inspect(path)?.ok_or_else(|| DataDirectoryError::Inspect {
        path: path.to_path_buf(),
        reason: "path does not exist".to_string(),
    })?;
    let parsed = parse_descriptor(path, RESTRICTED_SDDL)?;

    if let Some(reason) = apply_dacl(path, &parsed)? {
        return Err(DataDirectoryError::Repair {
            path: path.to_path_buf(),
            reason,
        });
    }

    if before.owner_trusted {
        return verify(path, true);
    }

    let owner_failure = apply_owner(path, &parsed)?;
    verify(path, owner_failure.is_none())?;
    match owner_failure {
        None => Ok(()),
        Some(reason) => {
            tracing::warn!(
                "locked down {} to SYSTEM/Administrators but could not restore its owner: {reason}",
                path.display()
            );
            Err(DataDirectoryError::Ownership {
                path: path.to_path_buf(),
                owner: before.owner,
                reason,
            })
        }
    }
}

fn verify(path: &Path, require_trusted_owner: bool) -> Result<(), DataDirectoryError> {
    let after = inspect(path)?.ok_or_else(|| DataDirectoryError::NotRemediated {
        path: path.to_path_buf(),
        detail: "path disappeared during repair".to_string(),
    })?;
    let owner_ok = !require_trusted_owner || after.owner_trusted;
    if after.acl_compliant && owner_ok {
        tracing::info!(
            "enforced SYSTEM/Administrators descriptor on {}",
            path.display()
        );
        return Ok(());
    }
    Err(DataDirectoryError::NotRemediated {
        path: PathBuf::from(path),
        detail: after.summary(),
    })
}

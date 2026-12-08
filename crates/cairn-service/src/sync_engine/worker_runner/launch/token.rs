// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Restricted token creation for isolated worker launch.

use super::OwnedHandle;

#[cfg(windows)]
fn enable_process_privileges(names: [&str; 2]) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_NOT_ALL_ASSIGNED, ERROR_SUCCESS, GetLastError, HANDLE, LUID,
        SetLastError,
    };
    use windows_sys::Win32::Security::{
        AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: token receives the current process token handle opened for this call alone.
    if unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &raw mut token,
        )
    } == 0
    {
        // SAFETY: the failed open set the thread-local last-error value.
        let code = unsafe { GetLastError() };
        return Err(format!(
            "could not open process token to enable worker launch privileges: {}",
            std::io::Error::from_raw_os_error(code as i32)
        ));
    }
    let mut failure: Option<String> = None;
    for name in names {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut luid = LUID::default();
        // SAFETY: wide is null-terminated and luid receives the privilege identifier.
        if unsafe { LookupPrivilegeValueW(std::ptr::null(), wide.as_ptr(), &mut luid) } == 0 {
            // SAFETY: the failed lookup set the thread-local last-error value.
            let code = unsafe { GetLastError() };
            failure = Some(format!(
                "could not look up {name}: {}",
                std::io::Error::from_raw_os_error(code as i32)
            ));
            break;
        }
        let privileges = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        // SAFETY: this call only sets the cleared thread-local last-error value used by the partial-assignment check.
        unsafe {
            SetLastError(0);
        }
        // SAFETY: token grants adjust rights and privileges describes the single privilege being enabled.
        let adjusted = unsafe {
            AdjustTokenPrivileges(
                token,
                0,
                &privileges,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if adjusted == 0 {
            // SAFETY: the failed adjustment set the thread-local last-error value.
            let code = unsafe { GetLastError() };
            failure = Some(format!(
                "could not enable {name}: {}",
                std::io::Error::from_raw_os_error(code as i32)
            ));
            break;
        }
        // SAFETY: the partially assigned adjustment set the thread-local last-error value; ERROR_NOT_ALL_ASSIGNED means the privilege is not held and process creation stays the fail-closed gate.
        let code = unsafe { GetLastError() };
        if code != ERROR_SUCCESS && code != ERROR_NOT_ALL_ASSIGNED {
            failure = Some(format!(
                "could not enable {name}: {}",
                std::io::Error::from_raw_os_error(code as i32)
            ));
            break;
        }
    }
    // SAFETY: token was opened above and is not retained after this call.
    unsafe {
        let _ = CloseHandle(token);
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

#[cfg(windows)]
fn privileges_to_delete(
    source: windows_sys::Win32::Foundation::HANDLE,
) -> Result<Vec<windows_sys::Win32::Security::LUID_AND_ATTRIBUTES>, String> {
    use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, GetLastError, LUID};
    use windows_sys::Win32::Security::{
        GetTokenInformation, LookupPrivilegeValueW, TOKEN_INFORMATION_CLASS, TokenPrivileges,
    };

    let mut needed: u32 = 0;
    // SAFETY: a null buffer with a zero length queries the required size and only writes the count.
    let sized = unsafe {
        GetTokenInformation(
            source,
            TokenPrivileges as TOKEN_INFORMATION_CLASS,
            std::ptr::null_mut(),
            0,
            &raw mut needed,
        )
    };
    if sized == 0 {
        // SAFETY: the failed sizing query set the thread-local last-error value.
        let code = unsafe { GetLastError() };
        if code != ERROR_INSUFFICIENT_BUFFER {
            return Err(format!(
                "could not size service token privileges for CairnWorker: {}",
                std::io::Error::from_raw_os_error(code as i32)
            ));
        }
        if needed == 0 {
            return Err("service token privilege size query reported zero".to_string());
        }
    }
    let capacity = needed;
    let mut buffer = vec![0u8; capacity as usize];
    let mut written: u32 = 0;
    // SAFETY: buffer is sized by the query above and receives the token privileges.
    if unsafe {
        GetTokenInformation(
            source,
            TokenPrivileges as TOKEN_INFORMATION_CLASS,
            buffer.as_mut_ptr().cast(),
            capacity,
            &raw mut written,
        )
    } == 0
    {
        // SAFETY: the failed query set the thread-local last-error value.
        let code = unsafe { GetLastError() };
        return Err(format!(
            "could not read service token privileges for CairnWorker: {}",
            std::io::Error::from_raw_os_error(code as i32)
        ));
    }
    if written < 4 || written > capacity {
        return Err("service token privilege list has an inconsistent length".to_string());
    }
    let written = written as usize;
    buffer.truncate(written);
    let wide: Vec<u16> = "SeChangeNotifyPrivilege"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut retained = LUID::default();
    // SAFETY: wide is null-terminated and retained receives the privilege identifier.
    if unsafe { LookupPrivilegeValueW(std::ptr::null(), wide.as_ptr(), &mut retained) } == 0 {
        // SAFETY: the failed lookup set the thread-local last-error value.
        let code = unsafe { GetLastError() };
        return Err(format!(
            "could not look up SeChangeNotifyPrivilege for CairnWorker: {}",
            std::io::Error::from_raw_os_error(code as i32)
        ));
    }
    let count = u32::from_le_bytes(buffer[0..4].try_into().expect("four-byte count")) as usize;
    let entry_size = std::mem::size_of::<windows_sys::Win32::Security::LUID_AND_ATTRIBUTES>();
    let entries_end = 4usize
        .checked_add(
            count
                .checked_mul(entry_size)
                .ok_or_else(|| "service token privilege list is too large".to_string())?,
        )
        .ok_or_else(|| "service token privilege list is too large".to_string())?;
    if entries_end != written || !(written - 4).is_multiple_of(entry_size) {
        return Err("service token privilege list length does not match its count".to_string());
    }
    let low_offset = std::mem::offset_of!(LUID, LowPart);
    let high_offset = std::mem::offset_of!(LUID, HighPart);
    let attributes_offset = std::mem::offset_of!(
        windows_sys::Win32::Security::LUID_AND_ATTRIBUTES,
        Attributes
    );
    let low_size = std::mem::size_of::<u32>();
    let high_size = std::mem::size_of::<i32>();
    let attributes_size = std::mem::size_of::<u32>();
    let mut delete = Vec::with_capacity(count);
    let mut retained_found = false;
    let mut retained_enabled = false;
    for index in 0..count {
        let offset = 4 + index * entry_size;
        let luid = LUID {
            LowPart: u32::from_le_bytes(
                buffer[offset + low_offset..offset + low_offset + low_size]
                    .try_into()
                    .expect("four-byte low part"),
            ),
            HighPart: i32::from_le_bytes(
                buffer[offset + high_offset..offset + high_offset + high_size]
                    .try_into()
                    .expect("four-byte high part"),
            ),
        };
        let attributes = u32::from_le_bytes(
            buffer[offset + attributes_offset..offset + attributes_offset + attributes_size]
                .try_into()
                .expect("four-byte attributes"),
        );
        if (luid.LowPart, luid.HighPart) == (retained.LowPart, retained.HighPart) {
            retained_found = true;
            retained_enabled = attributes & windows_sys::Win32::Security::SE_PRIVILEGE_ENABLED != 0;
        } else {
            delete.push(windows_sys::Win32::Security::LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: attributes,
            });
        }
    }
    if !retained_found || !retained_enabled {
        return Err(
            "SeChangeNotifyPrivilege must be present and enabled in the service token".to_string(),
        );
    }
    Ok(delete)
}

#[cfg(windows)]
pub(super) fn restricted_worker_token() -> Result<OwnedHandle, String> {
    enable_process_privileges(["SeAssignPrimaryTokenPrivilege", "SeIncreaseQuotaPrivilege"])?;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE};
    use windows_sys::Win32::Security::{
        CreateRestrictedToken, DuplicateTokenEx, SecurityIdentification, TOKEN_ASSIGN_PRIMARY,
        TOKEN_DUPLICATE, TOKEN_QUERY, TokenPrimary,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut source: HANDLE = std::ptr::null_mut();
    // SAFETY: source receives the process token handle opened for this call alone.
    if unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_DUPLICATE | TOKEN_QUERY,
            &raw mut source,
        )
    } == 0
    {
        // SAFETY: the failed open set the thread-local last-error value.
        let code = unsafe { GetLastError() };
        return Err(format!(
            "could not open service token for CairnWorker: {}",
            std::io::Error::from_raw_os_error(code as i32)
        ));
    }
    let delete_privileges = match privileges_to_delete(source) {
        Ok(list) => list,
        Err(error) => {
            // SAFETY: source was opened above and is not retained after this failure.
            unsafe {
                let _ = CloseHandle(source);
            }
            return Err(error);
        }
    };
    let Ok(delete_count) = u32::try_from(delete_privileges.len()) else {
        // SAFETY: source was opened above and is not retained after this failure.
        unsafe {
            let _ = CloseHandle(source);
        }
        return Err(
            "service token privilege list is too large to delete for CairnWorker".to_string(),
        );
    };
    let delete_pointer = if delete_privileges.is_empty() {
        std::ptr::null()
    } else {
        delete_privileges.as_ptr()
    };
    let mut restricted: HANDLE = std::ptr::null_mut();
    // SAFETY: source grants TOKEN_DUPLICATE, no SID is disabled, the delete list names every
    // source privilege except SeChangeNotifyPrivilege, and restricted receives the new handle.
    let created = unsafe {
        CreateRestrictedToken(
            source,
            0,
            0,
            std::ptr::null(),
            delete_count,
            delete_pointer,
            0,
            std::ptr::null(),
            &raw mut restricted,
        )
    };
    if created == 0 {
        // SAFETY: the failed creation set the thread-local last-error value.
        let code = unsafe { GetLastError() };
        // SAFETY: source was opened above and is not retained after this failure.
        unsafe {
            let _ = CloseHandle(source);
        }
        return Err(format!(
            "could not create restricted token for CairnWorker: {}",
            std::io::Error::from_raw_os_error(code as i32)
        ));
    }
    // SAFETY: source was opened above and is not needed after restricted-token creation.
    unsafe {
        let _ = CloseHandle(source);
    }
    let mut primary: HANDLE = std::ptr::null_mut();
    // SAFETY: restricted received the new token, the security attributes are absent, and
    // primary receives a primary token carrying the access CreateProcessAsUserW requires.
    let duplicated = unsafe {
        DuplicateTokenEx(
            restricted,
            TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY,
            std::ptr::null(),
            SecurityIdentification,
            TokenPrimary,
            &raw mut primary,
        )
    };
    if duplicated == 0 {
        // SAFETY: the failed duplication set the thread-local last-error value.
        let code = unsafe { GetLastError() };
        // SAFETY: restricted was received above and is not retained after this failure.
        unsafe {
            let _ = CloseHandle(restricted);
        }
        return Err(format!(
            "could not duplicate restricted token for CairnWorker: {}",
            std::io::Error::from_raw_os_error(code as i32)
        ));
    }
    // SAFETY: restricted was received above and the duplicate now owns the token copy.
    unsafe {
        let _ = CloseHandle(restricted);
    }
    Ok(OwnedHandle(primary))
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Every UAC request starts here.
//!
//! The window itself stays unprivileged. Two actions need an administrator: starting the installed
//! service, which runs this same image elevated with `--start-service`, and handing a verified
//! update installer to the elevated setup. Keeping both entrypoints in one module keeps the consent
//! prompt, the wait and the exit-code reading in one place instead of spreading `ShellExecuteExW`
//! calls across the shell.
//!
//! ## Design notes
//! - `run_elevated_self` elevates the image the window already runs from, so the UAC dialog names Cairn; the path comes from the process, never from `PATH` or an argument, and the elevated copy accepts exactly one action and refuses anything else.
//! - `lock_verified_installer` holds the verified installer open with write and delete denied through the UAC prompt, so the same-user process that requested the update cannot replace it between the checksum and the consent dialog.
//! - `launch_elevated_installer` uses the silent, restart-on-finish contract; the caller must hold the verified handle through the call, and setup re-verifies its own hash and extracts from a handle that denies replacement.

use std::path::Path;

#[cfg(windows)]
use crate::win32::{WIN32_ERROR_USER_CANCELLED, to_wide_literal, win32_code_from_hresult};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ElevationError {
    #[error("the elevation request was cancelled at the UAC prompt")]
    Cancelled,
    #[error("the elevated command did not complete: {message}")]
    Failed {
        os_error: Option<u32>,
        message: String,
    },
}

#[cfg(windows)]
pub fn run_elevated_self(parameters: &str) -> Result<u32, ElevationError> {
    use windows::Win32::Foundation::{CloseHandle, GetLastError, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::PCWSTR;

    let helper_failed =
        |os_error: Option<u32>, message: String| ElevationError::Failed { os_error, message };

    let Ok(executable) = std::env::current_exe() else {
        return Err(helper_failed(
            None,
            "this executable could not be located".to_string(),
        ));
    };

    let wide_file = to_wide_literal(&executable.to_string_lossy());
    let wide_parameters = to_wide_literal(parameters);
    let wide_verb = to_wide_literal("runas");

    let mut exec_info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: windows::Win32::Foundation::HWND(std::ptr::null_mut()),
        lpVerb: PCWSTR(wide_verb.as_ptr()),
        lpFile: PCWSTR(wide_file.as_ptr()),
        lpParameters: PCWSTR(wide_parameters.as_ptr()),
        lpDirectory: PCWSTR(std::ptr::null()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };

    // SAFETY: the three PCWSTR buffers are live until ShellExecuteExW returns, cbSize is the size
    // of the struct, and every other field is either null or a plain value.
    if let Err(err) = unsafe { ShellExecuteExW(&mut exec_info) } {
        let os_error = win32_code_from_hresult(err.code().0);
        if os_error == Some(WIN32_ERROR_USER_CANCELLED) {
            return Err(ElevationError::Cancelled);
        }
        return Err(helper_failed(os_error, err.message()));
    }

    let process = exec_info.hProcess;
    if process.is_invalid() {
        return Err(helper_failed(
            None,
            "the elevated command returned no process handle".to_string(),
        ));
    }

    // SAFETY: process is the handle ShellExecuteExW returned and is closed after the wait and the
    // exit-code read below.
    let wait = unsafe { WaitForSingleObject(process, INFINITE) };
    if wait != WAIT_OBJECT_0 {
        // SAFETY: `GetLastError` reads the calling thread's error from the failed wait.
        let last_error = unsafe { GetLastError().0 };
        // SAFETY: `process` is the handle returned by `ShellExecuteExW` above and is closed once here.
        unsafe {
            let _ = CloseHandle(process);
        }
        return Err(helper_failed(
            Some(last_error),
            format!("waiting for the elevated command did not complete (wait code {wait:?})"),
        ));
    }

    let mut exit_code = 0u32;
    // SAFETY: process is an exited process handle and exit_code is a valid out pointer.
    let read = unsafe { GetExitCodeProcess(process, &mut exit_code) };
    // SAFETY: paired with the successful ShellExecuteExW that produced this handle.
    unsafe {
        let _ = CloseHandle(process);
    }
    read.map_err(|err| {
        helper_failed(
            win32_code_from_hresult(err.code().0),
            format!("the elevated command exited, but its exit code could not be read: {err}"),
        )
    })?;

    Ok(exit_code)
}

#[cfg(not(windows))]
pub fn run_elevated_self(_parameters: &str) -> Result<u32, ElevationError> {
    Err(ElevationError::Failed {
        os_error: None,
        message: "elevating a command is only available on Windows".to_string(),
    })
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InstallerLockError {
    #[error("the downloaded installer could not be found")]
    NotFound,
    #[error("the downloaded installer could not be read: {0}")]
    Unreadable(String),
    #[error("the installer changed after verification")]
    HashMismatch,
}

#[cfg(windows)]
pub fn lock_verified_installer(
    installer: &Path,
    expected_sha256: &str,
) -> Result<std::fs::File, InstallerLockError> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;

    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(installer)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                InstallerLockError::NotFound
            } else {
                InstallerLockError::Unreadable(error.to_string())
            }
        })?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| InstallerLockError::Unreadable(error.to_string()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let actual = cairn_protocol::encode_lower_hex(&hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected_sha256) {
        return Err(InstallerLockError::HashMismatch);
    }
    Ok(file)
}

#[cfg(not(windows))]
pub fn lock_verified_installer(
    _installer: &Path,
    _expected_sha256: &str,
) -> Result<std::fs::File, InstallerLockError> {
    Err(InstallerLockError::Unreadable(
        "locking an installer is only available on Windows".to_string(),
    ))
}

fn installer_parameters(expected_sha256: &str) -> String {
    format!("/quiet /restart-app /expected-sha256 {expected_sha256}")
}

#[cfg(windows)]
pub fn launch_elevated_installer(
    installer: &Path,
    expected_sha256: &str,
) -> Result<(), ElevationError> {
    use windows::Win32::UI::Shell::{SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::PCWSTR;

    if !installer.is_file() {
        return Err(ElevationError::Failed {
            os_error: None,
            message: format!(
                "the downloaded installer is missing: {}",
                installer.display()
            ),
        });
    }

    let wide_file = to_wide_literal(&installer.to_string_lossy());
    let wide_parameters = to_wide_literal(&installer_parameters(expected_sha256));
    let wide_verb = to_wide_literal("runas");
    let mut exec_info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: 0,
        hwnd: windows::Win32::Foundation::HWND(std::ptr::null_mut()),
        lpVerb: PCWSTR(wide_verb.as_ptr()),
        lpFile: PCWSTR(wide_file.as_ptr()),
        lpParameters: PCWSTR(wide_parameters.as_ptr()),
        lpDirectory: PCWSTR(std::ptr::null()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };

    // SAFETY: every PCWSTR points at a live null-terminated buffer for the duration of the call.
    if let Err(err) = unsafe { ShellExecuteExW(&mut exec_info) } {
        let os_error = win32_code_from_hresult(err.code().0);
        if os_error == Some(WIN32_ERROR_USER_CANCELLED) {
            return Err(ElevationError::Cancelled);
        }
        return Err(ElevationError::Failed {
            os_error,
            message: err.message(),
        });
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn launch_elevated_installer(
    _installer: &Path,
    _expected_sha256: &str,
) -> Result<(), ElevationError> {
    Err(ElevationError::Failed {
        os_error: None,
        message: "starting the installer is only available on Windows".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installer_handoff_passes_the_verified_hash() {
        assert_eq!(
            installer_parameters("abc123"),
            "/quiet /restart-app /expected-sha256 abc123"
        );
    }

    #[test]
    fn a_locked_installer_must_still_match_its_hash() {
        let temp = tempfile::tempdir().expect("temp dir");
        let installer = temp.path().join("CairnSetup.exe");
        std::fs::write(&installer, b"abc").expect("installer");
        let known = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let file = lock_verified_installer(&installer, known).expect("matching hash");
        drop(file);
        assert!(matches!(
            lock_verified_installer(&installer, &"0".repeat(64)),
            Err(InstallerLockError::HashMismatch)
        ));
        assert!(matches!(
            lock_verified_installer(&temp.path().join("missing.exe"), known),
            Err(InstallerLockError::NotFound)
        ));
    }
}

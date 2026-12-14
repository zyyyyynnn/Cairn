// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Explicit SCM commands run before the desktop host claims the single instance.

use crate::elevation::{ElevationError, run_elevated_self};
use cairn_protocol::identity::SERVICE_NAME;
use std::ffi::OsString;

const START: &str = "--start-service";
const STOP: &str = "--stop-service";
const ERROR_INVALID_ARGUMENT: u32 = 87;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_SERVICE_ALREADY_RUNNING: u32 = 1056;
const ERROR_SERVICE_DOES_NOT_EXIST: u32 = 1060;
const ERROR_SERVICE_CANNOT_ACCEPT_CTRL: u32 = 1061;
const ERROR_SERVICE_REQUEST_TIMEOUT: u32 = 1053;

/// A service flag claims the process even with invalid arguments. Never open a privileged GUI.
pub fn command(args: &[OsString]) -> Option<u32> {
    match args {
        [flag] if flag == START => Some(start_service_exit_code()),
        [flag] if flag == STOP => Some(stop_service_exit_code()),
        _ if args.iter().any(|arg| arg == START || arg == STOP) => Some(ERROR_INVALID_ARGUMENT),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Missing,
    Stopped,
    Unreachable,
}

/// Only offer Start when the registered service has actually stopped.
#[cfg(windows)]
pub fn availability() -> Availability {
    use windows::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
        SERVICE_QUERY_STATUS, SERVICE_STATUS, SERVICE_STOPPED,
    };
    use windows::core::HSTRING;

    // SAFETY: the status buffer is valid for the query and every acquired handle is closed here.
    unsafe {
        let Ok(scm) = OpenSCManagerW(None, None, SC_MANAGER_CONNECT) else {
            return Availability::Unreachable;
        };
        let service = OpenServiceW(scm, &HSTRING::from(SERVICE_NAME), SERVICE_QUERY_STATUS);
        let error = windows::Win32::Foundation::GetLastError().0;
        let _ = CloseServiceHandle(scm);
        let Ok(service) = service else {
            return if error == ERROR_SERVICE_DOES_NOT_EXIST {
                Availability::Missing
            } else {
                Availability::Unreachable
            };
        };
        let mut status = SERVICE_STATUS::default();
        let result = QueryServiceStatus(service, &mut status);
        let _ = CloseServiceHandle(service);
        if result.is_ok() && status.dwCurrentState == SERVICE_STOPPED {
            Availability::Stopped
        } else {
            Availability::Unreachable
        }
    }
}

#[cfg(not(windows))]
pub fn availability() -> Availability {
    Availability::Missing
}

/// Only an explicit request to start the service may prompt for elevation.
pub fn start() -> Result<(), ElevationError> {
    let mut code = start_service_exit_code();
    if code == ERROR_ACCESS_DENIED {
        code = run_elevated_self(START)?;
    }
    match code {
        0 | ERROR_SERVICE_ALREADY_RUNNING => Ok(()),
        _ => Err(ElevationError::Failed {
            os_error: Some(code),
            message: format!("StartService failed with code {code}"),
        }),
    }
}

fn start_service_exit_code() -> u32 {
    #[cfg(windows)]
    // SAFETY: every handle opened here is closed before returning, and StartServiceW only asks SCM
    // to transition the already-registered service.
    unsafe {
        use windows::Win32::Foundation::GetLastError;
        use windows::Win32::System::Services::{
            CloseServiceHandle, OpenSCManagerW, OpenServiceW, SC_MANAGER_CONNECT, SERVICE_START,
            StartServiceW,
        };
        use windows::core::HSTRING;

        let Ok(scm) = OpenSCManagerW(None, None, SC_MANAGER_CONNECT) else {
            return GetLastError().0;
        };
        let name = HSTRING::from(SERVICE_NAME);
        let Ok(service) = OpenServiceW(scm, &name, SERVICE_START) else {
            let error = GetLastError().0;
            let _ = CloseServiceHandle(scm);
            return error;
        };
        let code = match StartServiceW(service, None) {
            Ok(()) => 0,
            Err(_) => GetLastError().0,
        };
        let _ = CloseServiceHandle(service);
        let _ = CloseServiceHandle(scm);
        code
    }

    #[cfg(not(windows))]
    {
        ERROR_SERVICE_DOES_NOT_EXIST
    }
}

fn stop_service_exit_code() -> u32 {
    #[cfg(windows)]
    // SAFETY: every handle opened here is closed before returning; ControlService and
    // QueryServiceStatus only transition or read the already-registered service.
    unsafe {
        use windows::Win32::Foundation::GetLastError;
        use windows::Win32::System::Services::{
            CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
            SC_MANAGER_CONNECT, SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS, SERVICE_STATUS,
            SERVICE_STOP, SERVICE_STOP_PENDING, SERVICE_STOPPED,
        };
        use windows::core::HSTRING;

        let Ok(scm) = OpenSCManagerW(None, None, SC_MANAGER_CONNECT) else {
            return GetLastError().0;
        };
        let name = HSTRING::from(SERVICE_NAME);
        let Ok(service) = OpenServiceW(scm, &name, SERVICE_STOP | SERVICE_QUERY_STATUS) else {
            let error = GetLastError().0;
            let _ = CloseServiceHandle(scm);
            return error;
        };
        let mut status = SERVICE_STATUS::default();
        let mut code = match ControlService(service, SERVICE_CONTROL_STOP, &mut status) {
            Ok(()) => 0,
            Err(_) => GetLastError().0,
        };
        let mut should_wait = code == 0;
        if code == ERROR_SERVICE_CANNOT_ACCEPT_CTRL {
            let mut current = SERVICE_STATUS::default();
            if QueryServiceStatus(service, &mut current).is_err() {
                code = GetLastError().0;
            } else if current.dwCurrentState == SERVICE_STOPPED {
                code = 0;
            } else if current.dwCurrentState == SERVICE_STOP_PENDING {
                should_wait = true;
            }
        }
        let code = if should_wait {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let mut current = SERVICE_STATUS::default();
                if QueryServiceStatus(service, &mut current).is_err() {
                    break GetLastError().0;
                }
                if current.dwCurrentState == SERVICE_STOPPED {
                    break 0;
                }
                if std::time::Instant::now() >= deadline {
                    break ERROR_SERVICE_REQUEST_TIMEOUT;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        } else {
            code
        };
        let _ = CloseServiceHandle(service);
        let _ = CloseServiceHandle(scm);
        code
    }

    #[cfg(not(windows))]
    {
        ERROR_SERVICE_DOES_NOT_EXIST
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_commands_never_fall_through_to_the_window() {
        assert_eq!(command(&[]), None);
        assert_eq!(command(&["--collapsed".into(), "file.txt".into()]), None);
        for flag in [START, STOP] {
            for other in ["--collapsed", START, STOP, "file.txt"] {
                assert_eq!(
                    command(&[flag.into(), other.into()]),
                    Some(ERROR_INVALID_ARGUMENT)
                );
                assert_eq!(
                    command(&[other.into(), flag.into()]),
                    Some(ERROR_INVALID_ARGUMENT)
                );
            }
        }
    }
}

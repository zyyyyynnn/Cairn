// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Reading, starting and stopping the `CairnService` registration.
//!
//! The GUI never installs or reconfigures the service. It reads whether the registration exists
//! and can request one elevated start when the offline band offers it, or one elevated stop when
//! the user chooses to exit the program. Each action is a second copy of this same executable,
//! launched elevated with `--start-service` or `--stop-service`, so the consent dialog names
//! Cairn and carries its icon instead of naming a system tool.
//!
//! ## Design notes
//! - `elevated_start_reply` and `elevated_stop_reply` refuse any argument mixture instead of falling through, because a fall-through would open the GUI with the administrator token meant for one service action.
//! - `ServiceState::Unreadable` exists so an unreadable SCM query is never reported as an absent service.
//! - `service_state` reads only the registration; the running state comes from the pipe connection, not from SCM.
//! - `start_service_elevated` runs only from the offline band's explicit button; opening the window never requests elevation and the window itself stays unprivileged.
//! - `try_start_installed_service` starts with the caller's token and no UAC prompt; an access-denied answer is expected for a standard user because the service's default DACL usually admits only administrators, so the explicit elevated button owns the decision.
//! - `stop_installed_service` first tries the caller's token, then falls back to one elevated stop when the user explicitly exits the program.

use crate::service::elevation::{ElevationError, run_elevated_self};

pub use cairn_protocol::identity::SERVICE_NAME;

pub const START_SERVICE_FLAG: &str = "--start-service";
pub const STOP_SERVICE_FLAG: &str = "--stop-service";

const ERROR_INVALID_ARGUMENT: u32 = 87;

fn is_start_service_request(args: &[String]) -> bool {
    args.len() == 1 && args[0] == START_SERVICE_FLAG
}

fn is_stop_service_request(args: &[String]) -> bool {
    args.len() == 1 && args[0] == STOP_SERVICE_FLAG
}

pub fn elevated_start_reply(args: &[String]) -> Option<u32> {
    if !args.iter().any(|arg| arg == START_SERVICE_FLAG) {
        return None;
    }
    Some(if is_start_service_request(args) {
        start_service_exit_code()
    } else {
        ERROR_INVALID_ARGUMENT
    })
}

pub fn elevated_stop_reply(args: &[String]) -> Option<u32> {
    if !args.iter().any(|arg| arg == STOP_SERVICE_FLAG) {
        return None;
    }
    Some(if is_stop_service_request(args) {
        stop_service_exit_code()
    } else {
        ERROR_INVALID_ARGUMENT
    })
}

const ERROR_ACCESS_DENIED: u32 = 5;

const ERROR_SERVICE_ALREADY_RUNNING: u32 = 1056;

const ERROR_SERVICE_DOES_NOT_EXIST: u32 = 1060;

const ERROR_SERVICE_CANNOT_ACCEPT_CTRL: u32 = 1061;

const ERROR_SERVICE_NOT_ACTIVE: u32 = 1062;

const ERROR_SERVICE_REQUEST_TIMEOUT: u32 = 1053;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceState {
    NotInstalled,
    Registered,
    Unreadable,
}

#[cfg(windows)]
pub fn service_state() -> ServiceState {
    use windows::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS,
    };
    use windows::core::HSTRING;

    // SAFETY: every SCM handle is opened and closed inside this function.
    unsafe {
        let Ok(scm) = OpenSCManagerW(None, None, SC_MANAGER_CONNECT) else {
            return ServiceState::Unreadable;
        };
        let name = HSTRING::from(SERVICE_NAME);
        let service = OpenServiceW(scm, &name, SERVICE_QUERY_STATUS);
        let open_error = windows::Win32::Foundation::GetLastError().0;
        let _ = CloseServiceHandle(scm);
        let Ok(service) = service else {
            return match open_error {
                ERROR_SERVICE_DOES_NOT_EXIST => ServiceState::NotInstalled,
                _ => ServiceState::Unreadable,
            };
        };
        let _ = CloseServiceHandle(service);
        ServiceState::Registered
    }
}

#[cfg(not(windows))]
pub fn service_state() -> ServiceState {
    ServiceState::NotInstalled
}

pub fn service_is_installed() -> bool {
    matches!(service_state(), ServiceState::Registered)
}

fn start_exit_code_is_success(code: u32) -> bool {
    code == 0 || code == ERROR_SERVICE_ALREADY_RUNNING
}

pub fn start_service_elevated() -> Result<(), ElevationError> {
    let code = run_elevated_self(START_SERVICE_FLAG)?;
    if start_exit_code_is_success(code) {
        Ok(())
    } else {
        Err(ElevationError::Failed {
            os_error: Some(code),
            message: format!("the elevated start exited with code {code}"),
        })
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

pub fn try_start_installed_service() -> Result<(), String> {
    match start_service_exit_code() {
        0 | ERROR_SERVICE_ALREADY_RUNNING => Ok(()),
        code => Err(format!("StartService was refused with code {code}")),
    }
}

fn stop_exit_code_is_success(code: u32) -> bool {
    matches!(
        code,
        0 | ERROR_SERVICE_NOT_ACTIVE | ERROR_SERVICE_DOES_NOT_EXIST
    )
}

pub fn stop_service_elevated() -> Result<(), ElevationError> {
    let code = run_elevated_self(STOP_SERVICE_FLAG)?;
    if stop_exit_code_is_success(code) {
        Ok(())
    } else {
        Err(ElevationError::Failed {
            os_error: Some(code),
            message: format!("the elevated stop exited with code {code}"),
        })
    }
}

fn stop_error_needs_elevation(code: u32) -> bool {
    code == ERROR_ACCESS_DENIED
}

pub fn stop_installed_service() -> Result<(), String> {
    let code = stop_service_exit_code();
    if stop_exit_code_is_success(code) {
        return Ok(());
    }
    if stop_error_needs_elevation(code) {
        return stop_service_elevated().map_err(|error| error.to_string());
    }
    Err(format!("StopService was refused with code {code}"))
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
    fn only_the_bare_start_flag_is_the_elevated_command() {
        let argv = |values: &[&str]| -> Vec<String> {
            values.iter().map(|value| (*value).to_string()).collect()
        };
        assert!(is_start_service_request(&argv(&[START_SERVICE_FLAG])));
        assert!(!is_start_service_request(&argv(&[])));
        assert!(!is_start_service_request(&argv(&[
            START_SERVICE_FLAG,
            r"C:\Windows"
        ])));
        assert!(!is_start_service_request(&argv(&[
            "--collapsed",
            START_SERVICE_FLAG
        ])));
    }

    #[test]
    fn only_the_bare_stop_flag_is_the_elevated_command() {
        let argv = |values: &[&str]| -> Vec<String> {
            values.iter().map(|value| (*value).to_string()).collect()
        };
        assert!(is_stop_service_request(&argv(&[STOP_SERVICE_FLAG])));
        assert!(!is_stop_service_request(&argv(&[])));
        assert!(!is_stop_service_request(&argv(&[
            STOP_SERVICE_FLAG,
            r"C:\Windows"
        ])));
        assert_eq!(elevated_stop_reply(&argv(&[])), None);
        assert_eq!(
            elevated_stop_reply(&argv(&[STOP_SERVICE_FLAG, "--collapsed"])),
            Some(ERROR_INVALID_ARGUMENT)
        );
    }

    #[test]
    fn only_access_denied_requests_an_elevated_stop() {
        assert!(stop_error_needs_elevation(ERROR_ACCESS_DENIED));
        assert!(!stop_error_needs_elevation(ERROR_SERVICE_REQUEST_TIMEOUT));
        assert!(!stop_error_needs_elevation(
            ERROR_SERVICE_CANNOT_ACCEPT_CTRL
        ));
    }

    #[test]
    fn absent_or_stopped_services_make_a_successful_stop() {
        assert!(stop_exit_code_is_success(0));
        assert!(stop_exit_code_is_success(ERROR_SERVICE_NOT_ACTIVE));
        assert!(stop_exit_code_is_success(ERROR_SERVICE_DOES_NOT_EXIST));
        assert!(!stop_exit_code_is_success(5));
    }

    #[test]
    fn the_flag_claims_the_process_and_refuses_any_mixture() {
        let argv = |values: &[&str]| -> Vec<String> {
            values.iter().map(|value| (*value).to_string()).collect()
        };
        assert_eq!(elevated_start_reply(&argv(&[])), None);
        assert_eq!(elevated_start_reply(&argv(&["--collapsed"])), None);
        assert_eq!(
            elevated_start_reply(&argv(&[START_SERVICE_FLAG, "C:\\Windows"])),
            Some(ERROR_INVALID_ARGUMENT)
        );
    }

    #[test]
    fn an_already_reached_state_is_not_a_failure() {
        assert!(start_exit_code_is_success(0));
        assert!(start_exit_code_is_success(ERROR_SERVICE_ALREADY_RUNNING));
        assert!(!start_exit_code_is_success(1062));
        assert!(!start_exit_code_is_success(1639));
    }
}

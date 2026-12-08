// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Stopping and deleting the installed service through SCM.
//!
//! ## Design notes
//! - `remove_service` drives SCM directly instead of parsing localized `sc.exe` text; stop and delete outcomes come from status codes.
//! - `stop_request` and `deletion_result` are the whole decision seam: a service that is already stopped or already gone is a successful removal, while "marked for delete" is reported as pending a restart.

use crate::platform::handles::OwnedScHandle;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Storage::FileSystem::DELETE;
use windows_sys::Win32::System::Services::{
    ControlService, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
    SC_MANAGER_CONNECT, SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS, SERVICE_RUNNING,
    SERVICE_STATUS, SERVICE_STOP, SERVICE_STOPPED,
};

const ERROR_SERVICE_DOES_NOT_EXIST: u32 = 1060;
const ERROR_SERVICE_CANNOT_ACCEPT_CTRL: u32 = 1061;
const ERROR_SERVICE_NOT_ACTIVE: u32 = 1062;
const ERROR_SERVICE_MARKED_FOR_DELETE: u32 = 1072;
const STOP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

enum StopRequest {
    WaitForStop { resend: bool },
    AlreadyStopped,
    Failed(u32),
}

fn stop_request(outcome: Result<(), u32>) -> StopRequest {
    match outcome {
        Ok(()) => StopRequest::WaitForStop { resend: false },
        Err(ERROR_SERVICE_NOT_ACTIVE | ERROR_SERVICE_DOES_NOT_EXIST) => StopRequest::AlreadyStopped,
        Err(ERROR_SERVICE_CANNOT_ACCEPT_CTRL) => StopRequest::WaitForStop { resend: true },
        Err(code) => StopRequest::Failed(code),
    }
}

fn resend_error_after(outcome: Result<(), u32>) -> Option<u32> {
    match outcome {
        Ok(()) => None,
        Err(code @ (ERROR_SERVICE_NOT_ACTIVE | ERROR_SERVICE_DOES_NOT_EXIST)) => {
            let _ = code;
            None
        }
        Err(code) => Some(code),
    }
}

fn stop_timeout_message(timeout: std::time::Duration, resend_error: Option<u32>) -> String {
    match resend_error {
        Some(code) => {
            format!("did not stop within {timeout:?}; ControlService failed: {code}")
        }
        None => format!("did not stop within {timeout:?}"),
    }
}

fn control_service_stop(service: &OwnedScHandle) -> Result<(), u32> {
    let mut status = SERVICE_STATUS::default();
    // SAFETY: `service` is a live service handle owned by `remove_service`, which outlives this
    // call, and `status` is the structure `ControlService` writes.
    if unsafe { ControlService(service.raw(), SERVICE_CONTROL_STOP, &raw mut status) } != 0 {
        Ok(())
    } else {
        // SAFETY: reads the error left by the failed `ControlService`.
        Err(unsafe { GetLastError() })
    }
}

fn deletion_result(outcome: Result<(), u32>) -> Result<(), String> {
    match outcome {
        Ok(()) | Err(ERROR_SERVICE_DOES_NOT_EXIST) => Ok(()),
        Err(ERROR_SERVICE_MARKED_FOR_DELETE) => {
            Err("service removal is pending a restart".to_string())
        }
        Err(code) => Err(format!("DeleteService failed: {code}")),
    }
}

pub fn remove_service(name: &str) -> Result<(), String> {
    // SAFETY: every SCM handle opened here is closed through its owner before returning, each
    // Win32 call receives a null-terminated UTF-16 service name that outlives it, and `status`
    // is the structure the status APIs write.
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return Err(format!("OpenSCManagerW failed: {}", GetLastError()));
        }
        let scm = OwnedScHandle::from_raw(scm);
        let Some(service_name) =
            crate::win32_wide::to_wide_os_nul_checked(std::ffi::OsStr::new(name))
        else {
            return Err("service name contains an embedded NUL".to_string());
        };
        let service = OpenServiceW(
            scm.raw(),
            service_name.as_ptr(),
            SERVICE_STOP | SERVICE_QUERY_STATUS | DELETE,
        );
        if service.is_null() {
            let open_error = GetLastError();
            if open_error == ERROR_SERVICE_DOES_NOT_EXIST {
                return Ok(());
            }
            return Err(format!("OpenServiceW({name}) failed: {open_error}"));
        }
        let service = OwnedScHandle::from_raw(service);

        let outcome = control_service_stop(&service);
        match stop_request(outcome) {
            StopRequest::WaitForStop { resend } => wait_for_stop(&service, STOP_TIMEOUT, resend)
                .map_err(|error| format!("service {name} {error}"))?,
            StopRequest::AlreadyStopped => {}
            StopRequest::Failed(code) => {
                return Err(format!("service {name} did not stop: {code}"));
            }
        }

        let deleted = if DeleteService(service.raw()) != 0 {
            Ok(())
        } else {
            Err(GetLastError())
        };
        deletion_result(deleted).map_err(|error| format!("{error} for {name}"))
    }
}

fn wait_for_stop(
    service: &OwnedScHandle,
    timeout: std::time::Duration,
    resend_stop: bool,
) -> Result<(), String> {
    let deadline = std::time::Instant::now() + timeout;
    let mut resend_error: Option<u32> = None;
    loop {
        let mut status = SERVICE_STATUS::default();
        // SAFETY: `service` is an open handle owned by `remove_service`, which outlives this call,
        // and `status` is the structure `QueryServiceStatus` writes.
        if unsafe { QueryServiceStatus(service.raw(), &raw mut status) } == 0 {
            // SAFETY: reads the error left by the failed `QueryServiceStatus`.
            let code = unsafe { GetLastError() };
            return if code == ERROR_SERVICE_DOES_NOT_EXIST {
                Ok(())
            } else {
                Err(format!("QueryServiceStatus failed: {code}"))
            };
        }
        if status.dwCurrentState == SERVICE_STOPPED {
            return Ok(());
        }
        if resend_stop && status.dwCurrentState == SERVICE_RUNNING {
            resend_error = resend_error_after(control_service_stop(service));
        }
        if std::time::Instant::now() >= deadline {
            return Err(stop_timeout_message(timeout, resend_error));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::{StopRequest, deletion_result, stop_request};

    #[test]
    fn the_service_stop_and_delete_outcomes_follow_status_codes() {
        assert!(matches!(
            stop_request(Ok(())),
            StopRequest::WaitForStop { resend: false }
        ));
        assert!(matches!(
            stop_request(Err(1061)),
            StopRequest::WaitForStop { resend: true }
        ));
        assert!(matches!(
            stop_request(Err(1062)),
            StopRequest::AlreadyStopped
        ));
        assert!(matches!(
            stop_request(Err(1060)),
            StopRequest::AlreadyStopped
        ));
        assert!(matches!(stop_request(Err(5)), StopRequest::Failed(5)));

        assert_eq!(deletion_result(Ok(())), Ok(()));
        assert_eq!(deletion_result(Err(1060)), Ok(()));
        assert_eq!(
            deletion_result(Err(1072)),
            Err("service removal is pending a restart".to_string())
        );
        assert_eq!(
            deletion_result(Err(5)),
            Err("DeleteService failed: 5".to_string())
        );
    }
    #[test]
    fn resend_error_after_clears_on_success_and_benign_codes() {
        use super::resend_error_after;
        assert_eq!(resend_error_after(Ok(())), None);
        assert_eq!(
            resend_error_after(Err(super::ERROR_SERVICE_NOT_ACTIVE)),
            None
        );
        assert_eq!(
            resend_error_after(Err(super::ERROR_SERVICE_DOES_NOT_EXIST)),
            None
        );
        assert_eq!(resend_error_after(Err(5)), Some(5));
        assert_eq!(
            resend_error_after(Err(super::ERROR_SERVICE_CANNOT_ACCEPT_CTRL)),
            Some(super::ERROR_SERVICE_CANNOT_ACCEPT_CTRL)
        );
    }

    #[test]
    fn stop_timeout_message_includes_a_resend_failure_only_when_present() {
        use super::stop_timeout_message;
        use std::time::Duration;
        assert_eq!(
            stop_timeout_message(Duration::from_secs(5), None),
            "did not stop within 5s"
        );
        assert_eq!(
            stop_timeout_message(Duration::from_secs(5), Some(5)),
            "did not stop within 5s; ControlService failed: 5"
        );
        assert_eq!(
            stop_timeout_message(Duration::from_secs(5), super::resend_error_after(Err(5))),
            "did not stop within 5s; ControlService failed: 5"
        );
    }
}

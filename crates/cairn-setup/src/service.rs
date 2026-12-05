// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Stopping and deleting the installed service through SCM.
//!
//! ## Design notes
//! - `remove_service` drives SCM directly instead of parsing localized `sc.exe` text; stop and delete outcomes come from status codes.
//! - `stop_request` and `deletion_result` are the whole decision seam: a service that is already stopped or already gone is a successful removal, while "marked for delete" is reported as pending a restart.

use windows::Win32::Foundation::GetLastError;
use windows::Win32::Storage::FileSystem::DELETE;
use windows::Win32::System::Services::{
    CloseServiceHandle, ControlService, DeleteService, OpenSCManagerW, OpenServiceW,
    QueryServiceStatus, SC_MANAGER_CONNECT, SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS,
    SERVICE_RUNNING, SERVICE_STATUS, SERVICE_STOP, SERVICE_STOPPED,
};
use windows::core::HSTRING;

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
    // SAFETY: every SCM handle opened here is closed before returning; the service name is a
    // null-terminated HSTRING that outlives all calls, and `SERVICE_STATUS` is the structure the
    // status APIs write.
    unsafe {
        let scm = OpenSCManagerW(None, None, SC_MANAGER_CONNECT)
            .map_err(|_| format!("OpenSCManagerW failed: {}", GetLastError().0))?;
        let service_name = HSTRING::from(name);
        let service = OpenServiceW(
            scm,
            &service_name,
            SERVICE_STOP | SERVICE_QUERY_STATUS | DELETE.0,
        );
        let open_error = GetLastError().0;
        let _ = CloseServiceHandle(scm);
        let service = match service {
            Ok(service) => service,
            Err(_) if open_error == ERROR_SERVICE_DOES_NOT_EXIST => return Ok(()),
            Err(_) => return Err(format!("OpenServiceW({name}) failed: {open_error}")),
        };

        let mut status = SERVICE_STATUS::default();
        let outcome = ControlService(service, SERVICE_CONTROL_STOP, &mut status)
            .map_err(|_| GetLastError().0);
        let stopped = match stop_request(outcome) {
            StopRequest::WaitForStop { resend } => wait_for_stop(service, STOP_TIMEOUT, resend)
                .map_err(|error| format!("service {name} {error}")),
            StopRequest::AlreadyStopped => Ok(()),
            StopRequest::Failed(code) => Err(format!("service {name} did not stop: {code}")),
        };
        if let Err(error) = stopped {
            let _ = CloseServiceHandle(service);
            return Err(error);
        }

        let deleted = DeleteService(service);
        let delete_error = GetLastError().0;
        let _ = CloseServiceHandle(service);
        deletion_result(deleted.map_err(|_| delete_error))
            .map_err(|error| format!("{error} for {name}"))
    }
}

fn wait_for_stop(
    service: windows::Win32::System::Services::SC_HANDLE,
    timeout: std::time::Duration,
    resend_stop: bool,
) -> Result<(), String> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let mut status = SERVICE_STATUS::default();
        // SAFETY: `service` is an open handle owned by `remove_service`, which outlives this call.
        if unsafe { QueryServiceStatus(service, &mut status) }.is_err() {
            // SAFETY: reads the error left by the failed QueryServiceStatus.
            let code = unsafe { GetLastError().0 };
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
            // SAFETY: `status` is the structure ControlService writes for the same open handle.
            let _ = unsafe {
                ControlService(
                    service,
                    SERVICE_CONTROL_STOP,
                    &mut SERVICE_STATUS::default(),
                )
            };
        }
        if std::time::Instant::now() >= deadline {
            return Err("did not stop within 5 seconds".to_string());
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
}

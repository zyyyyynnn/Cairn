// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Windows Service dispatcher and background lifecycle controller.

use crate::security::ServiceDataLayout;
use crate::startup::ServiceRuntime;
use cairn_protocol::identity::SERVICE_NAME;
use std::sync::OnceLock;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tracing::{error, info};
use windows_service::{
    define_windows_service,
    service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult, ServiceStatusHandle},
    service_dispatcher,
};

// See docs/engineering/architecture.md#12-多进程协同与权限隔离
const START_WAIT_HINT: Duration = Duration::from_secs(3);
const START_CHECKPOINT_INTERVAL: Duration = Duration::from_secs(2);

define_windows_service!(ffi_service_main, cairn_service_main);

static SERVICE_DATA_LAYOUT: OnceLock<Result<ServiceDataLayout, String>> = OnceLock::new();

pub fn run_service_with_layout(
    layout_result: Result<ServiceDataLayout, crate::security::DataDirectoryError>,
) -> Result<(), windows_service::Error> {
    let _ = SERVICE_DATA_LAYOUT.set(match layout_result {
        Ok(layout) => Ok(layout),
        Err(error) => Err(error.to_string()),
    });
    service_dispatcher::start(SERVICE_NAME, ffi_service_main)
}

/// Initializes the process-wide query pool with a bounded number of worker threads.
pub fn initialize_query_runtime() -> Result<(), rayon::ThreadPoolBuildError> {
    let parallelism = thread::available_parallelism().map_or(1, std::num::NonZero::get);
    rayon::ThreadPoolBuilder::new()
        .num_threads(query_thread_count(parallelism))
        .build_global()
}

fn query_thread_count(parallelism: usize) -> usize {
    parallelism.clamp(4, 8)
}

pub fn cairn_service_main(_arguments: Vec<std::ffi::OsString>) {
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::mpsc::channel::<()>(1);

    let event_handler = move |control_event| -> ServiceControlHandlerResult {
        match control_event {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                let _ = shutdown_tx.try_send(());
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        }
    };

    let status_handle = match service_control_handler::register(SERVICE_NAME, event_handler) {
        Ok(handle) => handle,
        Err(e) => {
            error!("Failed to register service control handler: {}", e);
            return;
        }
    };

    let _ = status_handle.set_service_status(pending_status(1));
    let (stop_reporter, reporter) = spawn_start_checkpoint_reporter(status_handle);

    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(err) => {
            error!("Cairn service did not start: tokio runtime could not be created: {err}");
            report_start_failure(status_handle, stop_reporter, reporter);
            return;
        }
    };

    let runtime = match SERVICE_DATA_LAYOUT.get() {
        Some(Ok(layout)) => match ServiceRuntime::build_over_layout(layout) {
            Ok(runtime) => runtime,
            Err(err) => {
                error!("Cairn service did not start: {err}");
                report_start_failure(status_handle, stop_reporter, reporter);
                return;
            }
        },
        Some(Err(reason)) => {
            error!("Cairn service did not start: service data layout was not prepared: {reason}");
            report_start_failure(status_handle, stop_reporter, reporter);
            return;
        }
        None => {
            error!("Cairn service did not start: service data layout was not prepared");
            report_start_failure(status_handle, stop_reporter, reporter);
            return;
        }
    };

    let stop_requested = shutdown_rx.try_recv().is_ok();
    stop_start_checkpoint_reporter(stop_reporter, reporter);
    if stop_requested {
        info!("Stop was requested during startup; exiting before serving requests");
        let _ = status_handle.set_service_status(stopped_status(0));
        return;
    }

    let _ = status_handle.set_service_status(running_status());

    let served = rt.block_on(async move {
        let shutdown = async move {
            let _ = shutdown_rx.recv().await;
        };
        runtime.run(shutdown).await
    });

    let exit_code = u32::from(served.is_err());
    let _ = status_handle.set_service_status(stopped_status(exit_code));
}

fn pending_status(checkpoint: u32) -> ServiceStatus {
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::StartPending,
        controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint,
        wait_hint: START_WAIT_HINT,
        process_id: None,
    }
}

fn running_status() -> ServiceStatus {
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::Running,
        controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    }
}

fn stopped_status(exit_code: u32) -> ServiceStatus {
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::Stopped,
        controls_accepted: ServiceControlAccept::empty(),
        exit_code: ServiceExitCode::Win32(exit_code),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    }
}

fn spawn_start_checkpoint_reporter(
    status_handle: ServiceStatusHandle,
) -> (mpsc::Sender<()>, JoinHandle<()>) {
    let (stop_tx, stop_rx) = mpsc::channel();
    let reporter = thread::spawn(move || {
        let mut checkpoint = 1u32;
        loop {
            match stop_rx.recv_timeout(START_CHECKPOINT_INTERVAL) {
                Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    checkpoint = checkpoint.checked_add(1).unwrap_or(1);
                    if status_handle
                        .set_service_status(pending_status(checkpoint))
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
    });
    (stop_tx, reporter)
}

fn stop_start_checkpoint_reporter(sender: mpsc::Sender<()>, reporter: JoinHandle<()>) {
    let _ = sender.send(());
    let _ = reporter.join();
}

fn report_start_failure(
    status_handle: ServiceStatusHandle,
    stop_reporter: mpsc::Sender<()>,
    reporter: JoinHandle<()>,
) {
    stop_start_checkpoint_reporter(stop_reporter, reporter);
    let _ = status_handle.set_service_status(stopped_status(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_thread_count_stays_within_the_memory_budget() {
        assert_eq!(query_thread_count(1), 4);
        assert_eq!(query_thread_count(4), 4);
        assert_eq!(query_thread_count(8), 8);
        assert_eq!(query_thread_count(32), 8);
    }

    #[test]
    fn pending_status_keeps_the_scm_waiting() {
        let running = running_status();
        assert_eq!(running.current_state, ServiceState::Running);
        assert_eq!(running.checkpoint, 0);

        let pending = pending_status(1);
        assert_eq!(pending.current_state, ServiceState::StartPending);
        assert_eq!(pending.checkpoint, 1);
        assert_eq!(pending.wait_hint, START_WAIT_HINT);
        assert!(
            pending
                .controls_accepted
                .contains(ServiceControlAccept::STOP),
            "StartPending must accept STOP"
        );
        assert!(
            pending
                .controls_accepted
                .contains(ServiceControlAccept::SHUTDOWN),
            "StartPending must accept SHUTDOWN"
        );
    }
}

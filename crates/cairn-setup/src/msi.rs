// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! The MSI transaction behind the installer's progress page.
//!
//! The MSI is installed in-process through `msiexec`'s API rather than as a second `msiexec.exe`
//! process. That keeps the MSI's own external UI silent while giving this window the real action
//! and percentage records: the bar reflects work Windows Installer actually reports, never a timer.
//!
//! ## Design notes
//! - `FailureKind::message_key` deliberately omits the raw installer code; the code belongs to the MSI log the failure page links to.
//! - `start_install` runs the transaction on a worker thread; events arrive in order and always end with `Done`.
//! - `start_uninstall_with` removes every product under the upgrade code and runs `after_success` before the final `Done`, so data cleanup is part of the same visible operation instead of a detached task the window can interrupt.
//! - `start_cleanup`: warnings still reach the normal success page with the cleanup alert, but a failure to remove the visible ARP key is an uninstall failure so the entry is never silently left behind.
//! - `package_product_code` names the build, not the version: the `ProductCode` is generated per build, so two packages of one version carry different codes.
//! - `MsiExternalUiGuard` owns the callback context and unregisters the external UI handler in `Drop`, before the context field drops.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, Sender};
use windows_sys::Win32::System::ApplicationInstallationAndServicing::{
    INSTALLLEVEL_DEFAULT, INSTALLLOGMODE_ACTIONSTART, INSTALLLOGMODE_ERROR,
    INSTALLLOGMODE_PROGRESS, INSTALLLOGMODE_VERBOSE, INSTALLMESSAGE_ACTIONSTART,
    INSTALLMESSAGE_ERROR, INSTALLMESSAGE_PROGRESS, INSTALLSTATE_ABSENT, INSTALLUILEVEL_NONE,
    MSIHANDLE, MsiConfigureProductW, MsiEnableLogW, MsiInstallProductW, MsiRecordGetInteger,
    MsiRecordGetStringW, MsiSetExternalUIRecord, MsiSetInternalUI,
};

const MSI_FILTER: u32 = INSTALLMESSAGE_PROGRESS as u32
    | INSTALLMESSAGE_ACTIONSTART as u32
    | INSTALLMESSAGE_ERROR as u32;

const ERROR_SUCCESS: u32 = 0;
const ERROR_SUCCESS_REBOOT_REQUIRED: u32 = 3010;
const ERROR_SUCCESS_REBOOT_INITIATED: u32 = 1641;
const ERROR_UNKNOWN_PRODUCT: u32 = 1605;
const ERROR_INSTALL_USEREXIT: u32 = 1602;
const ERROR_INSTALL_FAILURE: u32 = 1603;
const ERROR_INSTALL_ALREADY_RUNNING: u32 = 1618;
const ERROR_INSTALL_PACKAGE_OPEN_FAILED: u32 = 1619;
const ERROR_INSTALL_PACKAGE_INVALID: u32 = 1620;
const ERROR_INSTALL_PLATFORM_UNSUPPORTED: u32 = 1633;
const ERROR_MORE_DATA: u32 = 234;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MsiEvent {
    Action(String),
    Progress { current: u32, total: u32 },
    CleanupFailed,
    Done(Result<MsiSuccess, MsiFailure>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MsiSuccess {
    pub restart_required: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    Cancelled,
    Busy,
    InvalidPackage,
    Platform,
    NotInstalled,
    Legacy,
    Fatal,
    Other(u32),
}

impl FailureKind {
    pub fn from_code(code: u32) -> Self {
        match code {
            ERROR_INSTALL_USEREXIT => Self::Cancelled,
            ERROR_INSTALL_ALREADY_RUNNING => Self::Busy,
            ERROR_INSTALL_PACKAGE_OPEN_FAILED | ERROR_INSTALL_PACKAGE_INVALID => {
                Self::InvalidPackage
            }
            ERROR_INSTALL_PLATFORM_UNSUPPORTED => Self::Platform,
            ERROR_UNKNOWN_PRODUCT => Self::NotInstalled,
            ERROR_INSTALL_FAILURE => Self::Fatal,
            other => Self::Other(other),
        }
    }

    pub fn message_key(self) -> &'static str {
        match self {
            Self::Cancelled => "error_msi_cancelled",
            Self::Busy => "error_msi_busy",
            Self::InvalidPackage => "error_msi_invalid",
            Self::Platform => "error_msi_platform",
            Self::NotInstalled => "error_not_installed",
            Self::Legacy => "error_legacy_failed",
            Self::Fatal => "error_msi_fatal",
            Self::Other(_) => "error_msi_unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MsiFailure {
    pub code: u32,
    pub kind: FailureKind,
    pub log: PathBuf,
}

impl MsiFailure {
    fn new(code: u32, log: PathBuf) -> Self {
        Self {
            code,
            kind: FailureKind::from_code(code),
            log,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyUninstall {
    pub program: PathBuf,
    pub args: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct InstallRequest {
    pub msi: PathBuf,
    pub install_dir: PathBuf,
    pub log: PathBuf,
    pub legacy: Vec<LegacyUninstall>,
}

pub struct MsiSession {
    pub events: Receiver<MsiEvent>,
}

pub fn start_install(request: InstallRequest) -> MsiSession {
    let (sender, events) = mpsc::channel();
    std::thread::spawn(move || {
        let result = run_install(&request, Some(&sender));
        let _ = sender.send(MsiEvent::Done(result));
    });
    MsiSession { events }
}

pub fn start_uninstall_with(
    product_codes: Vec<String>,
    log: PathBuf,
    after_success: impl FnOnce() -> Vec<String> + Send + 'static,
) -> MsiSession {
    let (sender, events) = mpsc::channel();
    std::thread::spawn(move || {
        let result = run_uninstall_all(&product_codes, &log, Some(&sender));
        if result.is_ok() {
            let failures = after_success();
            if !failures.is_empty() {
                append_cleanup_failures(&log, &failures);
                let _ = sender.send(MsiEvent::CleanupFailed);
            }
        }
        let _ = sender.send(MsiEvent::Done(result));
    });
    MsiSession { events }
}

pub(crate) fn append_cleanup_failures(log: &Path, failures: &[String]) {
    append_log_lines(log, "Cairn uninstall cleanup incomplete:", failures);
}

pub(crate) fn append_log_lines(log: &Path, heading: &str, lines: &[String]) {
    use std::io::Write as _;
    let mut file = match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
    {
        Ok(file) => file,
        Err(error) => {
            tracing::warn!("could not open log {}: {error}", log.display());
            return;
        }
    };
    if let Err(error) = writeln!(file, "{heading}") {
        tracing::warn!("could not write to log {}: {error}", log.display());
        return;
    }
    for failure in lines {
        if let Err(error) = writeln!(file, "  {failure}") {
            tracing::warn!("could not append to log {}: {error}", log.display());
            break;
        }
    }
}

pub fn start_cleanup(
    cleanup: impl FnOnce() -> Result<Vec<String>, String> + Send + 'static,
    log: PathBuf,
) -> MsiSession {
    let (sender, events) = mpsc::channel();
    std::thread::spawn(move || {
        use std::io::Write as _;
        match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
        {
            Ok(mut file) => {
                if let Err(error) = writeln!(file, "Cairn uninstall cleanup") {
                    tracing::warn!("could not write to cleanup log {}: {error}", log.display());
                }
            }
            Err(error) => {
                tracing::warn!("could not open cleanup log {}: {error}", log.display());
            }
        }
        match cleanup() {
            Ok(warnings) => {
                if !warnings.is_empty() {
                    append_cleanup_failures(&log, &warnings);
                    let _ = sender.send(MsiEvent::CleanupFailed);
                }
                let _ = sender.send(MsiEvent::Done(Ok(MsiSuccess {
                    restart_required: false,
                })));
            }
            Err(critical) => {
                append_cleanup_failures(&log, &[critical]);
                let _ = sender.send(MsiEvent::Done(Err(MsiFailure {
                    code: 0,
                    kind: FailureKind::Other(0),
                    log,
                })));
            }
        }
    });
    MsiSession { events }
}

pub(crate) fn run_install(
    request: &InstallRequest,
    sender: Option<&Sender<MsiEvent>>,
) -> Result<MsiSuccess, MsiFailure> {
    let mut legacy_restart = false;
    for legacy in &request.legacy {
        emit(
            sender,
            MsiEvent::Action("RemoveExistingProducts".to_string()),
        );
        let mut command = Command::new(&legacy.program);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(crate::platform::CREATE_NO_WINDOW);
        }
        command.args(&legacy.args);
        command.args(["/quiet", "/norestart"]);
        let status = command.status();
        let code = match status {
            Ok(status) => status.code().unwrap_or(-1) as u32,
            Err(_) => u32::MAX,
        };
        if !matches!(
            code,
            ERROR_SUCCESS | ERROR_SUCCESS_REBOOT_REQUIRED | ERROR_SUCCESS_REBOOT_INITIATED
        ) {
            return Err(MsiFailure {
                code,
                kind: FailureKind::Legacy,
                log: request.log.clone(),
            });
        }
        legacy_restart |= matches!(
            code,
            ERROR_SUCCESS_REBOOT_REQUIRED | ERROR_SUCCESS_REBOOT_INITIATED
        );
    }

    let install_dir = request.install_dir.to_string_lossy();
    let command_line = format!("INSTALLFOLDER=\"{install_dir}\" REBOOT=ReallySuppress");
    let result = run_msi(&request.msi, &command_line, &request.log, sender)?;
    Ok(MsiSuccess {
        restart_required: result.restart_required || legacy_restart,
    })
}

pub(crate) fn run_uninstall_all(
    product_codes: &[String],
    log: &Path,
    sender: Option<&Sender<MsiEvent>>,
) -> Result<MsiSuccess, MsiFailure> {
    if let Some(log_wide) = crate::win32_wide::to_wide_os_nul_checked(log.as_os_str()) {
        // SAFETY: `log_wide` is null-terminated and stays valid for the synchronous MsiEnableLogW call.
        unsafe {
            let _ = MsiEnableLogW(log_filter(), log_wide.as_ptr(), 0);
        }
    }
    let mut restart_required = false;
    for product_code in product_codes {
        let result = run_uninstall(product_code, log, sender)?;
        restart_required |= result.restart_required;
    }
    Ok(MsiSuccess { restart_required })
}

struct MsiExternalUiGuard {
    context: Option<Box<CallbackContext>>,
}

impl MsiExternalUiGuard {
    fn install(sender: Option<&Sender<MsiEvent>>) -> Self {
        let context = sender.map(|sender| {
            Box::new(CallbackContext {
                sender: sender.clone(),
                progress: Mutex::new(ProgressState::default()),
            })
        });
        let context_ptr = context.as_deref().map_or(std::ptr::null(), |context| {
            context as *const CallbackContext as *const c_void
        });
        // SAFETY: `context` lives in the returned guard until the callback is unregistered in
        // `Drop`, which runs before the guard's fields are dropped.
        unsafe {
            let _ = MsiSetInternalUI(INSTALLUILEVEL_NONE, std::ptr::null_mut());
            let _ =
                MsiSetExternalUIRecord(Some(external_ui_handler), MSI_FILTER, context_ptr, None);
        }
        Self { context }
    }
}

impl Drop for MsiExternalUiGuard {
    fn drop(&mut self) {
        // SAFETY: unregisters the external UI handler installed by `install` before the
        // callback context stored in this guard is dropped.
        unsafe {
            let _ = MsiSetExternalUIRecord(None, 0, std::ptr::null(), None);
        }
        self.context.take();
    }
}

fn run_uninstall(
    product_code: &str,
    log: &Path,
    sender: Option<&Sender<MsiEvent>>,
) -> Result<MsiSuccess, MsiFailure> {
    let Some(product_wide) =
        crate::win32_wide::to_wide_os_nul_checked(std::ffi::OsStr::new(product_code))
    else {
        return Err(MsiFailure::new(
            windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER,
            log.to_path_buf(),
        ));
    };
    let _guard = MsiExternalUiGuard::install(sender);

    // SAFETY: `product_wide` is null-terminated and the guard unregisters the callback before
    // its context drops.
    let code = unsafe {
        MsiConfigureProductW(
            product_wide.as_ptr(),
            INSTALLLEVEL_DEFAULT,
            INSTALLSTATE_ABSENT,
        )
    };
    finish(code, log)
}

fn run_msi(
    msi: &Path,
    command_line: &str,
    log: &Path,
    sender: Option<&Sender<MsiEvent>>,
) -> Result<MsiSuccess, MsiFailure> {
    let invalid_parameter = || {
        MsiFailure::new(
            windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER,
            log.to_path_buf(),
        )
    };
    let Some(package_wide) = crate::win32_wide::to_wide_os_nul_checked(msi.as_os_str()) else {
        return Err(invalid_parameter());
    };
    let Some(command_wide) =
        crate::win32_wide::to_wide_os_nul_checked(std::ffi::OsStr::new(command_line))
    else {
        return Err(invalid_parameter());
    };
    let log_wide = crate::win32_wide::to_wide_os_nul_checked(log.as_os_str());
    let _guard = MsiExternalUiGuard::install(sender);

    // SAFETY: all wide strings are null-terminated, the guard unregisters the callback before
    // its context drops, and the log is enabled before the synchronous install call.
    let code = unsafe {
        if let Some(log_wide) = &log_wide {
            let _ = MsiEnableLogW(log_filter(), log_wide.as_ptr(), 0);
        }
        MsiInstallProductW(package_wide.as_ptr(), command_wide.as_ptr())
    };
    finish(code, log)
}

fn finish(code: u32, log: &Path) -> Result<MsiSuccess, MsiFailure> {
    match code {
        ERROR_SUCCESS => Ok(MsiSuccess {
            restart_required: false,
        }),
        ERROR_SUCCESS_REBOOT_REQUIRED | ERROR_SUCCESS_REBOOT_INITIATED => Ok(MsiSuccess {
            restart_required: true,
        }),
        other => Err(MsiFailure::new(other, log.to_path_buf())),
    }
}

fn log_filter() -> u32 {
    (INSTALLLOGMODE_VERBOSE
        | INSTALLLOGMODE_ACTIONSTART
        | INSTALLLOGMODE_PROGRESS
        | INSTALLLOGMODE_ERROR) as u32
}

fn emit(sender: Option<&Sender<MsiEvent>>, event: MsiEvent) {
    if let Some(sender) = sender {
        let _ = sender.send(event);
    }
}

struct CallbackContext {
    sender: Sender<MsiEvent>,
    progress: Mutex<ProgressState>,
}

#[derive(Default)]
struct ProgressState {
    current: u64,
    total: u64,
}

impl ProgressState {
    fn apply(&mut self, kind: i32, value: i32) -> Option<(u32, u32)> {
        if value < 0 {
            return None;
        }
        let value = value as u64;
        match kind {
            0 => {
                self.current = 0;
                self.total = value;
                (self.total > 0).then_some((0, self.total.min(u32::MAX as u64) as u32))
            }
            2 if self.total > 0 => {
                self.current = self.current.saturating_add(value).min(self.total);
                Some((self.current as u32, self.total as u32))
            }
            3 => {
                self.total = self.total.saturating_add(value);
                (self.total > 0)
                    .then_some((self.current as u32, self.total.min(u32::MAX as u64) as u32))
            }
            _ => None,
        }
    }
}

/// # Safety
///
/// `context` is the `CallbackContext` pointer supplied to `MsiSetExternalUIRecord`; it outlives the
/// synchronous MSI call. `record` is owned by Windows Installer for the duration of this callback.
unsafe extern "system" fn external_ui_handler(
    context: *mut c_void,
    message: u32,
    record: MSIHANDLE,
) -> i32 {
    // SAFETY: `context` was passed to `MsiSetExternalUIRecord` as `&CallbackContext` on the calling thread,
    // which outlives every callback invocation before being unregistered.
    let Some(context) = (unsafe { context.cast::<CallbackContext>().as_ref() }) else {
        return 0;
    };

    if message == INSTALLMESSAGE_PROGRESS as u32 {
        // SAFETY: `record` is a valid progress MSIHANDLE provided by Windows Installer for this callback.
        let kind = unsafe { MsiRecordGetInteger(record, 1) };
        // SAFETY: `record` is a valid progress MSIHANDLE provided by Windows Installer for this callback.
        let value = unsafe { MsiRecordGetInteger(record, 2) };
        let event = context
            .progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .apply(kind, value);
        if let Some((current, total)) = event {
            let _ = context.sender.send(MsiEvent::Progress { current, total });
        }
    } else if message == INSTALLMESSAGE_ACTIONSTART as u32 {
        // SAFETY: `record` is a valid action-start MSIHANDLE provided by Windows Installer.
        if let Some(action) = unsafe { record_string(record, 1) } {
            let _ = context.sender.send(MsiEvent::Action(action));
        }
    } else if message == INSTALLMESSAGE_ERROR as u32 {
        // SAFETY: `record` is a valid error MSIHANDLE provided by Windows Installer.
        if let Some(action) = unsafe { record_string(record, 2) } {
            let _ = context.sender.send(MsiEvent::Action(action));
        }
    }
    0
}

pub fn package_product_code(package: &Path) -> Option<String> {
    use windows_sys::Win32::System::ApplicationInstallationAndServicing::{
        MSIDBOPEN_READONLY, MsiCloseHandle, MsiDatabaseOpenViewW, MsiOpenDatabaseW, MsiViewExecute,
        MsiViewFetch,
    };

    let path = crate::win32_wide::to_wide_os_nul_checked(package.as_os_str())?;
    let query = crate::win32_wide::to_wide_os_nul_checked(std::ffi::OsStr::new(
        "SELECT `Value` FROM `Property` WHERE `Property`='ProductCode'",
    ))?;
    // SAFETY: every handle opened here is closed before returning, and both wide strings stay
    // alive for the calls that read them.
    unsafe {
        let mut database: MSIHANDLE = 0;
        if MsiOpenDatabaseW(path.as_ptr(), MSIDBOPEN_READONLY, &raw mut database) != ERROR_SUCCESS {
            return None;
        }
        let mut view: MSIHANDLE = 0;
        let code = if MsiDatabaseOpenViewW(database, query.as_ptr(), &raw mut view) == ERROR_SUCCESS
            && MsiViewExecute(view, 0) == ERROR_SUCCESS
        {
            let mut record: MSIHANDLE = 0;
            let code = if MsiViewFetch(view, &raw mut record) == ERROR_SUCCESS {
                record_string(record, 1)
            } else {
                None
            };
            let _ = MsiCloseHandle(record);
            code
        } else {
            None
        };
        let _ = MsiCloseHandle(view);
        let _ = MsiCloseHandle(database);
        code
    }
}

const MAX_MSI_STRING_CHARS: usize = 65_536;

/// # Safety
///
/// `record` must be a valid open Windows Installer `MSIHANDLE` readable by `MsiRecordGetStringW`.
unsafe fn record_string(record: MSIHANDLE, field: u32) -> Option<String> {
    let mut buffer = vec![0u16; 512];
    for _ in 0..4 {
        let mut length = buffer.len() as u32;
        // SAFETY: caller guarantees `record` is a live `MSIHANDLE`; `buffer` holds `length` writable UTF-16 code units.
        let result =
            unsafe { MsiRecordGetStringW(record, field, buffer.as_mut_ptr(), &raw mut length) };
        if result == ERROR_SUCCESS {
            let length = (length as usize).min(buffer.len());
            return Some(String::from_utf16_lossy(&buffer[..length]));
        }
        if result != ERROR_MORE_DATA {
            return None;
        }
        let required = (length as usize).checked_add(1)?.max(buffer.len() + 1);
        if required > MAX_MSI_STRING_CHARS {
            return None;
        }
        buffer.resize(required, 0);
    }
    None
}
#[cfg(test)]
mod tests {
    use super::{FailureKind, MsiFailure, ProgressState, finish};
    use std::path::PathBuf;

    #[test]
    fn progress_records_track_total_and_ticks() {
        let mut state = ProgressState::default();
        assert_eq!(state.apply(0, 100), Some((0, 100)));
        assert_eq!(state.apply(2, 25), Some((25, 100)));
        assert_eq!(state.apply(3, 50), Some((25, 150)));
        assert_eq!(state.apply(2, 200), Some((150, 150)));
        assert_eq!(state.apply(1, 1), None);
    }

    #[test]
    fn orphan_cleanup_creates_the_log_even_without_warnings() {
        let log = unique_log("orphan-success");
        let session = super::start_cleanup(|| Ok(Vec::new()), log.clone());
        assert!(matches!(
            session.events.recv().ok(),
            Some(super::MsiEvent::Done(Ok(_)))
        ));
        let text = std::fs::read_to_string(&log).expect("read cleanup log");
        assert!(text.contains("uninstall cleanup"));
        let _ = std::fs::remove_file(log);
    }

    #[test]
    fn orphan_cleanup_reports_warnings_before_success() {
        let log = unique_log("orphan-warning");
        let session = super::start_cleanup(|| Ok(vec!["locked data".to_string()]), log.clone());
        assert!(matches!(
            session.events.recv().ok(),
            Some(super::MsiEvent::CleanupFailed)
        ));
        assert!(matches!(
            session.events.recv().ok(),
            Some(super::MsiEvent::Done(Ok(_)))
        ));
        let text = std::fs::read_to_string(&log).expect("read cleanup log");
        assert!(text.contains("locked data"));
        let _ = std::fs::remove_file(log);
    }

    #[test]
    fn orphan_cleanup_treats_an_arp_failure_as_an_uninstall_failure() {
        let log = unique_log("orphan-critical");
        let session = super::start_cleanup(
            || Err("Apps & features entry: access denied".to_string()),
            log.clone(),
        );
        assert!(matches!(
            session.events.recv().ok(),
            Some(super::MsiEvent::Done(Err(_)))
        ));
        let text = std::fs::read_to_string(&log).expect("read cleanup log");
        assert!(text.contains("access denied"));
        let _ = std::fs::remove_file(log);
    }

    fn unique_log(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "CairnSetup-{name}-{}-{}.log",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default()
        ))
    }

    #[test]
    fn installer_exit_codes_map_to_user_facing_outcomes_and_preserve_log_path() {
        let reboot = finish(1641, &PathBuf::from("uninstall.log")).expect("reboot initiated");
        assert!(reboot.restart_required);

        assert_eq!(FailureKind::from_code(1602), FailureKind::Cancelled);
        assert_eq!(FailureKind::from_code(1618), FailureKind::Busy);
        assert_eq!(FailureKind::from_code(1620), FailureKind::InvalidPackage);
        assert_eq!(FailureKind::from_code(1605), FailureKind::NotInstalled);
        assert_eq!(FailureKind::from_code(1603), FailureKind::Fatal);
        assert_eq!(FailureKind::from_code(1234), FailureKind::Other(1234));

        let failure = MsiFailure::new(1603, PathBuf::from(r"C:\Temp\cairn.log"));
        assert_eq!(failure.kind, FailureKind::Fatal);
        assert_eq!(failure.log, PathBuf::from(r"C:\Temp\cairn.log"));
    }
}

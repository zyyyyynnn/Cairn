// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Isolated Windows launch for CairnWorker: restricted token, suspended creation, Job assignment.

#[cfg(windows)]
use super::{RunningWorker, WorkerProcessOutcome};

#[cfg(windows)]
mod token;

#[cfg(windows)]
use std::ffi::OsString;
#[cfg(windows)]
use std::io::Read;
#[cfg(windows)]
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Child;
#[cfg(windows)]
use token::restricted_worker_token;

#[cfg(windows)]
pub(super) struct OwnedHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl OwnedHandle {
    pub(super) fn get(&self) -> windows_sys::Win32::Foundation::HANDLE {
        self.0
    }

    fn into_raw(self) -> windows_sys::Win32::Foundation::HANDLE {
        let handle = self.0;
        std::mem::forget(self);
        handle
    }
}

#[cfg(windows)]
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;

        // SAFETY: self.0 is a handle owned solely by this guard.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub(super) enum RunningProcess {
    #[cfg(windows)]
    Windows {
        process: OwnedHandle,
        _job: OwnedHandle,
    },
    #[cfg(not(windows))]
    Child(Child),
}

impl RunningProcess {
    #[cfg(windows)]
    pub(super) fn poll_exit(&mut self) -> Result<Option<i32>, String> {
        use windows_sys::Win32::Foundation::{GetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};

        match self {
            RunningProcess::Windows { process, .. } => {
                let handle = process.get();
                // SAFETY: handle is owned by the running worker process guard.
                match unsafe { WaitForSingleObject(handle, 0) } {
                    WAIT_OBJECT_0 => {
                        let mut exit_code: u32 = 0;
                        // SAFETY: exit_code receives the code and handle is owned by the guard.
                        if unsafe { GetExitCodeProcess(handle, &raw mut exit_code) } == 0 {
                            // SAFETY: the failed query set the thread-local last-error value.
                            let code = unsafe { GetLastError() };
                            return Err(format!(
                                "failed polling worker process: {}",
                                std::io::Error::from_raw_os_error(code as i32)
                            ));
                        }
                        Ok(Some(exit_code as i32))
                    }
                    WAIT_TIMEOUT => Ok(None),
                    _ => {
                        // SAFETY: the failed wait set the thread-local last-error value.
                        let code = unsafe { GetLastError() };
                        Err(format!(
                            "failed polling worker process: {}",
                            std::io::Error::from_raw_os_error(code as i32)
                        ))
                    }
                }
            }
        }
    }

    #[cfg(not(windows))]
    pub(super) fn poll_exit(&mut self) -> Result<Option<i32>, String> {
        match self {
            RunningProcess::Child(child) => match child.try_wait() {
                Ok(Some(status)) => Ok(Some(if status.success() {
                    0
                } else {
                    status.code().unwrap_or(-1)
                })),
                Ok(None) => Ok(None),
                Err(err) => Err(format!("failed polling worker process: {err}")),
            },
        }
    }

    pub(super) fn terminate(&mut self) {
        #[cfg(windows)]
        match self {
            RunningProcess::Windows { process, _job: job } => {
                terminate_job_and_wait(job, process);
            }
        }
        #[cfg(not(windows))]
        match self {
            RunningProcess::Child(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    pub(super) fn finish_after_exit(self) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::JobObjects::TerminateJobObject;
            match self {
                RunningProcess::Windows { _job: job, .. } => {
                    // SAFETY: `job` owns the worker job handle; terminating it after the main
                    // worker has exited kills any grandchild that inherited the pipe write ends.
                    unsafe {
                        let _ = TerminateJobObject(job.get(), 1);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        {
            drop(self);
        }
    }
}

#[cfg(windows)]
fn terminate_job_and_wait(job: &OwnedHandle, process: &OwnedHandle) {
    use windows_sys::Win32::System::JobObjects::TerminateJobObject;
    use windows_sys::Win32::System::Threading::{TerminateProcess, WaitForSingleObject};

    // SAFETY: job owns the worker job handle; terminating the job first also
    // terminates grandchildren that inherited the pipe write ends.
    unsafe {
        let _ = TerminateJobObject(job.get(), 1);
    }
    // SAFETY: process owns the worker process handle.
    unsafe {
        let _ = TerminateProcess(process.get(), 1);
    }
    // SAFETY: the terminated process handle remains valid for the bounded wait.
    unsafe {
        let _ = WaitForSingleObject(process.get(), 10_000);
    }
}

#[cfg(windows)]
struct SuspendedProcess {
    process: OwnedHandle,
    thread: OwnedHandle,
    job: OwnedHandle,
    armed: bool,
}

#[cfg(windows)]
impl SuspendedProcess {
    fn terminate_and_wait(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        terminate_job_and_wait(&self.job, &self.process);
    }

    fn into_handles(self) -> (OwnedHandle, OwnedHandle, OwnedHandle) {
        let this = std::mem::ManuallyDrop::new(self);
        // SAFETY: this owns all three handles and ManuallyDrop prevents their drop, so each moves out exactly once.
        unsafe {
            (
                std::ptr::read(&this.process),
                std::ptr::read(&this.thread),
                std::ptr::read(&this.job),
            )
        }
    }
}

#[cfg(windows)]
impl Drop for SuspendedProcess {
    fn drop(&mut self) {
        self.terminate_and_wait();
    }
}

#[cfg(windows)]
fn worker_standard_handles() -> Result<WorkerStandardHandles, String> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{GetLastError, HANDLE};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;

    fn last_error(action: &str) -> String {
        // SAFETY: the failed call set the thread-local last-error value.
        let code = unsafe { GetLastError() };
        format!(
            "{action}: {}",
            std::io::Error::from_raw_os_error(code as i32)
        )
    }

    let inheritable = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 1,
    };
    let mut stdout_read: HANDLE = std::ptr::null_mut();
    let mut stdout_write: HANDLE = std::ptr::null_mut();
    // SAFETY: both out-parameters receive the new pipe ends and the attributes outlive the call.
    if unsafe {
        CreatePipe(
            &raw mut stdout_read,
            &raw mut stdout_write,
            std::ptr::from_ref(&inheritable),
            0,
        )
    } == 0
    {
        return Err(last_error("could not create CairnWorker stdout pipe"));
    }
    let stdout_read = OwnedHandle(stdout_read);
    let stdout_write = OwnedHandle(stdout_write);
    let mut stderr_read: HANDLE = std::ptr::null_mut();
    let mut stderr_write: HANDLE = std::ptr::null_mut();
    // SAFETY: both out-parameters receive the new pipe ends and the attributes outlive the call.
    if unsafe {
        CreatePipe(
            &raw mut stderr_read,
            &raw mut stderr_write,
            std::ptr::from_ref(&inheritable),
            0,
        )
    } == 0
    {
        return Err(last_error("could not create CairnWorker stderr pipe"));
    }
    let stderr_read = OwnedHandle(stderr_read);
    let stderr_write = OwnedHandle(stderr_write);
    {
        use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
        // SAFETY: the read end is owned by the guard above and stays open across the call.
        let stdout_cleared =
            unsafe { SetHandleInformation(stdout_read.get(), HANDLE_FLAG_INHERIT, 0) };
        // SAFETY: the read end is owned by the guard above and stays open across the call.
        let stderr_cleared =
            unsafe { SetHandleInformation(stderr_read.get(), HANDLE_FLAG_INHERIT, 0) };
        if stdout_cleared == 0 || stderr_cleared == 0 {
            return Err(last_error(
                "could not clear the inherit flag on CairnWorker pipe read ends",
            ));
        }
    }
    // SAFETY: the returned handle is a readable NUL device handle or null on failure.
    let stdin = unsafe {
        CreateFileW(
            windows_sys::core::w!("NUL"),
            windows_sys::Win32::Foundation::GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::from_ref(&inheritable),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if stdin.is_null() || stdin == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        return Err(last_error("could not open NUL stdin for CairnWorker"));
    }
    Ok(WorkerStandardHandles {
        stdin: OwnedHandle(stdin),
        stdout_read: {
            // SAFETY: stdout_read owns the pipe read end and ownership moves to the file.
            unsafe { std::fs::File::from_raw_handle(stdout_read.into_raw()) }
        },
        stderr_read: {
            // SAFETY: stderr_read owns the pipe read end and ownership moves to the file.
            unsafe { std::fs::File::from_raw_handle(stderr_read.into_raw()) }
        },
        stdout_write,
        stderr_write,
    })
}

#[cfg(windows)]
fn batch_shell(shell: Option<&Path>) -> PathBuf {
    let system_root = std::env::var("SystemRoot").ok();
    let comspec = std::env::var("COMSPEC").ok();
    batch_shell_from(shell, system_root.as_deref(), comspec.as_deref())
}

#[cfg(windows)]
fn batch_shell_from(
    shell: Option<&Path>,
    system_root: Option<&str>,
    comspec: Option<&str>,
) -> PathBuf {
    if let Some(shell) = shell
        && !shell.as_os_str().is_empty()
    {
        return shell.to_path_buf();
    }
    if let Some(system_root) = system_root
        && !system_root.is_empty()
    {
        let candidate = PathBuf::from(system_root);
        if candidate.is_absolute() {
            return candidate.join("System32").join("cmd.exe");
        }
    }
    if let Some(comspec) = comspec
        && !comspec.is_empty()
    {
        let candidate = PathBuf::from(comspec);
        if candidate.is_absolute() {
            return candidate;
        }
    }
    PathBuf::from(r"C:\Windows\System32\cmd.exe")
}

#[cfg(windows)]
fn is_batch_program(program: &Path) -> bool {
    program.extension().is_some_and(|extension| {
        let extension = extension.to_string_lossy();
        extension.eq_ignore_ascii_case("bat") || extension.eq_ignore_ascii_case("cmd")
    })
}

#[cfg(windows)]
fn batch_arg_is_unsafe(arg: &OsString) -> bool {
    use std::os::windows::ffi::OsStrExt;

    arg.as_os_str().encode_wide().any(|unit| {
        matches!(
            unit,
            0x21 | 0x22
                | 0x25
                | 0x0A
                | 0x0D
                | 0x26
                | 0x2C
                | 0x3B
                | 0x3C
                | 0x3D
                | 0x3E
                | 0x5E
                | 0x7C
        )
    })
}

#[cfg(windows)]
fn batch_program_is_unsafe(program: &Path) -> bool {
    batch_arg_is_unsafe(&program.as_os_str().to_os_string())
}

#[cfg(windows)]
fn windows_command_line(program: &Path, args: &[OsString]) -> (Option<Vec<u16>>, Vec<u16>) {
    use std::os::windows::ffi::OsStrExt;

    fn append_quoted(out: &mut Vec<u16>, value: &[u16]) {
        let needs_quotes = value.is_empty()
            || value
                .iter()
                .any(|&unit| matches!(unit, 0x20 | 0x09 | 0x0A | 0x0B | 0x22));
        if !needs_quotes {
            out.extend_from_slice(value);
            return;
        }
        out.push(u16::from(b'"'));
        let mut backslashes = 0usize;
        for &unit in value {
            if unit == u16::from(b'\\') {
                backslashes += 1;
                continue;
            }
            if unit == u16::from(b'"') {
                for _ in 0..backslashes * 2 + 1 {
                    out.push(u16::from(b'\\'));
                }
                out.push(u16::from(b'"'));
            } else {
                for _ in 0..backslashes {
                    out.push(u16::from(b'\\'));
                }
                out.push(unit);
            }
            backslashes = 0;
        }
        for _ in 0..backslashes * 2 {
            out.push(u16::from(b'\\'));
        }
        out.push(u16::from(b'"'));
    }

    fn append_arg(out: &mut Vec<u16>, value: &[u16]) {
        if !out.is_empty() {
            out.push(u16::from(b' '));
        }
        append_quoted(out, value);
    }

    let program_wide: Vec<u16> = program.as_os_str().encode_wide().collect();
    let is_batch = is_batch_program(program);
    if is_batch {
        let shell = batch_shell(None);
        let mut shell_wide: Vec<u16> = shell.as_os_str().encode_wide().collect();
        let mut command_line = Vec::new();
        append_quoted(&mut command_line, &shell_wide);
        command_line.extend_from_slice(&[
            u16::from(b' '),
            u16::from(b'/'),
            u16::from(b'C'),
            u16::from(b' '),
        ]);
        append_quoted(&mut command_line, &program_wide);
        for arg in args {
            let wide: Vec<u16> = arg.encode_wide().collect();
            append_arg(&mut command_line, &wide);
        }
        shell_wide.push(0);
        command_line.push(0);
        return (Some(shell_wide), command_line);
    }
    let has_separator = program_wide
        .iter()
        .any(|unit| *unit == u16::from(b'\\') || *unit == u16::from(b'/'));
    let mut command_line = Vec::new();
    append_quoted(&mut command_line, &program_wide);
    for arg in args {
        let wide: Vec<u16> = arg.encode_wide().collect();
        append_arg(&mut command_line, &wide);
    }
    let mut application = has_separator.then(|| program_wide.clone());
    if let Some(application) = application.as_mut() {
        application.push(0);
    }
    command_line.push(0);
    (application, command_line)
}

#[cfg(windows)]
fn create_error_is_isolation(code: u32) -> bool {
    use windows_sys::Win32::Foundation::{
        ERROR_BAD_EXE_FORMAT, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND,
    };

    !matches!(
        code,
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_BAD_EXE_FORMAT
    )
}

#[cfg(windows)]
fn create_failure_outcome(program: &Path, code: u32) -> WorkerProcessOutcome {
    let error = std::io::Error::from_raw_os_error(code as i32);
    if create_error_is_isolation(code) {
        WorkerProcessOutcome::IsolationFailed {
            reason: format!(
                "could not create isolated CairnWorker {}: {error}",
                program.display()
            ),
        }
    } else {
        WorkerProcessOutcome::Failed {
            exit_code: None,
            reason: format!("could not start {}: {error}", program.display()),
        }
    }
}

#[cfg(windows)]
struct WorkerStandardHandles {
    stdin: OwnedHandle,
    stdout_read: std::fs::File,
    stderr_read: std::fs::File,
    stdout_write: OwnedHandle,
    stderr_write: OwnedHandle,
}

#[cfg(windows)]
fn create_worker_job() -> Result<OwnedHandle, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    // SAFETY: a null security attributes pointer and null name create an anonymous process job.
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        // SAFETY: the failed creation set the thread-local last-error value.
        let code = unsafe { GetLastError() };
        return Err(format!(
            "could not create worker Job Object: {}",
            std::io::Error::from_raw_os_error(code as i32)
        ));
    }
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: `info` matches `JobObjectExtendedLimitInformation` and is valid for the call.
    let configured = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&info).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if configured == 0 {
        // SAFETY: the failed configuration set the thread-local last-error value.
        let code = unsafe { GetLastError() };
        // SAFETY: `job` was opened above and is not retained after this failure.
        unsafe {
            let _ = CloseHandle(job);
        }
        return Err(format!(
            "could not configure worker Job Object: {}",
            std::io::Error::from_raw_os_error(code as i32)
        ));
    }
    Ok(OwnedHandle(job))
}

#[cfg(windows)]
fn create_worker_suspended(
    token: windows_sys::Win32::Foundation::HANDLE,
    application: Option<*const u16>,
    command_line: *mut u16,
    standard: &WorkerStandardHandles,
    job: OwnedHandle,
) -> Result<SuspendedProcess, u32> {
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessAsUserW,
        DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
        InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION,
        STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute,
    };

    fn last_error() -> u32 {
        use windows_sys::Win32::Foundation::GetLastError;

        // SAFETY: the failed call set the thread-local last-error value.
        unsafe { GetLastError() }
    }

    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = standard.stdin.get();
    startup.StartupInfo.hStdOutput = standard.stdout_write.get();
    startup.StartupInfo.hStdError = standard.stderr_write.get();
    let mut attribute_size: usize = 0;
    // SAFETY: a null attribute list with a size out-parameter queries the required size.
    let _ = unsafe {
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &raw mut attribute_size)
    };
    if attribute_size == 0 {
        return Err(last_error());
    }
    let mut attributes = vec![0usize; attribute_size.div_ceil(size_of::<usize>())];
    let list = attributes.as_mut_ptr().cast::<std::ffi::c_void>();
    // SAFETY: the buffer was sized by the query above and outlives every use of the list.
    if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &raw mut attribute_size) } == 0 {
        return Err(last_error());
    }
    startup.lpAttributeList = list;
    let inherited = [
        standard.stdin.get(),
        standard.stdout_write.get(),
        standard.stderr_write.get(),
    ];
    // SAFETY: the list and handle array outlive the update and the process creation below.
    let updated = unsafe {
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            std::ptr::from_ref(&inherited).cast(),
            size_of_val(&inherited),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if updated == 0 {
        let update_error = last_error();
        // SAFETY: the list was initialized above and is released exactly once here.
        unsafe {
            DeleteProcThreadAttributeList(list);
        }
        return Err(update_error);
    }
    let mut information = PROCESS_INFORMATION::default();
    // SAFETY: the token, application name, command line, startup info, and process
    // information pointers are valid for the call and the startup block outlives it.
    let created = unsafe {
        CreateProcessAsUserW(
            token,
            application.unwrap_or_else(std::ptr::null),
            command_line,
            std::ptr::null(),
            std::ptr::null(),
            1,
            CREATE_SUSPENDED
                | BELOW_NORMAL_PRIORITY_CLASS
                | CREATE_NO_WINDOW
                | EXTENDED_STARTUPINFO_PRESENT,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::addr_of!(startup.StartupInfo),
            &raw mut information,
        )
    };
    let create_error = if created == 0 { last_error() } else { 0 };
    // SAFETY: the list was initialized above and is released exactly once here.
    unsafe {
        DeleteProcThreadAttributeList(list);
    }
    if created == 0 {
        return Err(create_error);
    }
    Ok(SuspendedProcess {
        process: OwnedHandle(information.hProcess),
        thread: OwnedHandle(information.hThread),
        job,
        armed: true,
    })
}

#[cfg(windows)]
fn assign_process_to_job(
    job: windows_sys::Win32::Foundation::HANDLE,
    process: windows_sys::Win32::Foundation::HANDLE,
) -> Result<(), String> {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
    // SAFETY: job is a process-lifetime job handle and process is owned by the caller.
    if unsafe { AssignProcessToJobObject(job, process) } == 0 {
        // SAFETY: the failed assignment set the thread-local last-error value.
        let code = unsafe { GetLastError() };
        return Err(format!(
            "could not assign CairnWorker to Job Object: {}",
            std::io::Error::from_raw_os_error(code as i32)
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn resume_main_thread(thread: windows_sys::Win32::Foundation::HANDLE) -> Result<(), String> {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::Threading::ResumeThread;

    // SAFETY: thread is the suspended main thread of the worker created by this launch.
    if unsafe { ResumeThread(thread) } == u32::MAX {
        // SAFETY: the failed resume set the thread-local last-error value.
        let code = unsafe { GetLastError() };
        return Err(format!(
            "could not resume CairnWorker: {}",
            std::io::Error::from_raw_os_error(code as i32)
        ));
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn launch_worker_isolated(
    program: &Path,
    args: &[OsString],
) -> Result<RunningWorker, WorkerProcessOutcome> {
    if is_batch_program(program)
        && (batch_program_is_unsafe(program) || args.iter().any(batch_arg_is_unsafe))
    {
        return Err(WorkerProcessOutcome::Failed {
            exit_code: None,
            reason: format!(
                "could not start {}: batch program or arguments containing cmd metacharacters are refused",
                program.display()
            ),
        });
    }
    let job =
        create_worker_job().map_err(|reason| WorkerProcessOutcome::IsolationFailed { reason })?;
    let token = restricted_worker_token()
        .map_err(|reason| WorkerProcessOutcome::IsolationFailed { reason })?;
    let standard = worker_standard_handles()
        .map_err(|reason| WorkerProcessOutcome::IsolationFailed { reason })?;
    let (application, mut command_line) = windows_command_line(program, args);
    let application_ptr = application.as_deref().map(<[u16]>::as_ptr);
    let mut suspended = create_worker_suspended(
        token.get(),
        application_ptr,
        command_line.as_mut_ptr(),
        &standard,
        job,
    )
    .map_err(|code| create_failure_outcome(program, code))?;
    if let Err(reason) = assign_process_to_job(suspended.job.get(), suspended.process.get()) {
        suspended.terminate_and_wait();
        return Err(WorkerProcessOutcome::IsolationFailed { reason });
    }
    if let Err(reason) = resume_main_thread(suspended.thread.get()) {
        suspended.terminate_and_wait();
        return Err(WorkerProcessOutcome::IsolationFailed { reason });
    }
    let (process, thread, job) = suspended.into_handles();
    drop(thread);
    Ok(RunningWorker {
        process: RunningProcess::Windows { process, _job: job },
        stdout: Some(Box::new(standard.stdout_read) as Box<dyn Read + Send>),
        stderr: Some(Box::new(standard.stderr_read) as Box<dyn Read + Send>),
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::{
        batch_arg_is_unsafe, batch_program_is_unsafe, batch_shell, batch_shell_from,
        create_error_is_isolation, is_batch_program, windows_command_line,
    };
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    #[test]
    fn batch_detection_and_argument_safety() {
        assert!(is_batch_program(Path::new("worker.cmd")));
        assert!(is_batch_program(Path::new("worker.BAT")));
        assert!(!is_batch_program(Path::new("CairnWorker.exe")));
        for unsafe_arg in [
            "a&b", "a|b", "100%", "a\"b", "a\nb", "a\rb", "a>b", "a<b", "a^b", "a!b", "a;b", "a,b",
            "a=b",
        ] {
            assert!(
                batch_arg_is_unsafe(&OsString::from(unsafe_arg)),
                "{unsafe_arg} must be refused"
            );
        }
        assert!(!batch_arg_is_unsafe(&OsString::from("--batch")));
        assert!(!batch_arg_is_unsafe(&OsString::from(
            r"C:\work dir\file.txt"
        )));
        for unsafe_program in [
            r"C:\fixtures\100%\worker.cmd",
            r#"C:\fixtures\a"b.cmd"#,
            r"C:\fixtures\worker!.cmd",
            "C:\\fixtures\\work\ner.cmd",
            "C:\\fixtures\\work\rer.cmd",
        ] {
            assert!(
                batch_program_is_unsafe(Path::new(unsafe_program)),
                "{unsafe_program} must be refused"
            );
        }
        assert!(!batch_program_is_unsafe(Path::new(
            r"C:\Program Files\worker.cmd"
        )));
    }

    #[test]
    fn batch_shell_falls_back_when_system_root_is_relative() {
        assert_eq!(
            batch_shell_from(
                None,
                Some(r"relative\root"),
                Some(r"C:\Windows\system32\cmd.exe")
            ),
            PathBuf::from(r"C:\Windows\system32\cmd.exe")
        );
        assert_eq!(
            batch_shell_from(None, Some("relative-root"), Some("relative-cmd.exe")),
            PathBuf::from(r"C:\Windows\System32\cmd.exe")
        );
        assert_eq!(
            batch_shell_from(None, Some(r"C:\Windows"), None),
            PathBuf::from(r"C:\Windows\System32\cmd.exe")
        );
    }

    #[test]
    fn windows_command_line_quoting_follows_windows_rules() {
        fn decode(units: &[u16]) -> String {
            assert_eq!(units.last(), Some(&0));
            String::from_utf16_lossy(&units[..units.len() - 1])
        }

        let (application, command_line) = windows_command_line(
            Path::new(r"C:\Program Files\Cairn\CairnWorker.exe"),
            &[
                OsString::from("--batch"),
                OsString::from(r"C:\work dir\batch.jsonl"),
                OsString::from("plain"),
                OsString::from(r#"say "hi""#),
                OsString::from(r"C:\trailing dir\"),
            ],
        );
        assert_eq!(
            application.map(|units| decode(&units)),
            Some(r"C:\Program Files\Cairn\CairnWorker.exe".to_string())
        );
        assert_eq!(
            decode(&command_line),
            r#""C:\Program Files\Cairn\CairnWorker.exe" --batch "C:\work dir\batch.jsonl" plain "say \"hi\"" "C:\trailing dir\\""#
        );

        let (application, command_line) = windows_command_line(
            Path::new("powershell"),
            &[
                OsString::from("-NoProfile"),
                OsString::from("-Command"),
                OsString::from("Start-Sleep -Seconds 20"),
            ],
        );
        assert_eq!(application, None);
        assert_eq!(
            decode(&command_line),
            "powershell -NoProfile -Command \"Start-Sleep -Seconds 20\""
        );

        let shell = batch_shell(None);
        let (application, command_line) = windows_command_line(
            Path::new(r"C:\fixtures\valid_out.cmd"),
            &[
                OsString::from("--out"),
                OsString::from(r"C:\out dir\o.jsonl"),
            ],
        );
        assert_eq!(
            application.map(|units| decode(&units)),
            Some(shell.display().to_string())
        );
        assert_eq!(
            decode(&command_line),
            format!(
                r#"{} /C C:\fixtures\valid_out.cmd --out "C:\out dir\o.jsonl""#,
                shell.display()
            )
        );
    }

    #[test]
    fn create_error_classification_separates_missing_programs_from_isolation_failures() {
        for code in [2u32, 3, 193] {
            assert!(!create_error_is_isolation(code), "{code}");
        }
        for code in [5u32, 87, 1314] {
            assert!(create_error_is_isolation(code), "{code}");
        }
    }
}

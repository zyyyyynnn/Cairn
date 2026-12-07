// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Windows boundaries the flow needs: one setup instance, the folder picker, the unelevated
//! launch of the installed app, and cleanup of data the MSI does not own.
//!
//! ## Design notes
//! - `MsiExecutionLock` waits on Windows Installer's global `\_MSIExecute` mutex, which the setup's own mutex does not cover; registration-only cleanup rechecks the product list before deleting anything.
//! - `InstanceLock::Unavailable` (the check itself failed) lets setup proceed and rely on the MSI's transaction mutex instead of failing closed for a user who cannot open another account's named object.
//! - `activate_window` finds the window by title because the window class is GPUI's shared class.
//! - `browse_for_folder` returns `None` for a cancelled picker, which is not an error the window reports.
//! - `launch_installed_app` launches through the shell (`explorer.exe`) so the app inherits the signed-in user's token instead of the elevated installer's.
//! - `explorer_executable` resolves `explorer.exe` by absolute path because a bare name would resolve against the setup's own user-writable directory first.
//! - `create_payload_dir` creates the private staging directory for the extracted MSI; it is removed when the install session ends.
//! - `remove_product_data` removes every profile's data, the machine data and the autostart values of loaded hives; directories are retried because the service may release its index handles just after the MSI reports success.
//! - `remove_orphan_registration` treats the ARP key as critical because it owns the visible entry; it stops and deletes the service through `service::remove_service`, hands the install folder to `install_dir::spawn_install_dir_cleanup`, and writes every remaining leftover as a warning to the uninstall log.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::registry::{pwstr_to_string, user_profiles, wide};
use cairn_protocol::message::SERVICE_NAME;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    IShellItem, SIGDN_FILESYSPATH,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GENERIC_READ,
    GetLastError, HANDLE, HWND, LPARAM, LocalFree, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetNamedSecurityInfoW, SE_FILE_OBJECT, SetSecurityInfo,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
    GetSecurityDescriptorOwner, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, CreateFileW, DELETE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_DISPOSITION_FLAG_DELETE,
    FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FileAttributeTagInfo, FileDispositionInfo, FileDispositionInfoEx,
    GetFileInformationByHandle, GetFileInformationByHandleEx, GetFinalPathNameByHandleW,
    GetFullPathNameW, GetLongPathNameW, OPEN_EXISTING, READ_CONTROL, SYNCHRONIZE,
    SetFileInformationByHandle, VOLUME_NAME_DOS, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_READ, KEY_SET_VALUE,
    KEY_WOW64_64KEY, REG_EXPAND_SZ, REG_SZ, RegCloseKey, RegDeleteTreeW, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_ProgramData, FOLDERID_PublicDesktop, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_RESTORE, SendMessageTimeoutW,
    SetForegroundWindow, ShowWindow, WM_SETTINGCHANGE,
};
use windows_sys::core::GUID;

impl Drop for InstanceLock {
    fn drop(&mut self) {
        if let InstanceLock::Acquired(handle) = self {
            // SAFETY: `handle` is an owned mutex HANDLE from `CreateMutexW` held until `InstanceLock` drops.
            unsafe {
                let _ = CloseHandle(*handle);
            }
        }
    }
}

pub struct MsiExecutionLock(HANDLE);

impl Drop for MsiExecutionLock {
    fn drop(&mut self) {
        // SAFETY: `self.0` was successfully waited on and acquired in `acquire_msi_execution`.
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn acquire_msi_execution(timeout_ms: u32) -> Option<MsiExecutionLock> {
    let name = wide(OsStr::new(r"Global\_MSIExecute"));
    // SAFETY: `name` is null-terminated and lives for the `CreateMutexW` call.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return None;
    }
    // SAFETY: `handle` is an open mutex handle returned by `CreateMutexW`.
    let wait = unsafe { WaitForSingleObject(handle, timeout_ms) };
    if matches!(wait, WAIT_OBJECT_0 | WAIT_ABANDONED) {
        Some(MsiExecutionLock(handle))
    } else {
        // SAFETY: Wait failed or timed out; close the owned handle before returning `None`.
        unsafe {
            let _ = CloseHandle(handle);
        }
        None
    }
}
pub enum InstanceLock {
    Acquired(HANDLE),
    Running,
    Unavailable,
}

pub fn acquire_instance(mutex_name: &str, window_titles: &[&str]) -> InstanceLock {
    let name = wide(OsStr::new(mutex_name));
    // SAFETY: `name` is null-terminated and lives for the `CreateMutexW` call.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
    if handle.is_null() {
        return InstanceLock::Unavailable;
    }
    // SAFETY: `GetLastError` checks whether `CreateMutexW` opened an existing named mutex.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        for title in window_titles {
            activate_window(title);
        }
        // SAFETY: `handle` is a valid mutex handle from `CreateMutexW` that this instance does not own.
        unsafe {
            let _ = CloseHandle(handle);
        }
        return InstanceLock::Running;
    }
    InstanceLock::Acquired(handle)
}

pub fn activate_window(window_title: &str) -> bool {
    struct Context {
        title: String,
        found: Option<HWND>,
    }

    /// # Safety
    ///
    /// `EnumWindows` must invoke this callback synchronously with a valid top-level `hwnd` and a
    /// non-null `lparam` pointing to a live `Context` for the duration of enumeration.
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
        // SAFETY: `lparam` is `&mut Context` passed synchronously by `EnumWindows`, which does not return
        // until enumeration finishes, and `hwnd` is the top-level window enumerated by Win32.
        unsafe {
            let context = &mut *(lparam as *mut Context);
            let mut buffer = [0u16; 96];
            let length = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
            if length > 0 && String::from_utf16_lossy(&buffer[..length as usize]) == context.title {
                context.found = Some(hwnd);
                return 0;
            }
            1
        }
    }

    let mut context = Context {
        title: window_title.to_string(),
        found: None,
    };
    // SAFETY: `enum_proc` runs synchronously inside `EnumWindows` while `context` lives on this stack frame.
    unsafe {
        let _ = EnumWindows(Some(enum_proc), &raw mut context as isize);
    }
    if let Some(hwnd) = context.found {
        // SAFETY: `hwnd` was found by `EnumWindows`; restoring and focusing an existing HWND is checked by Win32.
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
        true
    } else {
        false
    }
}

pub fn browse_for_folder(title: &str) -> Option<PathBuf> {
    // SAFETY: calls standard shell COM dialog APIs on the UI thread; `title` stays alive across
    // `SetTitle` and `display` is freed via `CoTaskMemFree`.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let options = dialog.GetOptions().ok()?;
        dialog
            .SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
            .ok()?;
        let title = wide(OsStr::new(title));
        dialog
            .SetTitle(windows::core::PCWSTR(title.as_ptr()))
            .ok()?;
        if dialog
            .Show(Some(
                windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow(),
            ))
            .is_err()
        {
            return None;
        }
        let item: IShellItem = dialog.GetResult().ok()?;
        let display = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = display.to_string().ok().map(PathBuf::from);
        windows::Win32::System::Com::CoTaskMemFree(Some(display.0 as *const core::ffi::c_void));
        path
    }
}

pub fn launch_installed_app(exe: &Path) -> Result<(), String> {
    Command::new(explorer_executable())
        .arg(exe)
        .spawn()
        .map(|_| ())
        .map_err(|err| err.to_string())
}

pub fn explorer_executable() -> PathBuf {
    let mut buffer = [0u16; 260];
    // SAFETY: `buffer` is a writable stack array of MAX_PATH UTF-16 code units.
    let length = unsafe {
        windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW(
            buffer.as_mut_ptr(),
            buffer.len() as u32,
        )
    } as usize;
    let windows = if length > 0 && length < buffer.len() {
        PathBuf::from(String::from_utf16_lossy(&buffer[..length]))
    } else {
        PathBuf::from(r"C:\Windows")
    };
    windows.join("explorer.exe")
}

pub fn install_log_path() -> std::io::Result<PathBuf> {
    log_path("log")
}

pub fn uninstall_log_path() -> std::io::Result<PathBuf> {
    log_path("uninstall.log")
}

fn log_path(suffix: &str) -> std::io::Result<PathBuf> {
    let dir = log_directory()?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    Ok(dir.join(format!(
        "CairnSetup-{stamp}-{}.{suffix}",
        std::process::id()
    )))
}

pub(crate) fn log_directory() -> std::io::Result<PathBuf> {
    let dir = staging_root()?.join("logs");
    secure_staging_root(&dir)?;
    sweep_old_logs(&dir);
    Ok(dir)
}

fn sweep_old_logs(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let age = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .unwrap_or_default();
        if is_stale_log(&name, age) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn is_stale_log(name: &str, age: std::time::Duration) -> bool {
    const A_WEEK: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);
    age >= A_WEEK && name.starts_with("CairnSetup-") && name.ends_with(".log")
}

fn known_folder(folder: &GUID) -> std::io::Result<PathBuf> {
    let mut path: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: `folder` is a known-folder GUID; the shell returns a CoTaskMem-allocated,
    // null-terminated path that is freed below.
    let result = unsafe {
        SHGetKnownFolderPath(
            folder,
            KF_FLAG_DEFAULT as u32,
            std::ptr::null_mut(),
            &raw mut path,
        )
    };
    if result < 0 || path.is_null() {
        return Err(std::io::Error::other(format!(
            "SHGetKnownFolderPath failed: 0x{result:08X}"
        )));
    }
    // SAFETY: `path` is the null-terminated string returned above.
    let text = unsafe { pwstr_to_string(path) };
    // SAFETY: `path` is the CoTaskMem allocation returned by SHGetKnownFolderPath.
    unsafe {
        CoTaskMemFree(path as *const std::ffi::c_void);
    }
    Ok(PathBuf::from(text))
}

fn program_data_root() -> std::io::Result<PathBuf> {
    known_folder(&FOLDERID_ProgramData)
}

fn public_desktop_root() -> std::io::Result<PathBuf> {
    known_folder(&FOLDERID_PublicDesktop)
}

fn staging_root() -> std::io::Result<PathBuf> {
    let root = match program_data_root() {
        Ok(base) => base.join("CairnSetup"),
        Err(error) if cfg!(debug_assertions) => {
            tracing::warn!("ProgramData is unavailable: {error}");
            let fallback = std::env::temp_dir().join("CairnSetup");
            std::fs::create_dir_all(&fallback)?;
            sweep_stale_staging(&fallback);
            return Ok(fallback);
        }
        Err(error) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("could not resolve ProgramData: {error}"),
            ));
        }
    };
    match secure_staging_root(&root) {
        Ok(()) => {
            sweep_stale_staging(&root);
            return Ok(root);
        }
        Err(error) if cfg!(debug_assertions) => {
            tracing::warn!("installer staging directory is not secure: {error}");
        }
        Err(error) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "could not secure the installer staging directory {}: {error}",
                    root.display()
                ),
            ));
        }
    }
    let fallback = std::env::temp_dir().join("CairnSetup");
    if is_reparse_point(&fallback).unwrap_or(false) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "refusing fallback staging directory because {} is a reparse point",
                fallback.display()
            ),
        ));
    }
    std::fs::create_dir_all(&fallback)?;
    open_staging_directory(&fallback, false)
        .and_then(|handle| handle.staging_attributes())
        .and_then(check_staging_attributes)?;
    sweep_stale_staging(&fallback);
    Ok(fallback)
}

const STAGING_SDDL: &str = "O:BAD:P(A;OICI;GA;;;SY)(A;OICI;GA;;;BA)";

struct OwnedDescriptor(PSECURITY_DESCRIPTOR);

impl Drop for OwnedDescriptor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: LocalAlloc'd by ConvertStringSecurityDescriptorToSecurityDescriptorW or
            // GetNamedSecurityInfoW; every pointer derived from it is gone by this point.
            unsafe {
                let _ = LocalFree(self.0);
            }
        }
    }
}

fn secure_staging_root(root: &Path) -> std::io::Result<()> {
    let sddl: Vec<u16> = STAGING_SDDL
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `sddl` is a valid null-terminated SDDL string; `descriptor` receives the allocation.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &raw mut descriptor,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let descriptor = OwnedDescriptor(descriptor);

    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut present: windows_sys::core::BOOL = 0;
    let mut defaulted: windows_sys::core::BOOL = 0;
    // SAFETY: `descriptor` is alive for the whole block, and the out-parameters point at locals.
    unsafe {
        if GetSecurityDescriptorOwner(descriptor.0, &raw mut owner, &raw mut defaulted) == 0
            || GetSecurityDescriptorDacl(
                descriptor.0,
                &raw mut present,
                &raw mut dacl,
                &raw mut defaulted,
            ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    if owner.is_null() || present == 0 || dacl.is_null() {
        return Err(std::io::Error::other(
            "the staging security descriptor is incomplete",
        ));
    }

    let path = wide(root.as_os_str());
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    // SAFETY: `path` is null-terminated and `security` stays alive across the call.
    let created = unsafe { CreateDirectoryW(path.as_ptr(), &raw const security) };
    if created == 0 {
        // SAFETY: reads the error left by the failed CreateDirectoryW.
        let error = unsafe { GetLastError() };
        if error != ERROR_ALREADY_EXISTS {
            return Err(std::io::Error::from_raw_os_error(error as i32));
        }
        secure_existing_staging_root(root, owner, dacl)?;
    }

    verify_staging_root(root)
}

pub(crate) struct OwnedHandle(HANDLE);

impl OwnedHandle {
    pub(crate) fn verify(&self, expected: &Path) -> std::io::Result<u32> {
        verify_cleanup_handle(self.0, expected)
    }

    pub(crate) fn delete(&self, is_dir: bool) -> std::io::Result<()> {
        delete_cleanup_handle(self.0, is_dir)
    }

    pub(crate) fn staging_attributes(&self) -> std::io::Result<u32> {
        staging_attributes(self.0)
    }

    pub(crate) fn file_identity(&self) -> std::io::Result<(u32, u32, u32)> {
        file_identity(self.0)
    }

    pub(crate) fn set_security(&self, owner: PSID, dacl: *mut ACL) -> std::io::Result<()> {
        // SAFETY: the handle is open with WRITE_DAC/WRITE_OWNER; `owner` and `dacl` belong to the
        // live descriptor built by `secure_staging_root`.
        let error = unsafe {
            SetSecurityInfo(
                self.0,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION
                    | DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION,
                owner,
                std::ptr::null_mut(),
                dacl,
                std::ptr::null_mut(),
            )
        };
        if error != ERROR_SUCCESS {
            return Err(std::io::Error::from_raw_os_error(error as i32));
        }
        Ok(())
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle was opened by CreateFileW for this guard alone.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub(crate) fn open_cleanup_handle(path: &Path) -> std::io::Result<OwnedHandle> {
    let wide_path = wide(path.as_os_str());
    // SAFETY: `wide_path` is null-terminated and null security attributes select the defaults;
    // the returned handle is owned by the guard.
    let handle = unsafe {
        CreateFileW(
            wide_path.as_ptr(),
            DELETE | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(OwnedHandle(handle))
}

fn normalized_cleanup_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_start_matches(r"\\?\")
        .to_lowercase()
}

fn expand_expected_cleanup_path(path: &Path) -> std::io::Result<String> {
    let raw_wide = wide(path.as_os_str());
    let mut full_buf = vec![0u16; 32_768];
    let full_len = loop {
        // SAFETY: `raw_wide` is NUL-terminated and `full_buf` is writable for its full length.
        let len = unsafe {
            GetFullPathNameW(
                raw_wide.as_ptr(),
                full_buf.len() as u32,
                full_buf.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        };
        if len == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if (len as usize) < full_buf.len() {
            break len as usize;
        }
        full_buf.resize(len as usize + 1, 0);
    };
    full_buf[full_len] = 0;

    let mut long_buf = vec![0u16; full_len.max(32_768) + 1];
    let long_len = loop {
        // SAFETY: `full_buf` is NUL-terminated at `full_len` and `long_buf` is writable.
        let len = unsafe {
            GetLongPathNameW(
                full_buf.as_ptr(),
                long_buf.as_mut_ptr(),
                long_buf.len() as u32,
            )
        };
        if len == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if (len as usize) < long_buf.len() {
            break len as usize;
        }
        long_buf.resize(len as usize + 1, 0);
    };

    Ok(normalized_cleanup_path(Path::new(
        &String::from_utf16_lossy(&long_buf[..long_len]),
    )))
}

fn verify_cleanup_handle(handle: HANDLE, expected: &Path) -> std::io::Result<u32> {
    let attributes = staging_attributes(handle)?;
    let mut buf = vec![0u16; 32_768];
    let actual = loop {
        // SAFETY: the handle remains open and `buf` is writable for its full length.
        let len = unsafe {
            GetFinalPathNameByHandleW(
                handle,
                buf.as_mut_ptr(),
                buf.len() as u32,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        };
        if len == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if len < buf.len() as u32 {
            break normalized_cleanup_path(Path::new(&String::from_utf16_lossy(
                &buf[..len as usize],
            )));
        }
        buf.resize(len as usize + 1, 0);
    };
    if actual != expand_expected_cleanup_path(expected)? {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "cleanup handle for {} resolved to {}",
                expected.display(),
                actual
            ),
        ));
    }
    Ok(attributes)
}

fn delete_cleanup_handle(handle: HANDLE, is_dir: bool) -> std::io::Result<()> {
    // SAFETY: the handle is owned by the caller and the information structure matches the class.
    let ok = unsafe {
        if is_dir {
            let info = FILE_DISPOSITION_INFO_EX {
                Flags: FILE_DISPOSITION_FLAG_DELETE
                    | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
                    | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
            };
            SetFileInformationByHandle(
                handle,
                FileDispositionInfoEx,
                (&raw const info).cast(),
                size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
            )
        } else {
            let info = FILE_DISPOSITION_INFO { DeleteFile: 1 };
            SetFileInformationByHandle(
                handle,
                FileDispositionInfo,
                (&raw const info).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        }
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn remove_opened_tree(
    handle: OwnedHandle,
    path: &Path,
    allow_reparse: bool,
) -> std::io::Result<()> {
    let attributes = handle.verify(path)?;
    let is_reparse = attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    let is_dir = attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
    if is_reparse {
        if !allow_reparse {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "refusing to recurse into reparse directory {}",
                    path.display()
                ),
            ));
        }
        return handle.delete(is_dir);
    }
    if !is_dir {
        return handle.delete(false);
    }
    for entry in std::fs::read_dir(path)? {
        let child = entry?;
        let child_handle = open_cleanup_handle(&child.path())?;
        remove_opened_tree(child_handle, &child.path(), true)?;
    }
    handle.delete(true)
}

fn open_staging_directory(path: &Path, write: bool) -> std::io::Result<OwnedHandle> {
    let wide_path = wide(path.as_os_str());
    let access = if write {
        GENERIC_READ | READ_CONTROL | WRITE_DAC | WRITE_OWNER
    } else {
        GENERIC_READ | READ_CONTROL
    };
    // SAFETY: `wide_path` is null-terminated and null security attributes select the defaults;
    // the returned handle is owned by the guard.
    let handle = unsafe {
        CreateFileW(
            wide_path.as_ptr(),
            access,
            FILE_SHARE_READ,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(OwnedHandle(handle))
}

fn staging_attributes(handle: HANDLE) -> std::io::Result<u32> {
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: the handle is open and `info` is the exact structure the class writes.
    // SAFETY: the handle is open and `info` is writable for the structure the class writes.
    if unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileAttributeTagInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(info.FileAttributes)
}

fn file_identity(handle: HANDLE) -> std::io::Result<(u32, u32, u32)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open and `info` is the structure the call writes.
    // SAFETY: the handle is open and `info` is the structure the call writes.
    if unsafe { GetFileInformationByHandle(handle, &raw mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

fn secure_existing_staging_root(root: &Path, owner: PSID, dacl: *mut ACL) -> std::io::Result<()> {
    let handle = open_staging_directory(root, true)?;
    check_staging_attributes(handle.staging_attributes()?)?;
    handle.set_security(owner, dacl)?;
    let secured = handle.file_identity()?;
    let named = open_staging_directory(root, false)?;
    check_staging_attributes(named.staging_attributes()?)?;
    if named.file_identity()? != secured {
        return Err(std::io::Error::other(
            "the installer staging directory changed while it was secured",
        ));
    }
    Ok(())
}

fn check_staging_attributes(attributes: u32) -> std::io::Result<()> {
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(std::io::Error::other(
            "the installer staging directory is a reparse point",
        ));
    }
    if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(std::io::Error::other(
            "the installer staging path is not a directory",
        ));
    }
    Ok(())
}

fn verify_staging_root(root: &Path) -> std::io::Result<()> {
    let path = wide(root.as_os_str());
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `path` is null-terminated and the descriptor is freed by the guard below; null
    // out-parameters skip the owner/group/DACL/SACL slots this check does not need.
    let error = unsafe {
        GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if error != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(error as i32));
    }
    let descriptor = OwnedDescriptor(descriptor);

    let mut owner: PSID = std::ptr::null_mut();
    let mut defaulted: windows_sys::core::BOOL = 0;
    let mut present: windows_sys::core::BOOL = 0;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut control: u16 = 0;
    let mut revision = 0u32;
    // SAFETY: `descriptor` is alive for the whole block; the pointers are read-only views into it.
    unsafe {
        if GetSecurityDescriptorOwner(descriptor.0, &raw mut owner, &raw mut defaulted) == 0
            || GetSecurityDescriptorDacl(
                descriptor.0,
                &raw mut present,
                &raw mut dacl,
                &raw mut defaulted,
            ) == 0
            || GetSecurityDescriptorControl(descriptor.0, &raw mut control, &raw mut revision) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    if present == 0 || dacl.is_null() || control & SE_DACL_PROTECTED == 0 {
        return Err(std::io::Error::other(
            "the staging directory lost its protected DACL",
        ));
    }

    let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: `owner` points into `descriptor`; the returned string is released below.
    if unsafe { ConvertSidToStringSidW(owner, &raw mut text) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if text.is_null() {
        return Err(std::io::Error::other("the staging owner SID is unreadable"));
    }
    // SAFETY: `text` is the null-terminated string returned by ConvertSidToStringSidW above.
    let owner_text = unsafe { pwstr_to_string(text) };
    // SAFETY: `text` is the LocalAlloc'd string returned by ConvertSidToStringSidW.
    unsafe {
        let _ = LocalFree(text as *mut std::ffi::c_void);
    }
    if owner_text != "S-1-5-32-544" && owner_text != "S-1-5-18" {
        return Err(std::io::Error::other(format!(
            "the staging directory is owned by {owner_text}"
        )));
    }
    Ok(())
}

fn sweep_stale_staging(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let age = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .unwrap_or_default();
        if !is_stale_staging_entry(&name, age) {
            continue;
        }
        if metadata.is_dir() {
            let _ = std::fs::remove_dir_all(entry.path());
        } else {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn is_stale_staging_entry(name: &str, age: std::time::Duration) -> bool {
    const A_DAY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
    age >= A_DAY && name.starts_with("payload-")
}

pub fn create_payload_dir() -> std::io::Result<PathBuf> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let dir = staging_root()?.join(format!("payload-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&dir)?;
    secure_staging_root(&dir)?;
    Ok(dir)
}

fn product_data_dirs(profiles: &[(String, PathBuf)]) -> Vec<(PathBuf, PathBuf)> {
    let mut dirs = Vec::new();
    if let Ok(base) = program_data_root() {
        let target = base.join("Cairn");
        push_unique_pair(&mut dirs, base, target);
    }
    for (_, profile) in profiles {
        push_user_data_dirs(&mut dirs, profile);
    }
    dirs
}

fn push_user_data_dirs(dirs: &mut Vec<(PathBuf, PathBuf)>, profile: &Path) {
    let app_data = profile.join("AppData");
    push_unique_pair(
        dirs,
        profile.to_path_buf(),
        app_data.join("Roaming").join("Cairn"),
    );
    push_unique_pair(
        dirs,
        profile.to_path_buf(),
        app_data.join("Local").join("Cairn"),
    );
}

fn push_unique_pair(dirs: &mut Vec<(PathBuf, PathBuf)>, root: PathBuf, target: PathBuf) {
    let key = target.to_string_lossy().to_ascii_lowercase();
    if dirs
        .iter()
        .any(|(_, existing)| existing.to_string_lossy().to_ascii_lowercase() == key)
    {
        return;
    }
    dirs.push((root, target));
}

fn is_reparse_point(path: &Path) -> std::io::Result<bool> {
    use std::os::windows::fs::MetadataExt;
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok((meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

fn remove_dir_tree_safe(expected_root: &Path, target: &Path) -> std::io::Result<()> {
    target.strip_prefix(expected_root).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "{} escapes expected root {}",
                target.display(),
                expected_root.display()
            ),
        )
    })?;
    let handle = match open_cleanup_handle(target) {
        Ok(handle) => handle,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    remove_opened_tree(handle, target, false)
}

pub fn remove_product_data() -> Vec<String> {
    let profiles = match user_profiles() {
        Ok(profiles) => profiles,
        Err(error) => return vec![format!("user profile enumeration: {error}")],
    };
    let mut failures = Vec::new();
    for (expected_root, dir) in product_data_dirs(&profiles) {
        if !dir.exists() {
            continue;
        }
        let mut last_error = None;
        for attempt in 0..6 {
            match remove_dir_tree_safe(&expected_root, &dir) {
                Ok(()) => {
                    last_error = None;
                    break;
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    last_error = None;
                    break;
                }
                Err(err) => {
                    let abort_retry = err.kind() == std::io::ErrorKind::InvalidInput;
                    last_error = Some(err.to_string());
                    if abort_retry {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(200 * (attempt + 1)));
                }
            }
        }
        if let Some(error) = last_error {
            failures.push(format!("{}: {error}", dir.display()));
        }
    }
    failures.extend(remove_autostart_values_for(&profiles));
    failures
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

fn remove_autostart_values_for(profiles: &[(String, PathBuf)]) -> Vec<String> {
    let mut failures = Vec::new();
    for (sid, _) in profiles {
        let subkey = format!(r"{sid}\{RUN_KEY}");
        if let Err(error) = remove_run_value(HKEY_USERS, &subkey) {
            failures.push(format!("autostart value for {sid}: {error}"));
        }
    }
    if let Err(error) = remove_run_value(HKEY_CURRENT_USER, RUN_KEY) {
        failures.push(format!("autostart value: {error}"));
    }
    failures
}

fn remove_run_value(root: HKEY, subkey: &str) -> Result<(), String> {
    let subkey_wide = wide(OsStr::new(subkey));
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: `subkey_wide` is null-terminated and outlives `RegOpenKeyExW`; `key` is a stack out-parameter.
    let status =
        unsafe { RegOpenKeyExW(root, subkey_wide.as_ptr(), 0, KEY_SET_VALUE, &raw mut key) };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if status != ERROR_SUCCESS {
        return Err(format!("RegOpenKeyExW failed: {status:?}"));
    }
    // SAFETY: `key` is an open registry key with `KEY_SET_VALUE` permission and static wide literal `"Cairn"`.
    let deleted = unsafe { RegDeleteValueW(key, windows_sys::core::w!("Cairn")) };
    // SAFETY: `key` was opened above and is closed exactly once here.
    unsafe {
        let _ = RegCloseKey(key);
    }
    if deleted != ERROR_SUCCESS && deleted != ERROR_FILE_NOT_FOUND {
        return Err(format!("RegDeleteValueW failed: {deleted:?}"));
    }
    Ok(())
}

const ENVIRONMENT_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";

pub fn remove_orphan_registration(install_dir: &Path) -> Result<Vec<String>, String> {
    remove_hklm_key_tree(crate::ARP_REGISTRY_KEY)
        .map_err(|error| format!("Apps & features entry: {error}"))?;

    let mut warnings = Vec::new();
    if let Err(error) = remove_hklm_key_tree(crate::PRODUCT_REGISTRY_KEY) {
        warnings.push(format!("Cairn registry key: {error}"));
    }
    if let Err(error) = remove_machine_path_entry(install_dir) {
        warnings.push(format!("machine PATH: {error}"));
    }
    if let Err(error) = crate::service::remove_service(SERVICE_NAME) {
        warnings.push(format!("service: {error}"));
    }
    warnings.extend(remove_orphan_shortcuts());
    warnings.extend(remove_product_data());
    match crate::install_dir::spawn_install_dir_cleanup(install_dir) {
        Ok(deferred) => warnings.extend(deferred.residual_warning()),
        Err(error) => warnings.push(format!("install folder: {error}")),
    }
    Ok(warnings)
}

fn remove_hklm_key_tree(subkey: &str) -> Result<(), String> {
    let subkey = wide(OsStr::new(subkey));
    // SAFETY: `subkey` is a null-terminated registry path under `HKEY_LOCAL_MACHINE`.
    let status = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, subkey.as_ptr()) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    Err(format!("RegDeleteTreeW failed: {status:?}"))
}

fn remove_machine_path_entry(install_dir: &Path) -> Result<(), String> {
    let key_name = wide(OsStr::new(ENVIRONMENT_KEY));
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: `key_name` is null-terminated and lives for the call; `key` receives the opened handle.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            key_name.as_ptr(),
            0,
            KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY,
            &raw mut key,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if status != ERROR_SUCCESS {
        return Err(format!("RegOpenKeyExW failed: {status:?}"));
    }

    let result = (|| -> Result<(), String> {
        let mut value_type = REG_SZ;
        let mut size = 0u32;
        // SAFETY: querying value length with `None` buffer on the open `key`.
        let status = unsafe {
            RegQueryValueExW(
                key,
                windows_sys::core::w!("Path"),
                std::ptr::null(),
                &raw mut value_type,
                std::ptr::null_mut(),
                &raw mut size,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if status != ERROR_SUCCESS {
            return Err(format!("RegQueryValueExW failed: {status:?}"));
        }
        let mut buffer = vec![0u16; (size as usize / 2).max(1)];
        let mut read = size;
        // SAFETY: `buffer` has at least `read` bytes of writable allocation matching `&mut read`.
        let status = unsafe {
            RegQueryValueExW(
                key,
                windows_sys::core::w!("Path"),
                std::ptr::null(),
                &raw mut value_type,
                buffer.as_mut_ptr().cast(),
                &raw mut read,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!("RegQueryValueExW failed: {status:?}"));
        }
        let length = (read as usize / 2).min(buffer.len());
        let current = String::from_utf16_lossy(&buffer[..length]);
        let current = current.trim_end_matches('\0');

        let Some(replacement) = path_without_entry(current, install_dir) else {
            return Ok(());
        };
        let write_type = if value_type == REG_EXPAND_SZ {
            REG_EXPAND_SZ
        } else {
            REG_SZ
        };
        let replacement = wide(OsStr::new(&replacement));
        // SAFETY: `replacement` is a contiguous initialized `[u16]` slice, valid to view as `len * 2` bytes.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                replacement.as_ptr() as *const u8,
                replacement.len() * size_of::<u16>(),
            )
        };
        // SAFETY: `key` is open with `KEY_SET_VALUE` and `bytes` is a NUL-terminated UTF-16 buffer.
        let status = unsafe {
            RegSetValueExW(
                key,
                windows_sys::core::w!("Path"),
                0,
                write_type,
                bytes.as_ptr(),
                bytes.len() as u32,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!("RegSetValueExW failed: {status:?}"));
        }
        broadcast_environment_change();
        Ok(())
    })();

    // SAFETY: `key` was opened at the top of `remove_machine_path_entry` and is closed once here.
    unsafe {
        let _ = RegCloseKey(key);
    }
    result
}

fn path_without_entry(current: &str, install_dir: &Path) -> Option<String> {
    let install = install_dir
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    if install.is_empty() {
        return None;
    }
    let mut kept = Vec::new();
    let mut changed = false;
    for part in current.split(';') {
        let entry = part
            .trim()
            .trim_matches('"')
            .trim_end_matches(['\\', '/'])
            .to_ascii_lowercase();
        if entry == install {
            changed = true;
        } else {
            kept.push(part.to_string());
        }
    }
    changed.then(|| kept.join(";"))
}

fn broadcast_environment_change() {
    let environment = wide(OsStr::new("Environment"));
    // SAFETY: `environment` is null-terminated and outlives the synchronous `SendMessageTimeoutW` broadcast.
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            environment.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            5000,
            std::ptr::null_mut(),
        );
    }
}

fn remove_orphan_shortcuts() -> Vec<String> {
    let mut failures = Vec::new();
    if let Ok(base) = program_data_root() {
        let dir = base
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Cairn");
        if dir.is_dir()
            && let Err(error) = std::fs::remove_dir_all(&dir)
        {
            failures.push(format!("start menu: {error}"));
        }
    }
    if let Ok(desktop) = public_desktop_root() {
        let shortcut = desktop.join("Cairn.lnk");
        if shortcut.is_file()
            && let Err(error) = std::fs::remove_file(&shortcut)
        {
            failures.push(format!("desktop shortcut: {error}"));
        }
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::{
        check_staging_attributes, explorer_executable, is_stale_log, is_stale_staging_entry,
        path_without_entry, push_user_data_dirs, secure_staging_root,
    };
    use std::path::{Path, PathBuf};
    use std::time::Duration;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    };

    #[test]
    fn the_machine_path_loses_only_the_install_entry() {
        let install = Path::new(r"C:\Program Files\Cairn");
        assert_eq!(
            path_without_entry(r"C:\Tools;C:\Program Files\Cairn;C:\More", install),
            Some(r"C:\Tools;C:\More".to_string())
        );
        assert_eq!(
            path_without_entry(r#""C:\Program Files\Cairn\";C:\Tools"#, install),
            Some(r"C:\Tools".to_string())
        );
        assert_eq!(
            path_without_entry(r"%SystemRoot%;C:\Program Files\CAIRN", install),
            Some(r"%SystemRoot%".to_string())
        );
        assert_eq!(
            path_without_entry(r"C:\Tools;C:\Program Files\Cairn64", install),
            None
        );
        assert_eq!(path_without_entry(";C:\\Tools", Path::new("")), None);
    }

    #[test]
    fn only_old_installer_logs_are_swept() {
        let old = Duration::from_secs(8 * 24 * 60 * 60);
        let young = Duration::from_secs(6 * 24 * 60 * 60);
        assert!(is_stale_log("CairnSetup-1-2.log", old));
        assert!(is_stale_log("CairnSetup-1-2.uninstall.log", old));
        assert!(!is_stale_log("CairnSetup-1-2.log", young));
        assert!(!is_stale_log("notes.txt", old));
    }

    #[test]
    fn every_profile_contributes_its_roaming_and_local_data_once() {
        let mut dirs = Vec::new();
        let profile = Path::new(r"C:\Users\Alice");
        push_user_data_dirs(&mut dirs, profile);
        push_user_data_dirs(&mut dirs, profile);
        assert_eq!(
            dirs,
            [
                (
                    profile.to_path_buf(),
                    PathBuf::from(r"C:\Users\Alice\AppData\Roaming\Cairn")
                ),
                (
                    profile.to_path_buf(),
                    PathBuf::from(r"C:\Users\Alice\AppData\Local\Cairn")
                ),
            ]
        );
    }

    #[test]
    fn staging_attributes_reject_reparse_points_and_files() {
        assert!(check_staging_attributes(FILE_ATTRIBUTE_DIRECTORY).is_ok());
        assert!(
            check_staging_attributes(FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
                .is_err()
        );
        assert!(check_staging_attributes(0).is_err());
    }

    #[test]
    #[ignore = "requires elevated Administrator privileges"]
    fn staging_root_is_locked_to_administrators() {
        for precreated in [false, true] {
            let temp = tempfile::tempdir().expect("temp dir");
            let root = temp.path().join("CairnSetup");
            if precreated {
                std::fs::create_dir(&root).expect("create root");
            }
            secure_staging_root(&root).unwrap_or_else(|error| {
                panic!("staging ACL could not be applied (precreated={precreated}): {error}")
            });
            std::fs::write(root.join("probe"), b"ok")
                .expect("the elevated process keeps access to a staging root it has secured");

            for logs_precreated in [false, true] {
                let logs = root.join(if logs_precreated {
                    "logs"
                } else {
                    "logs-created"
                });
                if logs_precreated {
                    std::fs::create_dir(&logs).expect("create logs");
                }
                secure_staging_root(&logs).unwrap_or_else(|error| {
                    panic!(
                        "logs ACL could not be applied (root_precreated={precreated}, logs_precreated={logs_precreated}): {error}"
                    )
                });
                std::fs::write(logs.join("probe.log"), b"ok")
                    .expect("the elevated process keeps access to a logs directory it has secured");
            }
        }
    }

    #[test]
    fn a_junction_cannot_be_used_as_a_staging_directory() {
        let temp = tempfile::tempdir().expect("temp dir");
        let target = temp.path().join("target");
        std::fs::create_dir(&target).expect("target dir");
        let link = temp.path().join("CairnSetup");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .status()
            .expect("run mklink");
        assert!(status.success(), "mklink /J failed with status {status}");
        let error = secure_staging_root(&link).expect_err("a junction must be rejected");
        assert!(
            error.to_string().contains("reparse point"),
            "the junction was not rejected as a reparse point: {error}"
        );
    }

    #[test]
    fn only_old_installer_owned_staging_entries_are_swept() {
        let old = Duration::from_secs(25 * 60 * 60);
        let young = Duration::from_secs(60);
        assert!(is_stale_staging_entry("payload-123-456", old));
        assert!(!is_stale_staging_entry("payload-123-456", young));
        assert!(!is_stale_staging_entry("logs", old));
        assert!(!is_stale_staging_entry("notes.txt", old));
    }

    #[test]
    fn the_shell_is_launched_by_absolute_path() {
        let explorer = explorer_executable();
        assert!(explorer.is_absolute(), "{}", explorer.display());
        assert_eq!(
            explorer.file_name(),
            Some(std::ffi::OsStr::new("explorer.exe"))
        );
    }

    #[test]
    fn remove_dir_tree_safe_blocks_reparse_junction_and_removes_regular_subtrees() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path().join("Profile");
        let outside = temp.path().join("OutsideTarget");
        let outside_sentinel = outside.join("keep.txt");
        let data_dir = root.join("AppData").join("Local").join("Cairn");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(&outside_sentinel, b"do-not-delete").unwrap();
        std::fs::create_dir_all(data_dir.parent().unwrap()).unwrap();

        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&data_dir)
            .arg(&outside)
            .status()
            .expect("mklink /J");
        assert!(status.success(), "mklink failed: {status}");
        let err = super::remove_dir_tree_safe(&root, &data_dir).expect_err("junction refused");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(outside_sentinel.exists());
        std::fs::remove_dir(&data_dir).unwrap();

        std::fs::create_dir_all(data_dir.join("sub")).unwrap();
        std::fs::write(data_dir.join("sub").join("cache.idx"), b"abc").unwrap();
        let nested_link = data_dir.join("child_link");
        let nested_status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&nested_link)
            .arg(&outside)
            .status()
            .expect("mklink nested");
        assert!(nested_status.success(), "nested mklink failed");
        super::remove_dir_tree_safe(&root, &data_dir).expect("regular data subtree removes safely");
        assert!(!data_dir.exists());
        assert!(outside_sentinel.exists());
    }

    #[test]
    fn remove_dir_tree_safe_accepts_short_paths_and_still_blocks_junctions() {
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path().join("LongRunnerProfileDirectory");
        let target = root.join("AppData").join("Local").join("CairnLongFolder");
        std::fs::create_dir_all(target.join("nested")).unwrap();
        std::fs::write(target.join("nested").join("data.bin"), b"ok").unwrap();

        let wide_root = super::wide(root.as_os_str());
        let mut short_buf = vec![0u16; 32_768];
        // SAFETY: `wide_root` is NUL-terminated and `short_buf` is writable.
        let short_len = unsafe {
            GetShortPathNameW(
                wide_root.as_ptr(),
                short_buf.as_mut_ptr(),
                short_buf.len() as u32,
            )
        };
        assert!(short_len > 0, "GetShortPathNameW failed");
        let short_root = PathBuf::from(String::from_utf16_lossy(&short_buf[..short_len as usize]));
        let short_target = short_root
            .join("AppData")
            .join("Local")
            .join(".")
            .join("CairnLongFolder");

        super::remove_dir_tree_safe(&short_root, &short_target)
            .expect("8.3 short path should expand to the same long directory");
        assert!(!target.exists());

        let outside = temp.path().join("OutsideTarget");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&target)
            .arg(&outside)
            .status()
            .expect("mklink /J");
        assert!(status.success(), "mklink failed: {status}");
        let err = super::remove_dir_tree_safe(&short_root, &short_target)
            .expect_err("junction via short path must still be refused");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        std::fs::remove_dir(&target).unwrap();
    }
}

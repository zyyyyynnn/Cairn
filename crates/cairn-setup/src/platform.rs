// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Windows boundaries the flow needs: one setup instance, the folder picker, the unelevated
//! launch of the installed app, and cleanup of data the MSI does not own.
//!
//! ## Design notes
//! - `MsiExecutionLock` waits on Windows Installer's global `\_MSIExecute` mutex, which the setup's own mutex does not cover; registration-only cleanup rechecks the product list before deleting anything.
//! - `InstanceLock::Unavailable` (the check itself failed) lets setup proceed and rely on the MSI's transaction mutex instead of failing closed for a user who cannot open another account's named object. `InstanceLock::Acquired` holds the owned mutex handle until the lock drops.
//! - `browse_for_folder` returns `None` for a cancelled picker, which is not an error the window reports.
//! - `launch_installed_app` launches through the shell (`explorer.exe`) so the app inherits the signed-in user's token instead of the elevated installer's.
//! - `explorer_executable` resolves `explorer.exe` by absolute path because a bare name would resolve against the setup's own user-writable directory first.
//! - `create_payload_dir` creates the private staging directory for the extracted MSI; it is removed when the install session ends.
//! - `remove_product_data` removes every profile's data, the machine data and the autostart values of loaded hives; directories are retried because the service may release its index handles just after the MSI reports success. The maintenance window's own data is emptied the same way, and what this process still holds in it goes to `deferred_removal`.
//! - `remove_orphan_registration` treats the ARP key as critical because it owns the visible entry; it stops and deletes the service through `service::remove_service`, hands the install folder to `deferred_removal::remove_install_dir`, and writes every remaining leftover as a warning to the uninstall log.
//! - `remove_retired_data` deletes the preferences and logs of the version before the Native Shell window after a successful install; the in-app updater's download directory under the same product folder stays.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::fs_cleanup::{OwnedHandle, query_utf16_path};
use crate::identity::{APP_ID, PRODUCT_DIR_NAME, SERVICE_NAME, SETUP_APP_ID};
use crate::registry::{pwstr_to_string, user_profiles};

pub(crate) use crate::fs_cleanup::remove_dir_tree_safe;

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
use windows_sys::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows_sys::Win32::System::SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_ProgramData, FOLDERID_PublicDesktop, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, FileOpenDialog, KF_FLAG_DEFAULT, SHGetKnownFolderPath, SIGDN_FILESYSPATH,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowTextW, SW_RESTORE, SetForegroundWindow, ShowWindow,
};
use windows_sys::core::GUID;

pub(crate) mod handles;
mod staging;

pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct MsiExecutionLock(OwnedHandle);

impl Drop for MsiExecutionLock {
    fn drop(&mut self) {
        // SAFETY: `self.0` was successfully waited on and acquired in `acquire_msi_execution`.
        unsafe {
            let _ = ReleaseMutex(self.0.raw());
        }
    }
}

pub fn acquire_msi_execution(timeout_ms: u32) -> Option<MsiExecutionLock> {
    let name = crate::win32_wide::to_wide_os_nul_checked(OsStr::new(r"Global\_MSIExecute"))
        .expect("static mutex name contains no NUL");
    // SAFETY: `name` is null-terminated and lives for the `CreateMutexW` call.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return None;
    }
    // SAFETY: `handle` is a non-null mutex handle freshly returned by `CreateMutexW`.
    let handle = unsafe { OwnedHandle::from_raw(handle) };
    // SAFETY: `handle` is an open mutex handle returned by `CreateMutexW`.
    let wait = unsafe { WaitForSingleObject(handle.raw(), timeout_ms) };
    if matches!(wait, WAIT_OBJECT_0 | WAIT_ABANDONED) {
        Some(MsiExecutionLock(handle))
    } else {
        None
    }
}

pub enum InstanceLock {
    Acquired { _handle: OwnedHandle },
    Running,
    Unavailable,
}

pub fn acquire_instance(mutex_name: &str, window_titles: &[&str]) -> InstanceLock {
    let Some(name) = crate::win32_wide::to_wide_os_nul_checked(OsStr::new(mutex_name)) else {
        return InstanceLock::Unavailable;
    };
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
        // SAFETY: `handle` is a non-null mutex handle returned by `CreateMutexW` above.
        drop(unsafe { OwnedHandle::from_raw(handle) });
        return InstanceLock::Running;
    }
    // SAFETY: `handle` is a non-null mutex handle exclusively owned by this lock guard.
    let _handle = unsafe { OwnedHandle::from_raw(handle) };
    InstanceLock::Acquired { _handle }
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

struct ComApartment {
    initialized: bool,
}

impl ComApartment {
    fn enter() -> Self {
        // SAFETY: standard COM apartment initialization on the calling thread. A changed-mode
        // failure means the host already initialized this thread with another model, so Drop
        // must not unbalance it by calling CoUninitialize.
        let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        Self {
            initialized: hr >= 0,
        }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: paired with the successful CoInitializeEx in enter().
            unsafe { CoUninitialize() };
        }
    }
}

struct ComPtr(*mut std::ffi::c_void);

impl ComPtr {
    unsafe fn vtable_slot<T: Copy>(&self, slot: usize) -> T {
        const { assert!(std::mem::size_of::<T>() == std::mem::size_of::<usize>()) };
        // SAFETY: callers pass only documented method indices for the shell interfaces used
        // here; the object outlives every call made through the returned pointer.
        unsafe {
            let vtbl = *(self.0 as *const *const usize);
            let value = vtbl.add(slot).read();
            std::mem::transmute_copy(&value)
        }
    }
}

impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
                // SAFETY: slot 2 is IUnknown::Release on every COM interface.
                unsafe { self.vtable_slot(2) };
            // SAFETY: slot 2 is IUnknown::Release on every COM interface.
            unsafe { release(self.0) };
            self.0 = std::ptr::null_mut();
        }
    }
}

pub fn browse_for_folder(title: &str) -> Option<PathBuf> {
    // SAFETY: calls standard shell COM dialog APIs on the UI thread; `title` stays alive across
    // `SetTitle`, COM objects are released through ComPtr, and `display` is freed via
    // `CoTaskMemFree`. Vtable slots are the documented IFileOpenDialog/IShellItem positions:
    // Show 3, SetOptions 9, GetOptions 10, SetTitle 17, GetResult 20, GetDisplayName 5.
    unsafe {
        let _apartment = ComApartment::enter();
        let iid = GUID::from_u128(0xd57c7288_d4ad_4768_be02_9d969532d960);
        let mut dialog_raw: *mut std::ffi::c_void = std::ptr::null_mut();
        if CoCreateInstance(
            &FileOpenDialog,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &iid,
            &mut dialog_raw,
        ) < 0
            || dialog_raw.is_null()
        {
            return None;
        }
        let dialog = ComPtr(dialog_raw);
        let mut options: u32 = 0;
        let get_options: unsafe extern "system" fn(*mut std::ffi::c_void, *mut u32) -> i32 =
            dialog.vtable_slot(10);
        if get_options(dialog.0, &mut options) < 0 {
            return None;
        }
        let set_options: unsafe extern "system" fn(*mut std::ffi::c_void, u32) -> i32 =
            dialog.vtable_slot(9);
        if set_options(
            dialog.0,
            options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST,
        ) < 0
        {
            return None;
        }
        let title_wide = crate::win32_wide::to_wide_os_nul_checked(OsStr::new(title))?;
        let set_title: unsafe extern "system" fn(*mut std::ffi::c_void, *const u16) -> i32 =
            dialog.vtable_slot(17);
        if set_title(dialog.0, title_wide.as_ptr()) < 0 {
            return None;
        }
        let show: unsafe extern "system" fn(*mut std::ffi::c_void, HWND) -> i32 =
            dialog.vtable_slot(3);
        if show(dialog.0, GetForegroundWindow()) < 0 {
            return None;
        }
        let mut item_raw: *mut std::ffi::c_void = std::ptr::null_mut();
        let get_result: unsafe extern "system" fn(
            *mut std::ffi::c_void,
            *mut *mut std::ffi::c_void,
        ) -> i32 = dialog.vtable_slot(20);
        if get_result(dialog.0, &mut item_raw) < 0 || item_raw.is_null() {
            return None;
        }
        let item = ComPtr(item_raw);
        let mut display: *mut u16 = std::ptr::null_mut();
        let get_display_name: unsafe extern "system" fn(
            *mut std::ffi::c_void,
            i32,
            *mut *mut u16,
        ) -> i32 = item.vtable_slot(5);
        if get_display_name(item.0, SIGDN_FILESYSPATH, &mut display) < 0 || display.is_null() {
            return None;
        }
        let mut length = 0usize;
        while *display.add(length) != 0 {
            length += 1;
        }
        let path = String::from_utf16(std::slice::from_raw_parts(display, length))
            .ok()
            .map(PathBuf::from);
        CoTaskMemFree(display.cast());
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
    windows_directory().join("explorer.exe")
}

fn windows_directory() -> PathBuf {
    query_utf16_path(|pointer, capacity| {
        // SAFETY: `pointer` is writable for `capacity` UTF-16 code units.
        unsafe { GetWindowsDirectoryW(pointer, capacity) }
    })
    .map(|buffer| PathBuf::from(String::from_utf16_lossy(&buffer)))
    .unwrap_or_else(|_| PathBuf::from(r"C:\Windows"))
}

pub(crate) fn system_directory() -> PathBuf {
    query_utf16_path(|pointer, capacity| {
        // SAFETY: `pointer` is writable for `capacity` UTF-16 code units.
        unsafe { GetSystemDirectoryW(pointer, capacity) }
    })
    .map(|buffer| PathBuf::from(String::from_utf16_lossy(&buffer)))
    .unwrap_or_else(|_| PathBuf::from(r"C:\Windows\System32"))
}

pub fn install_log_path() -> std::io::Result<PathBuf> {
    log_path("log")
}

pub fn uninstall_log_path() -> std::io::Result<PathBuf> {
    log_path("uninstall.log")
}

pub(crate) fn log_path(suffix: &str) -> std::io::Result<PathBuf> {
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
    staging::sweep_stale_entries(dir, |name, age, metadata| {
        !metadata.is_dir() && is_stale_log(name, age)
    });
}

fn is_stale_log(name: &str, age: std::time::Duration) -> bool {
    const A_WEEK: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);
    age >= A_WEEK && name.starts_with("CairnSetup-") && name.ends_with(".log")
}

pub(crate) fn known_folder(folder: &GUID) -> std::io::Result<PathBuf> {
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
            return staging_fallback();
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
            Ok(root)
        }
        Err(error) if cfg!(debug_assertions) => {
            tracing::warn!("installer staging directory is not secure: {error}");
            staging_fallback()
        }
        Err(error) => Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "could not secure the installer staging directory {}: {error}",
                root.display()
            ),
        )),
    }
}

fn staging_fallback() -> std::io::Result<PathBuf> {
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

pub(crate) use crate::fs_cleanup::open_cleanup_handle;
use staging::{
    check_staging_attributes, open_staging_directory, secure_staging_root, sweep_stale_staging,
};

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
    for store in ["Roaming", "Local"] {
        push_unique_pair(
            dirs,
            profile.to_path_buf(),
            app_data.join(store).join(PRODUCT_DIR_NAME),
        );
        push_unique_pair(
            dirs,
            profile.to_path_buf(),
            app_data.join(store).join(APP_ID),
        );
    }
}

fn maintenance_data_dirs(profiles: &[(String, PathBuf)]) -> Vec<PathBuf> {
    profiles
        .iter()
        .flat_map(|(_, profile)| {
            ["Roaming", "Local"].map(|store| profile.join("AppData").join(store).join(SETUP_APP_ID))
        })
        .collect()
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
        const MAX_ATTEMPTS: u32 = 6;
        for attempt in 0..MAX_ATTEMPTS {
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
                    if attempt + 1 < MAX_ATTEMPTS {
                        std::thread::sleep(std::time::Duration::from_millis(
                            200 * (u64::from(attempt) + 1),
                        ));
                    }
                }
            }
        }
        if let Some(error) = last_error {
            failures.push(format!("{}: {error}", dir.display()));
        }
    }
    let mut held = Vec::new();
    for dir in maintenance_data_dirs(&profiles) {
        match crate::fs_cleanup::remove_tree_leftovers(&dir) {
            Ok(leftovers) => held.extend(leftovers),
            Err(error) => failures.push(format!("{}: {error}", dir.display())),
        }
    }
    if let Err(error) = crate::deferred_removal::remove_after_exit(&held) {
        failures.push(format!("maintenance data: {error}"));
    }
    failures.extend(crate::registry::remove_autostart_values_for(&profiles));
    failures
}

pub fn remove_retired_data() -> Vec<String> {
    let profiles = match user_profiles() {
        Ok(profiles) => profiles,
        Err(error) => return vec![format!("user profile enumeration: {error}")],
    };
    remove_retired_data_of(&profiles)
}

fn remove_retired_data_of(profiles: &[(String, PathBuf)]) -> Vec<String> {
    let mut failures = Vec::new();
    for (_, profile) in profiles {
        let app_data = profile.join("AppData");
        let roaming = app_data.join("Roaming").join(PRODUCT_DIR_NAME);
        let local = app_data.join("Local").join(PRODUCT_DIR_NAME);
        for path in [roaming.join("settings.toml"), local.join("logs")] {
            if let Err(error) = remove_dir_tree_safe(profile, &path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                failures.push(format!("{}: {error}", path.display()));
            }
        }
        let _ = std::fs::remove_dir(&roaming);
    }
    failures
}

pub fn remove_orphan_registration(install_dir: &Path) -> Result<Vec<String>, String> {
    crate::registry::remove_hklm_key_tree(crate::ARP_REGISTRY_KEY)
        .map_err(|error| format!("Apps & features entry: {error}"))?;

    let mut warnings = Vec::new();
    if let Err(error) = crate::registry::remove_hklm_key_tree(crate::PRODUCT_REGISTRY_KEY) {
        warnings.push(format!("Cairn registry key: {error}"));
    }
    if let Err(error) = crate::registry::remove_machine_path_entry(install_dir) {
        warnings.push(format!("machine PATH: {error}"));
    }
    if let Err(error) = crate::service::remove_service(SERVICE_NAME) {
        warnings.push(format!("service: {error}"));
    }
    warnings.extend(remove_orphan_shortcuts());
    warnings.extend(remove_product_data());
    match crate::deferred_removal::remove_install_dir(install_dir) {
        Ok(deferred) => warnings.extend(deferred.residual_warning()),
        Err(error) => warnings.push(format!("install folder: {error}")),
    }
    Ok(warnings)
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
            && let Err(error) = remove_dir_tree_safe(&base, &dir)
        {
            failures.push(format!("start menu: {error}"));
        }
    }
    if let Ok(desktop) = public_desktop_root() {
        let shortcut = desktop.join("Cairn.lnk");
        if shortcut.is_file()
            && let Err(error) = remove_dir_tree_safe(&desktop, &shortcut)
        {
            failures.push(format!("desktop shortcut: {error}"));
        }
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::staging::{check_staging_attributes, is_stale_staging_entry, secure_staging_root};
    use super::{
        explorer_executable, is_stale_log, maintenance_data_dirs, push_user_data_dirs,
        remove_retired_data_of,
    };
    use crate::identity::{APP_ID, PRODUCT_DIR_NAME, SETUP_APP_ID};
    use std::path::{Path, PathBuf};
    use std::time::Duration;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    };

    fn app_data(profile: &Path, store: &str) -> PathBuf {
        profile.join("AppData").join(store)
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
        let expected = [
            app_data(profile, "Roaming").join(PRODUCT_DIR_NAME),
            app_data(profile, "Roaming").join(APP_ID),
            app_data(profile, "Local").join(PRODUCT_DIR_NAME),
            app_data(profile, "Local").join(APP_ID),
        ]
        .map(|target| (profile.to_path_buf(), target));
        assert_eq!(dirs, expected);
    }

    #[test]
    fn the_maintenance_window_data_is_listed_for_every_profile() {
        let alice = Path::new(r"C:\Users\Alice");
        let bob = Path::new(r"C:\Users\Bob");
        let profiles = [
            ("Alice".to_string(), alice.to_path_buf()),
            ("Bob".to_string(), bob.to_path_buf()),
        ];
        let expected = [alice, bob]
            .into_iter()
            .flat_map(|profile| {
                [
                    app_data(profile, "Roaming").join(SETUP_APP_ID),
                    app_data(profile, "Local").join(SETUP_APP_ID),
                ]
            })
            .collect::<Vec<_>>();
        assert_eq!(maintenance_data_dirs(&profiles), expected);
    }

    #[test]
    fn retired_data_goes_and_the_updater_downloads_stay() {
        let temp = tempfile::tempdir().expect("temp dir");
        let profile = temp.path().join("Alice");
        let settings = app_data(&profile, "Roaming")
            .join(PRODUCT_DIR_NAME)
            .join("settings.toml");
        let logs = app_data(&profile, "Local")
            .join(PRODUCT_DIR_NAME)
            .join("logs");
        let updater_file = app_data(&profile, "Local")
            .join(PRODUCT_DIR_NAME)
            .join("updates")
            .join("CairnSetup.exe");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::create_dir_all(updater_file.parent().unwrap()).unwrap();
        std::fs::write(&settings, b"theme = \"dark\"").unwrap();
        std::fs::write(logs.join("app.log"), b"line").unwrap();
        std::fs::write(&updater_file, b"MZ").unwrap();

        let failures = remove_retired_data_of(&[("Alice".to_string(), profile)]);

        assert_eq!(failures, Vec::<String>::new());
        assert!(
            !settings.exists(),
            "the preferences of the replaced version go"
        );
        assert!(!logs.exists(), "the logs of the replaced version go");
        assert!(
            !settings.parent().unwrap().exists(),
            "a preferences folder left empty goes with them"
        );
        assert!(
            updater_file.is_file(),
            "the updater still reads its downloads"
        );
    }

    #[test]
    fn preferences_the_replaced_version_still_holds_are_reported() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let temp = tempfile::tempdir().expect("temp dir");
        let profile = temp.path().join("Alice");
        let settings = app_data(&profile, "Roaming")
            .join(PRODUCT_DIR_NAME)
            .join("settings.toml");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, b"theme = \"dark\"").unwrap();
        let _held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&settings)
            .unwrap();

        let failures = remove_retired_data_of(&[("Alice".to_string(), profile)]);

        assert_eq!(failures.len(), 1, "{failures:?}");
        assert!(
            failures[0].starts_with(&format!("{}:", settings.display())),
            "{}",
            failures[0]
        );
        assert!(settings.is_file(), "a file in use is never forced");
        assert!(settings.parent().unwrap().is_dir());
    }

    #[test]
    fn opening_a_missing_cleanup_path_fails_instead_of_wrapping_invalid_handle() {
        let missing = Path::new(r"C:\CairnSetupMissingDir\missing.bin");
        match super::open_cleanup_handle(missing) {
            Ok(_) => panic!("opening a missing path must fail"),
            Err(err) => assert!(matches!(err.kind(), std::io::ErrorKind::NotFound)),
        }
        match super::staging::open_staging_directory(missing, false) {
            Ok(_) => panic!("opening a missing staging directory must fail"),
            Err(err) => assert!(matches!(err.kind(), std::io::ErrorKind::NotFound)),
        }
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

        let wide_root = crate::win32_wide::to_wide_os_nul_checked(root.as_os_str())
            .expect("temporary path contains no NUL");
        // SAFETY: `wide_root` is NUL-terminated and the query buffer is writable.
        let short_units = super::query_utf16_path(|pointer, capacity| unsafe {
            GetShortPathNameW(wide_root.as_ptr(), pointer, capacity)
        })
        .expect("GetShortPathNameW failed");
        let short_root =
            PathBuf::from(String::from_utf16(&short_units).expect("short path is valid UTF-16"));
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

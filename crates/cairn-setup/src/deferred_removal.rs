// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Removing what the uninstaller still holds while it runs, after it exits.
//!
//! The uninstaller cannot delete its own image or the log it is still writing, and cannot wait
//! for its own exit, so those paths are removed in two steps: everything that can be deleted now
//! is deleted and verified now, and one hidden worker retries the rest after this process exits.
//!
//! ## Design notes
//! - `remove_install_dir` returns `DeferredCleanup`: `residual_files` lists product files that survived the synchronous pass and are not this process's own image, `folder_remaining` records a folder that non-product content keeps alive, and `result_path` is where the worker records its final outcome.
//! - `remove_after_exit` hands the worker the entries a removal pass reported as still held; that pass has already removed every other entry and every reparse point it found.
//! - The pending manifest is written to `result_path` before the worker starts, so an interrupted worker still leaves the residual state on disk.
//! - The worker records `complete` or `pending=<paths>`; a deletion it cannot perform is never reported as complete.
//! - The worker removes only the exact paths it is given, each folder last and only when empty, because they lie in directories a standard user can change.
//! - Paths reach the worker as lines of one environment value: no path separator can be mistaken for part of a name, and non-ASCII names keep their characters.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::PRODUCT_FILES;
use crate::platform::open_cleanup_handle;
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct DeferredCleanup {
    pub residual_files: Vec<String>,
    pub folder_remaining: bool,
    pub result_path: Option<PathBuf>,
}

impl DeferredCleanup {
    pub fn residual_warning(&self) -> Option<String> {
        if self.residual_files.is_empty() && !self.folder_remaining {
            return None;
        }
        let status = self.result_path.as_ref().map_or_else(
            || "no status file".to_string(),
            |path| format!("status: {}", path.display()),
        );
        if self.residual_files.is_empty() {
            return Some(format!("install folder: the folder remains; {status}"));
        }
        Some(format!(
            "install folder: {} product files remain ({}); {status}",
            self.residual_files.len(),
            self.residual_files.join(", ")
        ))
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct FolderRemoval {
    files: Vec<String>,
    folder_remaining: bool,
}

impl FolderRemoval {
    fn nothing_remains(&self) -> bool {
        self.files.is_empty() && !self.folder_remaining
    }

    fn describe(&self) -> String {
        if self.files.is_empty() {
            "the install folder remains".to_string()
        } else {
            format!("{} product files remain", self.files.len())
        }
    }
}

const CLEANUP_SCRIPT: &str = "\
$ErrorActionPreference = 'Stop'; \
$result = $env:CAIRN_CLEANUP_RESULT; \
$p = [int]$env:CAIRN_CLEANUP_PID; \
if ($p -gt 0) { \
    $proc = $null; \
    try { $proc = [System.Diagnostics.Process]::GetProcessById($p) } catch [System.ArgumentException] { } catch { exit 2 }; \
    if ($null -ne $proc -and -not $proc.HasExited) { \
        $path = $null; \
        try { $path = $proc.Path } catch { if (-not $proc.HasExited) { exit 2 } }; \
        if (-not $proc.HasExited) { \
            if ($path -ine $env:CAIRN_CLEANUP_EXE) { exit 2 }; \
            $proc.WaitForExit() \
        } \
    } \
}; \
$paths = @($env:CAIRN_CLEANUP_PATHS -split \"`n\" | Where-Object { $_ }); \
$remaining = @(); \
for ($i = 0; $i -lt 20; $i++) { \
    $remaining = @(); \
    foreach ($t in $paths) { \
        try { \
            if ([System.IO.File]::Exists($t)) { \
                Remove-Item -LiteralPath $t -Force -ErrorAction Stop \
            } elseif ([System.IO.Directory]::Exists($t)) { \
                [System.IO.Directory]::Delete($t, $false) \
            } \
        } catch { }; \
        if ([System.IO.File]::Exists($t) -or [System.IO.Directory]::Exists($t)) { $remaining += $t } \
    }; \
    if ($remaining.Count -eq 0) { break }; \
    Start-Sleep -Milliseconds 250 \
}; \
$outcome = 'complete'; \
if ($remaining.Count -gt 0) { \
    $outcome = 'pending=' + ($remaining -join ';') \
}; \
[System.IO.File]::WriteAllText($result, $outcome)";

fn remove_verified_file(path: &Path) -> std::io::Result<()> {
    let handle = open_cleanup_handle(path)?;
    let attributes = handle.verify(path)?;
    if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{} is a directory, not a product file", path.display()),
        ));
    }
    handle.delete(false)
}

fn remove_install_folder_now(install_dir: &Path) -> FolderRemoval {
    let mut files = Vec::new();
    for name in PRODUCT_FILES {
        let path = install_dir.join(name);
        if !path.is_file() {
            continue;
        }
        match remove_verified_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => files.push(name.to_string()),
        }
    }
    let folder_remaining = if files.is_empty() {
        match std::fs::remove_dir(install_dir) {
            Ok(()) => false,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(_) => true,
        }
    } else {
        false
    };
    FolderRemoval {
        files,
        folder_remaining,
    }
}

fn cleanup_residuals(remaining: &[String], own_image: Option<&str>) -> Vec<String> {
    remaining
        .iter()
        .filter(|name| !own_image.is_some_and(|own| name.eq_ignore_ascii_case(own)))
        .cloned()
        .collect()
}

fn own_image_name() -> Option<String> {
    std::env::current_exe().ok().and_then(|exe| {
        exe.file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
    })
}

fn line_separated(paths: &[PathBuf]) -> std::ffi::OsString {
    let mut list = std::ffi::OsString::new();
    for (index, path) in paths.iter().enumerate() {
        if index > 0 {
            list.push("\n");
        }
        list.push(path);
    }
    list
}

fn cleanup_command(
    paths: &[PathBuf],
    waiting_pid: u32,
    waiting_exe: &Path,
    result_path: &Path,
) -> Command {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    let mut command = Command::new(
        crate::platform::system_directory().join(r"WindowsPowerShell\v1.0\powershell.exe"),
    );
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            CLEANUP_SCRIPT,
        ])
        .env("CAIRN_CLEANUP_PATHS", line_separated(paths))
        .env("CAIRN_CLEANUP_PID", waiting_pid.to_string())
        .env("CAIRN_CLEANUP_EXE", waiting_exe)
        .env("CAIRN_CLEANUP_RESULT", result_path)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(crate::platform::CREATE_NO_WINDOW);
    command
}

fn start_worker(paths: &[PathBuf], record: &str) -> Result<PathBuf, String> {
    let own_exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let result_path = crate::platform::log_path(record).map_err(|error| error.to_string())?;
    let manifest = paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(";");
    if let Err(error) = std::fs::write(&result_path, format!("pending={manifest}\n")) {
        return Err(format!("the cleanup record could not be written: {error}"));
    }
    cleanup_command(paths, std::process::id(), &own_exe, &result_path)
        .spawn()
        .map_err(|error| format!("the deferred cleanup could not start: {error}"))?;
    Ok(result_path)
}

pub fn remove_install_dir(install_dir: &Path) -> Result<DeferredCleanup, String> {
    let install_dir = crate::model::validate_install_path(&install_dir.to_string_lossy())
        .map_err(|_| "install folder is outside the administrator-owned root".to_string())?;
    let removal = remove_install_folder_now(&install_dir);
    if removal.nothing_remains() {
        return Ok(DeferredCleanup::default());
    }
    let mut paths: Vec<PathBuf> = removal
        .files
        .iter()
        .map(|name| install_dir.join(name))
        .collect();
    paths.push(install_dir);
    let result_path = start_worker(&paths, "cleanup.log")
        .map_err(|error| format!("{}; {error}", removal.describe()))?;

    Ok(DeferredCleanup {
        residual_files: cleanup_residuals(&removal.files, own_image_name().as_deref()),
        folder_remaining: removal.folder_remaining,
        result_path: Some(result_path),
    })
}

pub fn remove_after_exit(paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    start_worker(paths, "data.cleanup.log").map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::cleanup_residuals;
    use crate::fs_cleanup::remove_tree_leftovers;
    use std::path::{Path, PathBuf};

    fn share_delete_file(path: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;

        std::fs::OpenOptions::new()
            .append(true)
            .share_mode(
                windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ
                    | windows_sys::Win32::Storage::FileSystem::FILE_SHARE_WRITE
                    | windows_sys::Win32::Storage::FileSystem::FILE_SHARE_DELETE,
            )
            .open(path)
            .expect("hold the file the way a running logger does")
    }

    fn worker_outcome(paths: &[PathBuf], result: &Path) -> String {
        let status = super::cleanup_command(paths, 0, Path::new("CairnSetup.exe"), result)
            .status()
            .expect("run the cleanup worker");
        assert!(status.success(), "worker exited with {status}");
        std::fs::read_to_string(result).expect("worker status")
    }

    fn host_data_tree(root: &Path) -> PathBuf {
        let data = root.join("io.github.zyyyyynnn.cairn.setup");
        std::fs::create_dir_all(data.join("logs")).expect("data dir");
        std::fs::write(data.join("storage.json"), b"{}").expect("stored preferences");
        std::fs::write(data.join("logs").join("app.log"), b"line").expect("open log");
        data
    }

    #[test]
    fn the_running_installer_is_not_a_cleanup_residual() {
        let remaining = vec!["Cairn.exe".to_string(), "CairnUninstall.exe".to_string()];
        assert_eq!(
            cleanup_residuals(&remaining, Some("cairnuninstall.exe")),
            vec!["Cairn.exe".to_string()]
        );
        assert_eq!(
            cleanup_residuals(
                &["CairnUninstall.exe".to_string()],
                Some("CairnUninstall.exe")
            ),
            Vec::<String>::new()
        );
        assert_eq!(
            cleanup_residuals(&["Cairn.exe".to_string()], None),
            vec!["Cairn.exe".to_string()]
        );
    }

    fn lock_file(path: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
            .expect("lock the product file against deletion")
    }

    #[test]
    fn the_synchronous_pass_removes_free_files_and_keeps_the_locked_one() {
        let temp = tempfile::tempdir().expect("temp dir");
        let install = temp.path().join("Cairn");
        std::fs::create_dir_all(&install).expect("install dir");
        let locked_path = install.join("Cairn.exe");
        std::fs::write(&locked_path, b"MZ locked").expect("locked product file");
        std::fs::write(install.join("CairnCli.exe"), b"MZ free").expect("free product file");
        let _lock = lock_file(&locked_path);

        let remaining = super::remove_install_folder_now(&install);
        assert_eq!(remaining.files, vec!["Cairn.exe".to_string()]);
        assert!(!remaining.folder_remaining);
        assert!(locked_path.is_file(), "the locked file must survive");
        assert!(
            !install.join("CairnCli.exe").exists(),
            "an unlocked product file is removed immediately"
        );
        assert!(install.is_dir(), "the folder stays while a file remains");
    }

    #[test]
    fn the_deferred_worker_records_complete_when_nothing_is_locked() {
        let temp = tempfile::tempdir().expect("temp dir");
        let install = temp.path().join("Cairn");
        std::fs::create_dir_all(&install).expect("install dir");
        std::fs::write(install.join("Cairn.exe"), b"MZ").expect("product file");
        std::fs::write(install.join("CairnCli.exe"), b"MZ").expect("product file");
        let result = temp.path().join("cleanup-status.log");
        let paths = vec![
            install.join("Cairn.exe"),
            install.join("CairnCli.exe"),
            install.clone(),
        ];

        assert_eq!(worker_outcome(&paths, &result), "complete");
        assert!(!install.exists(), "the empty install folder is removed");
    }

    #[test]
    fn the_deferred_worker_records_pending_when_a_file_stays_locked() {
        let temp = tempfile::tempdir().expect("temp dir");
        let install = temp.path().join("Cairn");
        std::fs::create_dir_all(&install).expect("install dir");
        let locked_path = install.join("Cairn.exe");
        std::fs::write(&locked_path, b"MZ").expect("product file");
        let _lock = lock_file(&locked_path);
        let result = temp.path().join("cleanup-status.log");
        let paths = vec![locked_path.clone(), install.clone()];

        let outcome = worker_outcome(&paths, &result);
        assert_eq!(
            outcome,
            format!("pending={};{}", locked_path.display(), install.display())
        );
        assert!(locked_path.is_file());
        assert!(install.is_dir(), "a folder holding a file is never forced");
    }

    #[test]
    fn the_deferred_worker_continues_after_the_installer_exited() {
        let temp = tempfile::tempdir().expect("temp dir");
        let install = temp.path().join("Cairn");
        std::fs::create_dir_all(&install).expect("install dir");
        std::fs::write(install.join("Cairn.exe"), b"MZ").expect("product file");
        let result = temp.path().join("cleanup-status.log");
        let paths = vec![install.join("Cairn.exe"), install.clone()];

        let status = super::cleanup_command(&paths, 999_999, Path::new("CairnSetup.exe"), &result)
            .status()
            .expect("run the cleanup worker");

        assert!(status.success(), "worker exited with {status}");
        assert_eq!(
            std::fs::read_to_string(&result).expect("worker status"),
            "complete",
            "an already-exited installer must not block deletion"
        );
        assert!(!install.exists(), "the install folder is removed");
    }

    #[test]
    fn a_tree_this_process_still_writes_to_is_emptied_now_and_removed_after_exit() {
        let temp = tempfile::tempdir().expect("temp dir");
        let data = host_data_tree(temp.path());
        let log = data.join("logs").join("app.log");
        let _open_log = share_delete_file(&log);

        let held = remove_tree_leftovers(&data).expect("empty the data tree");
        assert_eq!(
            held,
            [log.clone(), data.join("logs"), data.clone(),],
            "the open log, and only the folders holding it, is left for the worker"
        );
        assert!(
            !data.join("storage.json").exists(),
            "everything this process does not hold is removed now"
        );
        drop(_open_log);
        assert!(!log.exists(), "the released log disappears on its own");
        let result = temp.path().join("data-cleanup-status.log");

        assert_eq!(worker_outcome(&held, &result), "complete");
        assert!(
            !data.exists(),
            "the data directory is gone once this process released it"
        );
    }

    #[test]
    fn a_file_no_other_process_may_delete_is_left_with_its_folders() {
        let temp = tempfile::tempdir().expect("temp dir");
        let data = host_data_tree(temp.path());
        let log = data.join("logs").join("app.log");
        let _lock = lock_file(&log);

        let held = remove_tree_leftovers(&data).expect("empty the data tree");
        assert_eq!(
            held,
            [log.clone(), data.join("logs"), data.clone()],
            "an entry that cannot even be opened for deletion is not an error"
        );
        assert!(log.is_file());
    }

    #[test]
    fn the_worker_removes_a_swapped_folder_as_a_link_and_never_its_target() {
        let temp = tempfile::tempdir().expect("temp dir");
        let data = host_data_tree(temp.path());
        let outside = temp.path().join("Outside");
        std::fs::create_dir_all(&outside).expect("outside dir");
        std::fs::write(outside.join("keep.txt"), b"kept").expect("outside file");
        remove_tree_leftovers(&data).expect("empty the data tree");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&data)
            .arg(&outside)
            .status()
            .expect("mklink /J");
        assert!(status.success(), "mklink failed: {status}");
        let result = temp.path().join("data-cleanup-status.log");

        assert_eq!(
            worker_outcome(std::slice::from_ref(&data), &result),
            "complete"
        );
        assert!(!data.exists(), "the link is removed");
        assert!(
            outside.join("keep.txt").is_file(),
            "the target is untouched"
        );
    }

    #[test]
    fn a_tree_with_nothing_held_needs_no_worker() {
        let temp = tempfile::tempdir().expect("temp dir");
        let data = host_data_tree(temp.path());

        assert_eq!(
            remove_tree_leftovers(&data).expect("empty the data tree"),
            Vec::<PathBuf>::new()
        );
        assert!(!data.exists());
    }

    #[test]
    fn a_non_product_leftover_keeps_the_install_folder_reported() {
        let temp = tempfile::tempdir().expect("temp dir");
        let install = temp.path().join("Cairn");
        std::fs::create_dir_all(&install).expect("install dir");
        std::fs::write(install.join("leftover.tmp"), b"stray").expect("stray file");

        let remaining = super::remove_install_folder_now(&install);
        assert!(remaining.files.is_empty());
        assert!(remaining.folder_remaining);
        assert!(install.is_dir());

        let warning = super::DeferredCleanup {
            residual_files: remaining.files,
            folder_remaining: remaining.folder_remaining,
            result_path: None,
        }
        .residual_warning()
        .expect("a surviving folder is a residual");
        assert!(warning.contains("the folder remains"), "{warning}");
        assert!(!warning.contains('<'), "no file-name sentinel: {warning}");
    }

    #[test]
    fn a_clean_synchronous_pass_reports_no_residual() {
        assert_eq!(super::DeferredCleanup::default().residual_warning(), None);
        let warning = super::DeferredCleanup {
            residual_files: vec!["Cairn.exe".to_string()],
            folder_remaining: false,
            result_path: None,
        }
        .residual_warning()
        .expect("a surviving product file is a residual");
        assert!(
            warning.contains("1 product files remain (Cairn.exe)"),
            "{warning}"
        );
    }
}

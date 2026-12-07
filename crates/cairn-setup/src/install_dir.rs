// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Removing the install folder after this process exits.
//!
//! The uninstaller cannot delete its own image and cannot wait for its own exit, so the folder is
//! removed in two steps: everything that can be deleted now is deleted and verified now, and one
//! hidden worker retries the rest after this process exits.
//!
//! ## Design notes
//! - `spawn_install_dir_cleanup` returns `DeferredCleanup`: `residual_files` lists product files that survived the synchronous pass and are not this process's own image, `folder_remaining` records a folder that non-product content keeps alive, and `result_path` is where the worker records its final outcome.
//! - The pending manifest is written to `result_path` before the worker starts, so an interrupted worker still leaves the residual state on disk.
//! - The worker records `complete` or `pending=<names>`; a deletion it cannot perform is never reported as complete.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::PRODUCT_FILES;
use crate::platform::{log_directory, open_cleanup_handle};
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
$d = $env:CAIRN_CLEANUP_DIR; \
$fs = @($env:CAIRN_CLEANUP_FILES -split ';' | Where-Object { $_ }); \
$remaining = @(); \
for ($i = 0; $i -lt 20; $i++) { \
    $remaining = @(); \
    foreach ($f in $fs) { \
        $t = Join-Path $d $f; \
        if ([System.IO.File]::Exists($t)) { \
            try { Remove-Item -LiteralPath $t -Force -ErrorAction Stop } catch { }; \
            if ([System.IO.File]::Exists($t)) { $remaining += $f } \
        } \
    }; \
    if ($remaining.Count -eq 0) { break }; \
    Start-Sleep -Milliseconds 250 \
}; \
$outcome = 'complete'; \
if ($remaining.Count -gt 0) { \
    $outcome = 'pending=' + ($remaining -join ';') \
} elseif ([System.IO.Directory]::Exists($d)) { \
    try { [System.IO.Directory]::Delete($d, $false) } catch { $outcome = 'pending=<install folder>' } \
}; \
[System.IO.File]::WriteAllText($result, $outcome)";

fn system32(program: &str) -> PathBuf {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0u16; 260];
    // SAFETY: `buffer` is a writable stack array of MAX_PATH UTF-16 code units and its length is
    // passed as the capacity.
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    let directory = if length > 0 && length < buffer.len() {
        PathBuf::from(String::from_utf16_lossy(&buffer[..length]))
    } else {
        PathBuf::from(r"C:\Windows\System32")
    };
    directory.join(program)
}

fn cleanup_result_path() -> std::io::Result<PathBuf> {
    let dir = log_directory()?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    Ok(dir.join(format!(
        "CairnSetup-{stamp}-{}.cleanup.log",
        std::process::id()
    )))
}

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

fn cleanup_command(
    install_dir: &Path,
    waiting_pid: u32,
    waiting_exe: &Path,
    files: &[String],
    result_path: &Path,
) -> Command {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let mut command = Command::new(system32(r"WindowsPowerShell\v1.0\powershell.exe"));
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
        .env("CAIRN_CLEANUP_DIR", install_dir)
        .env("CAIRN_CLEANUP_PID", waiting_pid.to_string())
        .env("CAIRN_CLEANUP_EXE", waiting_exe)
        .env("CAIRN_CLEANUP_FILES", files.join(";"))
        .env("CAIRN_CLEANUP_RESULT", result_path)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    command
}

pub fn spawn_install_dir_cleanup(install_dir: &Path) -> Result<DeferredCleanup, String> {
    let install_dir = crate::model::validate_install_path(&install_dir.to_string_lossy())
        .map_err(|_| "install folder is outside the administrator-owned root".to_string())?;
    let own_exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let own_name = own_exe
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string);

    let removal = remove_install_folder_now(&install_dir);
    if removal.nothing_remains() {
        return Ok(DeferredCleanup::default());
    }

    let result_path = cleanup_result_path().map_err(|error| error.to_string())?;
    let manifest = format!("pending={}\n", removal.files.join(";"));
    if let Err(error) = std::fs::write(&result_path, manifest) {
        return Err(format!(
            "{} and the cleanup record could not be written: {error}",
            removal.describe()
        ));
    }
    cleanup_command(
        &install_dir,
        std::process::id(),
        &own_exe,
        &removal.files,
        &result_path,
    )
    .spawn()
    .map_err(|error| {
        format!(
            "{} and the deferred cleanup could not start: {error}",
            removal.describe()
        )
    })?;

    Ok(DeferredCleanup {
        residual_files: cleanup_residuals(&removal.files, own_name.as_deref()),
        folder_remaining: removal.folder_remaining,
        result_path: Some(result_path),
    })
}

#[cfg(test)]
mod tests {
    use super::cleanup_residuals;
    use std::path::Path;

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
        let files = vec!["Cairn.exe".to_string(), "CairnCli.exe".to_string()];

        let status =
            super::cleanup_command(&install, 0, Path::new("CairnSetup.exe"), &files, &result)
                .status()
                .expect("run the cleanup worker");

        assert!(status.success(), "worker exited with {status}");
        assert_eq!(
            std::fs::read_to_string(&result).expect("worker status"),
            "complete"
        );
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
        let files = vec!["Cairn.exe".to_string()];

        let status =
            super::cleanup_command(&install, 0, Path::new("CairnSetup.exe"), &files, &result)
                .status()
                .expect("run the cleanup worker");

        assert!(status.success(), "worker exited with {status}");
        assert_eq!(
            std::fs::read_to_string(&result).expect("worker status"),
            "pending=Cairn.exe"
        );
        assert!(locked_path.is_file());
    }

    #[test]
    fn the_deferred_worker_continues_after_the_installer_exited() {
        let temp = tempfile::tempdir().expect("temp dir");
        let install = temp.path().join("Cairn");
        std::fs::create_dir_all(&install).expect("install dir");
        std::fs::write(install.join("Cairn.exe"), b"MZ").expect("product file");
        let result = temp.path().join("cleanup-status.log");
        let files = vec!["Cairn.exe".to_string()];

        let status = super::cleanup_command(
            &install,
            999_999,
            Path::new("CairnSetup.exe"),
            &files,
            &result,
        )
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

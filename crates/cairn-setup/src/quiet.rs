// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! The `--quiet` path used by unattended installers. It shares the same extraction,
//! legacy removal, MSI transaction, and cleanup as the window; only the presentation is absent.
//!
//! Data removal runs only when discovery reports the product as absent. An unavailable MSI
//! database fails setup and uninstall instead of being treated as an absent installation.

use std::path::PathBuf;

use crate::install_dir;
use crate::installation;
use crate::installed;
use crate::model::{Launch, default_install_dir, validate_install_path};
use crate::msi::{self, InstallRequest, MsiFailure, MsiSuccess};
use crate::payload;
use crate::platform;

const EXIT_OK: i32 = 0;
const EXIT_ERROR: i32 = 1;
const EXIT_REBOOT: i32 = 3010;

fn record_enumeration_failure(code: u32) {
    let _ = installation::record_failure(
        Launch::Uninstall,
        format!("MSI product enumeration failed: {code}\nCairn product data was not removed.\n"),
    );
}

fn record_setup_enumeration_failure(code: u32) {
    let _ = installation::record_failure(
        Launch::Setup,
        installation::enumeration_failure_detail(code, Launch::Setup),
    );
}

pub fn quiet_setup(restart_app: bool, expected_sha256: Option<String>) -> i32 {
    quiet_setup_with_discovery(
        restart_app,
        expected_sha256,
        installed::installed_product,
        installed::legacy_burn_uninstallers,
        msi_for_this_build,
    )
}

fn quiet_setup_with_discovery(
    restart_app: bool,
    expected_sha256: Option<String>,
    discover_installed: impl FnOnce() -> installed::InstalledProductState,
    discover_legacy: impl FnOnce() -> Result<Vec<crate::msi::LegacyUninstall>, u32>,
    msi_for_build: impl FnOnce(Option<&str>) -> Result<(PathBuf, PathBuf), payload::PayloadError>,
) -> i32 {
    let installed = match discover_installed().require_available() {
        Ok(product) => product,
        Err(code) => {
            record_setup_enumeration_failure(code);
            return EXIT_ERROR;
        }
    };
    let legacy = match discover_legacy() {
        Ok(legacy) => legacy,
        Err(code) => {
            record_setup_enumeration_failure(code);
            return EXIT_ERROR;
        }
    };

    let Ok((msi, payload_dir)) = msi_for_build(expected_sha256.as_deref()) else {
        return EXIT_ERROR;
    };
    let package_code = msi::package_product_code(&msi);

    if let Some(product) = &installed
        && legacy.is_empty()
        && (product.is_same_build(package_code.as_deref()) || product.is_newer_than_package())
    {
        let _ = std::fs::remove_dir_all(&payload_dir);
        if restart_app {
            relaunch(&product.install_dir);
        }
        return EXIT_OK;
    }

    let install_dir = installed
        .as_ref()
        .map(|product| product.install_dir.clone())
        .filter(|path| validate_install_path(&path.to_string_lossy()).is_ok())
        .unwrap_or_else(default_install_dir);
    let app_dir = install_dir.clone();
    let Ok(log) = platform::install_log_path() else {
        let _ = std::fs::remove_dir_all(&payload_dir);
        return EXIT_ERROR;
    };

    let request = InstallRequest {
        msi,
        install_dir,
        log: log.clone(),
        legacy,
    };
    let result = msi::install_blocking(&request);
    let _ = std::fs::remove_dir_all(&payload_dir);
    let code = exit_code(result.as_ref().err(), result.as_ref().ok(), false);
    if restart_app {
        relaunch(&app_dir);
    }
    code
}

fn relaunch(app_dir: &std::path::Path) {
    let exe = app_dir.join("Cairn.exe");
    if exe.is_file() {
        let _ = platform::launch_installed_app(&exe);
    }
}

pub fn quiet_uninstall() -> i32 {
    quiet_uninstall_with_discovery(installed::installed_product, platform::remove_product_data)
}

fn quiet_uninstall_with_discovery(
    discover_installed: impl FnOnce() -> installed::InstalledProductState,
    remove_product_data: impl FnOnce() -> Vec<String>,
) -> i32 {
    let product = match discover_installed().require_available() {
        Ok(Some(product)) => product,
        Ok(None) => {
            let failures = remove_product_data();
            if failures.is_empty() {
                return EXIT_OK;
            }
            if let Ok(log) = platform::uninstall_log_path() {
                msi::append_cleanup_failures(&log, &failures);
            }
            return EXIT_ERROR;
        }
        Err(code) => {
            record_enumeration_failure(code);
            return EXIT_ERROR;
        }
    };

    let Ok(log) = platform::uninstall_log_path() else {
        return EXIT_ERROR;
    };
    let Ok(product_codes) = installed::find_product_codes_checked() else {
        return EXIT_ERROR;
    };
    if product_codes.is_empty() {
        return finish_with_cleanup(&product.install_dir, &[], &log);
    }

    let result = msi::uninstall_blocking(&product_codes, &log);
    if let Err(failure) = &result
        && failure.kind == msi::FailureKind::NotInstalled
    {
        return finish_with_cleanup(&product.install_dir, &product_codes, &log);
    }
    let cleanup_failed = if result.is_ok() {
        let mut failures = platform::remove_product_data();
        match install_dir::spawn_install_dir_cleanup(&product.install_dir) {
            Ok(deferred) => failures.extend(deferred.residual_warning()),
            Err(error) => failures.push(format!("install folder: {error}")),
        }
        if !failures.is_empty() {
            msi::append_cleanup_failures(&log, &failures);
        }
        !failures.is_empty()
    } else {
        false
    };
    exit_code(result.as_ref().err(), result.as_ref().ok(), cleanup_failed)
}

fn finish_with_cleanup(
    install_dir: &std::path::Path,
    expected: &[String],
    log: &std::path::Path,
) -> i32 {
    let cleaned = (|| {
        let _lock = platform::acquire_msi_execution(30_000)
            .ok_or_else(|| "another Windows Installer operation is running".to_string())?;
        let current = installed::find_product_codes_checked()
            .map_err(|error| format!("MSI product enumeration failed: {error}"))?;
        if !installed::all_products_are_expected(&current, expected) {
            return Err("Cairn was installed while the uninstaller was running.".to_string());
        }
        platform::remove_orphan_registration(install_dir)
    })();
    match cleaned {
        Ok(warnings) => {
            if warnings.is_empty() {
                EXIT_OK
            } else {
                msi::append_cleanup_failures(log, &warnings);
                EXIT_ERROR
            }
        }
        Err(critical) => {
            msi::append_cleanup_failures(log, &[critical]);
            EXIT_ERROR
        }
    }
}

pub(crate) fn msi_for_this_build(
    expected_sha256: Option<&str>,
) -> Result<(PathBuf, PathBuf), payload::PayloadError> {
    let payload_dir = platform::create_payload_dir().map_err(payload::PayloadError::Io)?;
    let msi = payload_dir.join("cairn.msi");

    let prepared = (|| -> Result<(), payload::PayloadError> {
        #[cfg(debug_assertions)]
        if expected_sha256.is_none()
            && let Some(path) = std::env::var_os("CAIRN_SETUP_MSI_PATH")
        {
            let path = PathBuf::from(path);
            if path.is_file() {
                std::fs::copy(&path, &msi).map_err(payload::PayloadError::Io)?;
                return Ok(());
            }
        }

        payload::extract_payload_locked(expected_sha256, &msi)?;
        Ok(())
    })();

    if let Err(error) = prepared {
        let _ = std::fs::remove_dir_all(&payload_dir);
        return Err(error);
    }
    Ok((msi, payload_dir))
}

fn exit_code(
    error: Option<&MsiFailure>,
    success: Option<&MsiSuccess>,
    cleanup_failed: bool,
) -> i32 {
    if error.is_some() || cleanup_failed {
        return EXIT_ERROR;
    }
    if success.is_some_and(|success| success.restart_required) {
        return EXIT_REBOOT;
    }
    EXIT_OK
}

#[cfg(test)]
mod tests {
    use super::{
        EXIT_ERROR, EXIT_OK, EXIT_REBOOT, exit_code, quiet_setup_with_discovery,
        quiet_uninstall_with_discovery,
    };
    use crate::installed::InstalledProductState;
    use crate::msi::{MsiFailure, MsiSuccess};

    #[test]
    fn quiet_setup_fails_before_payload_extraction_when_discovery_is_unavailable() {
        let code = quiet_setup_with_discovery(
            false,
            None,
            || InstalledProductState::Unavailable { code: 1618 },
            || Ok(Vec::new()),
            |_| panic!("payload extraction must not run after failed discovery"),
        );
        assert_eq!(code, EXIT_ERROR);
    }

    #[test]
    fn quiet_uninstall_does_not_clean_up_when_discovery_is_unavailable() {
        let code = quiet_uninstall_with_discovery(
            || InstalledProductState::Unavailable { code: 1618 },
            || panic!("cleanup must not run after failed discovery"),
        );
        assert_eq!(code, EXIT_ERROR);
    }

    #[test]
    fn cleanup_failures_override_success_and_reboot_required() {
        let success = MsiSuccess {
            restart_required: true,
        };
        assert_eq!(exit_code(None, Some(&success), false), EXIT_REBOOT);
        assert_eq!(exit_code(None, Some(&success), true), EXIT_ERROR);
        assert_eq!(exit_code(None, None, false), EXIT_OK);
        assert_eq!(exit_code(None, None, true), EXIT_ERROR);
    }

    #[test]
    fn msi_failures_remain_errors_when_cleanup_also_fails() {
        let failure = MsiFailure {
            code: 1603,
            kind: crate::msi::FailureKind::Fatal,
            log: std::path::PathBuf::from("uninstall.log"),
        };
        assert_eq!(exit_code(Some(&failure), None, false), EXIT_ERROR);
        assert_eq!(exit_code(Some(&failure), None, true), EXIT_ERROR);
    }
}

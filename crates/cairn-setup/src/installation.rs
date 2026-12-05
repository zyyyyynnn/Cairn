// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::path::PathBuf;

use crate::installed::{self, InstalledProductState};
use crate::model::{Launch, Screen, initial_screen};
use crate::platform;
use crate::preview::Preview;

pub(crate) struct InstallationDiscovery {
    pub(crate) installed: InstalledProductState,
    pub(crate) log: Option<PathBuf>,
    pub(crate) screen: Screen,
}

pub(crate) fn setup_discovery() -> Result<Vec<crate::msi::LegacyUninstall>, u32> {
    installed::installed_product().require_available()?;
    installed::legacy_burn_uninstallers()
}

pub(crate) fn discover(preview: Option<&Preview>, launch: Launch) -> InstallationDiscovery {
    let mut installed = match preview {
        Some(preview) => preview.installed_product().map_or(
            InstalledProductState::Absent,
            InstalledProductState::Present,
        ),
        None => installed::installed_product(),
    };
    let mut log = None;
    if let InstalledProductState::Unavailable { code } = installed {
        log = record_failure(launch, enumeration_failure_detail(code, launch));
    }
    let legacy_burn = if preview.is_none()
        && launch == Launch::Setup
        && !matches!(installed, InstalledProductState::Unavailable { .. })
    {
        match installed::legacy_burn_uninstallers() {
            Ok(legacy) => !legacy.is_empty(),
            Err(code) => {
                installed = InstalledProductState::Unavailable { code };
                let detail = format!(
                    "Legacy uninstall enumeration failed: {code}\nCairn setup did not start.\n"
                );
                log = record_failure(launch, detail);
                false
            }
        }
    } else {
        false
    };
    let screen = if matches!(installed, InstalledProductState::Unavailable { .. }) {
        Screen::Failed
    } else {
        preview.map_or_else(
            || initial_screen(launch, installed.installed_product(), legacy_burn),
            |preview| preview.screen,
        )
    };
    InstallationDiscovery {
        installed,
        log,
        screen,
    }
}

impl InstalledProductState {
    fn installed_product(&self) -> Option<&crate::model::InstalledProduct> {
        match self {
            Self::Present(product) => Some(product),
            Self::Absent | Self::Unavailable { .. } => None,
        }
    }
}

pub(crate) fn record_failure(launch: Launch, detail: String) -> Option<PathBuf> {
    let log_path = match launch {
        Launch::Setup => platform::install_log_path(),
        Launch::Uninstall => platform::uninstall_log_path(),
    };
    log_path
        .ok()
        .filter(|path| std::fs::write(path, detail).is_ok())
}

pub(crate) fn enumeration_failure_detail(code: u32, launch: Launch) -> String {
    let action = match launch {
        Launch::Setup => "setup",
        Launch::Uninstall => "uninstall",
    };
    format!("MSI product enumeration failed: {code}\nCairn {action} did not start.\n")
}

#[cfg(test)]
mod tests {
    use super::{Launch, enumeration_failure_detail};

    #[test]
    fn enumeration_failure_log_names_the_requested_operation() {
        assert!(
            enumeration_failure_detail(1618, Launch::Setup).contains("Cairn setup did not start")
        );
        assert!(
            enumeration_failure_detail(1618, Launch::Uninstall)
                .contains("Cairn uninstall did not start")
        );
        assert_ne!(
            enumeration_failure_detail(1618, Launch::Setup),
            enumeration_failure_detail(1618, Launch::Uninstall)
        );
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::path::PathBuf;

use crate::installed::{self, InstalledProductState};
use crate::model::{Launch, Screen, initial_screen};
use crate::platform;
#[cfg(debug_assertions)]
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

pub(crate) fn discover(launch: Launch) -> InstallationDiscovery {
    finish_discovery(launch, installed::installed_product(), None)
}

#[cfg(debug_assertions)]
pub(crate) fn discover_with_preview(preview: &Preview, launch: Launch) -> InstallationDiscovery {
    let installed = preview.installed_product().map_or(
        InstalledProductState::Absent,
        InstalledProductState::Present,
    );
    finish_discovery(launch, installed, Some(preview.screen))
}

fn finish_discovery(
    launch: Launch,
    mut installed: InstalledProductState,
    preview_screen: Option<Screen>,
) -> InstallationDiscovery {
    let mut log = None;
    if let InstalledProductState::Unavailable { code } = installed {
        log = record_failure(launch, enumeration_failure_detail(code, launch));
    }
    let legacy_burn = if preview_screen.is_none()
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
        preview_screen
            .unwrap_or_else(|| initial_screen(launch, installed.installed_product(), legacy_burn))
    };
    InstallationDiscovery {
        installed,
        log,
        screen,
    }
}

impl InstalledProductState {
    pub(crate) fn installed_product(&self) -> Option<&crate::model::InstalledProduct> {
        match self {
            Self::Present(product) => Some(product),
            Self::Absent | Self::Unavailable { .. } => None,
        }
    }

    pub(crate) fn is_unavailable(&self) -> bool {
        matches!(self, Self::Unavailable { .. })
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

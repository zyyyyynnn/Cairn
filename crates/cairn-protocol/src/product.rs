// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Product identity constants and installer invocation helpers shared by the app,
//! service, setup, and packaging tooling.

pub use crate::identity::{
    APP_EXE_NAME, APP_ID, AUTOSTART_FLAG, AUTOSTART_RUN_KEY, AUTOSTART_VALUE_NAME, CLI_EXE_NAME,
    MSI_ARTIFACT_NAME, PRODUCT_DIR_NAME, SERVICE_EXE_NAME, SETUP_APP_ID, SETUP_EXE_NAME,
    SHA256SUMS_NAME, UNINSTALLER_EXE_NAME, UPDATE_GITHUB_REPO, UPDATE_PACKAGE_ROOTS,
    UPDATE_PUBLIC_KEY, WORKER_EXE_NAME, XTASK_EXE_NAME,
};

pub fn silent_install_args(expected_sha256: &str) -> String {
    format!("/quiet /restart-app /expected-sha256 {expected_sha256}")
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Windows host for the search and maintenance applications.

#![cfg(all(windows, any(feature = "app", feature = "setup")))]

use nsh_core::element::Registry;
use std::process::ExitCode;

/// Runs the single-instance search application.
#[cfg(feature = "app")]
pub fn run_app(native: Registry) -> ExitCode {
    launch(
        include_bytes!(concat!(env!("OUT_DIR"), "/App/bundle.nshc")),
        env!("CAIRN_APP_ID"),
        true,
        Some(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/nsh-updater.json"
        ))),
        native,
    )
}

/// Runs setup or uninstall while the maintenance process holds its instance lock.
#[cfg(feature = "setup")]
pub fn run_setup(native: Registry) {
    let status = launch(
        include_bytes!(concat!(env!("OUT_DIR"), "/Setup/bundle.nshc")),
        env!("CAIRN_SETUP_APP_ID"),
        false,
        None,
        native,
    );
    if status != ExitCode::SUCCESS {
        std::process::exit(1);
    }
}

fn launch(
    bytes: &'static [u8],
    id: &str,
    single_instance: bool,
    updater_config: Option<&'static [u8]>,
    native: Registry,
) -> ExitCode {
    use nsh_platform_windows::{AppOptions, AppSource, AssetBase, Bundle, Limits};

    nsh_platform_windows::set_ui_sets(vec![
        nsh_base::registry(),
        native,
        nsh_icon::__nsh_native_module(),
    ]);
    let mut logging = nsh_engine::logging::LogOptions::default();
    logging.directory = nsh_engine::logging::log_dir(id);
    nsh_engine::logging::install(logging);
    // SAFETY: both entry points embed bytecode built from our sources with the matching NSH compiler.
    let mut bundle = unsafe { Bundle::bytecode(bytes.to_vec()) }.with_app_id(Some(id));
    let mut asset_base = None;
    if let Some(config) = updater_config {
        let host = nsh_platform_windows::host_profile();
        let support = nsh_engine::support_dir();
        if let Some(run) = nsh_engine::updates::package_to_run(
            &mut bundle,
            Some(config.to_vec()),
            support.as_deref(),
            &host,
        ) {
            asset_base = Some(AssetBase::Directory(run.assets));
            bundle = run.bundle;
        }
    }
    let options = AppOptions {
        app_id: id.to_owned(),
        title: "Cairn".into(),
        limits: Limits::standalone(),
        single_instance,
        asset_base,
        ..Default::default()
    };
    nsh_platform_windows::run_app(AppSource::Bundle(bundle), options)
}

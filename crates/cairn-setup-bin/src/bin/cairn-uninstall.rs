// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! `CairnUninstall.exe`: the product-owned Apps & features entry.

#![forbid(unsafe_code)]
#![windows_subsystem = "windows"]

use cairn_setup::args::{SetupMode, parse_uninstall_arguments};

fn main() {
    let arguments = cairn_setup::bootstrap_entry(
        "CairnUninstall",
        "CairnUninstall [--quiet]",
        parse_uninstall_arguments,
    );
    match arguments.mode {
        SetupMode::Quiet => std::process::exit(cairn_setup::quiet::quiet_uninstall()),
        SetupMode::Window => {
            cairn_maintenance::run(cairn_setup::maintenance::Launch::Uninstall, || {
                cairn_host::run_setup(cairn_maintenance::__nsh_native_module());
            })
        }
    }
}

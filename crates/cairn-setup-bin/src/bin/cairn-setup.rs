// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! `CairnSetup.exe`: the visible installer and the silent entry point.

#![forbid(unsafe_code)]
#![windows_subsystem = "windows"]

use cairn_setup::args::{SetupMode, parse_setup_arguments};

fn main() {
    let arguments = cairn_setup::bootstrap_entry(
        "CairnSetup",
        "CairnSetup [--quiet] [--restart-app] [--expected-sha256 <sha256>]",
        parse_setup_arguments,
    );
    match arguments.mode {
        SetupMode::Quiet => std::process::exit(cairn_setup::quiet::quiet_setup(
            arguments.restart_app,
            arguments.expected_sha256,
        )),
        SetupMode::Window => cairn_setup::run::run_setup(),
    }
}

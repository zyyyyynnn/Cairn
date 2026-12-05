// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! `CairnSetup.exe`: the visible installer and the silent entry point.

#![forbid(unsafe_code)]
#![windows_subsystem = "windows"]

use cairn_setup::args::{SetupMode, parse_setup_arguments};

fn main() {
    if let Err(error) = cairn_setup::enable_safe_dll_search() {
        eprintln!("failed to restrict DLL search: {error}");
        std::process::exit(1);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arguments = match parse_setup_arguments(&args) {
        Ok(arguments) => arguments,
        Err(error) => {
            eprintln!("CairnSetup: {error}");
            eprintln!("usage: CairnSetup [--quiet] [--restart-app] [--expected-sha256 <sha256>]");
            std::process::exit(2);
        }
    };
    match arguments.mode {
        SetupMode::Quiet => std::process::exit(cairn_setup::quiet::quiet_setup(
            arguments.restart_app,
            arguments.expected_sha256,
        )),
        SetupMode::Window => cairn_setup::run::run_setup(),
    }
}

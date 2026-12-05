// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! MSI custom action that rejects an install folder outside Program Files. The published MSI can be
//! run without the GPUI setup, so the UI's path validation alone does not protect the `LocalSystem`
//! service from a user-writable folder.

#![forbid(unsafe_code)]
#![windows_subsystem = "windows"]

use std::path::PathBuf;

use cairn_setup::args::parse_guard_arguments;
use cairn_setup::install_path::validate_install_path_under;

fn main() {
    if let Err(error) = cairn_setup::enable_safe_dll_search() {
        eprintln!("failed to restrict DLL search: {error}");
        std::process::exit(1);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arguments = match parse_guard_arguments(&args) {
        Ok(arguments) => arguments,
        Err(error) => {
            eprintln!("CairnInstallGuard: {error}");
            eprintln!("usage: CairnInstallGuard --install-dir <path> --program-files <path>");
            std::process::exit(2);
        }
    };

    let program_files = PathBuf::from(arguments.program_files);
    if let Err(problem) = validate_install_path_under(&arguments.install_dir, &program_files) {
        eprintln!(
            "Cairn must be installed under {} ({}).",
            program_files.display(),
            problem.message_key()
        );
        std::process::exit(1);
    }
}

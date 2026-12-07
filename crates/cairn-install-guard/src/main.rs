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
    let arguments = cairn_setup::bootstrap_entry(
        "CairnInstallGuard",
        "CairnInstallGuard --install-dir <path> --program-files <path>",
        parse_guard_arguments,
    );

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

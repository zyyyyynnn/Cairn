// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Windows file search.

#![forbid(unsafe_code)]
#![windows_subsystem = "windows"]

fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(code) = cairn_desktop::service::command(&args) {
        std::process::exit(code as i32);
    }
    cairn_host::run_app(cairn_native::__nsh_native_module())
}

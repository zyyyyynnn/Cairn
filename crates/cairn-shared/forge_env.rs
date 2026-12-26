// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::env;
use std::process::Command;

pub(crate) const DEV_RUSTFLAGS_ENV: &str = "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS";
pub(crate) const DEV_RUSTFLAGS: &str = "-Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE";
pub(crate) const DEV_CODEGEN_THREADS_ENV: &str = "FORGE_CODEGEN_THREADS";

pub(crate) fn configure_dev(command: &mut Command) -> Result<(), String> {
    configure(command)?;
    command
        .env(DEV_RUSTFLAGS_ENV, DEV_RUSTFLAGS)
        .env(DEV_CODEGEN_THREADS_ENV, "1");
    Ok(())
}

#[cfg(windows)]
fn configure_msvc(command: &mut Command) -> Result<(), String> {
    if [
        "CC_x86_64-pc-windows-msvc",
        "CC_x86_64_pc_windows_msvc",
        "HOST_CC",
        "CC",
    ]
    .iter()
    .any(|name| env::var_os(name).is_some())
    {
        return Ok(());
    }

    let cl = find_msvc_tools::find_tool("x86_64-pc-windows-msvc", "cl.exe")
        .ok_or("MSVC x64 compiler not found")?;
    command.env("HOST_CC", cl.path());
    for (key, value) in cl.env() {
        if key == "INCLUDE" {
            command.env(key, value);
        }
    }
    Ok(())
}

pub(crate) fn configure(command: &mut Command) -> Result<(), String> {
    #[cfg(windows)]
    configure_msvc(command)?;
    command
        .env("FORGE_NO_LLVM_FALLBACK", "1")
        .env("FORGE_EXPERIMENTAL_WINDOWS", "1")
        .env("FORGE_LTO", "0")
        .env("FORGE_TURBO", "1")
        .env("FORGE_LINKER", "lld")
        .env_remove("FORGE_LAZY_LIBS");
    if env::var_os("AR_x86_64_pc_windows_msvc").is_none()
        && env::var_os("ARFLAGS_x86_64_pc_windows_msvc").is_none()
    {
        command.env("ARFLAGS_x86_64_pc_windows_msvc", "/Brepro");
    }
    Ok(())
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::path::Path;
use std::process::Command;

pub const DIRECTORY: &str = "CAIRN_NSH_BUNDLES";
pub const LOCK: &str = "bundle.lock";

pub fn compile(desktop: &Path, out: &Path, entries: &[&str]) -> Result<(), String> {
    let cli = Command::new("nsh")
        .arg("--version")
        .output()
        .map_err(|err| format!("nsh --version: {err}"))?;
    if !cli.status.success()
        || String::from_utf8_lossy(&cli.stdout)
            .split_whitespace()
            .nth(1)
            != Some("0.10.1")
    {
        return Err("install NSH 0.10.1 to match the embedded QuickJS runtime".into());
    }
    for entry in entries {
        let source = format!("{entry}.tsx");
        let status = Command::new("nsh")
            .env("CARGO", "forge")
            .env_remove("CARGO_TARGET_DIR")
            .env("FORGE_LTO", "local")
            .env("FORGE_TURBO", "1")
            .env("FORGE_LINKER", "lld")
            .env("FORGE_STORE_INCREMENTAL", "1")
            .env("FORGE_STORE_INCR_MAX_SIZE", "192M")
            .env(
                "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS",
                "-Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE",
            )
            .env_remove("FORGE_LAZY_LIBS")
            .env_remove("RUSTC_WRAPPER")
            .env_remove("RUSTC_WORKSPACE_WRAPPER")
            .current_dir(desktop)
            .arg("build")
            .arg(&source)
            .arg("--release")
            .arg("--out")
            .arg(out.join(entry))
            .status()
            .map_err(|err| format!("nsh build {source}: {err}"))?;
        if !status.success() {
            return Err(format!("nsh build {source} exited with {status}"));
        }
    }
    Ok(())
}

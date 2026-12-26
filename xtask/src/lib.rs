// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

//! Library surface for the engineering tasks whose behavior is tested outside the CLI entry point.

pub mod output;
pub mod versioning;

#[cfg(feature = "package")]
pub mod package;

/// Locate this invocation's checkout independently of the build directory.
pub fn workspace_root() -> Result<std::path::PathBuf, String> {
    let start = match std::env::var_os("GITHUB_WORKSPACE") {
        Some(path) => std::path::PathBuf::from(path),
        None => std::env::current_dir().map_err(|err| err.to_string())?,
    };
    start
        .ancestors()
        .find(|path| path.join("xtask/Cargo.toml").is_file() && path.join("Cargo.toml").is_file())
        .map(std::path::Path::to_path_buf)
        .ok_or_else(|| format!("no Cairn workspace at {}", start.display()))
}

/// Return the workspace build directory shared by Forge and the packaging tools.
pub fn target_dir(root: &std::path::Path) -> std::path::PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| root.join("target/forge/target"), |path| root.join(path))
}

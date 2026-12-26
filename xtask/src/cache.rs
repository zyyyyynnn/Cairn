// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

mod archive;
mod budget;
mod env;
pub(crate) mod forge_store;
mod maintain;
mod manifest;
mod profile;
mod r2;
mod r2_store;
mod r2_xml;
mod restore;
mod restore_sources;
mod restore_target;
mod save;
mod save_writes;
mod stats;
mod store;
#[cfg(test)]
mod tests;

use profile::{R2_PREFIX, source_archive_keys};
use std::process::ExitCode;

#[derive(Clone, Debug)]
pub(crate) struct CacheKeys {
    pub(crate) slot: String,
    pub(crate) write_tier: String,
    pub(crate) toolchain_main: String,
    pub(crate) toolchain_pr: String,
    pub(crate) toolchain_write: String,
    pub(crate) sources_main: [String; 3],
    pub(crate) sources_pr: [String; 3],
    pub(crate) sources_write: [String; 3],
    pub(crate) target_main: String,
    pub(crate) target_pr: String,
    pub(crate) target_write: String,
}

impl CacheKeys {
    pub(crate) fn build(slot: &str, is_pr: bool) -> Self {
        let write_tier = if is_pr { "pr" } else { "main" };
        Self {
            slot: slot.to_string(),
            write_tier: write_tier.to_string(),
            toolchain_main: format!("{R2_PREFIX}/toolchain/main/windows-x64.tar.zst"),
            toolchain_pr: format!("{R2_PREFIX}/toolchain/pr/windows-x64.tar.zst"),
            toolchain_write: format!("{R2_PREFIX}/toolchain/{write_tier}/windows-x64.tar.zst"),
            sources_main: source_archive_keys("main"),
            sources_pr: source_archive_keys("pr"),
            sources_write: source_archive_keys(write_tier),
            target_main: format!("{R2_PREFIX}/target/main/{slot}.tar.zst"),
            target_pr: format!("{R2_PREFIX}/target/pr/{slot}.tar.zst"),
            target_write: format!("{R2_PREFIX}/target/{write_tier}/{slot}.tar.zst"),
        }
    }
}

pub(crate) fn run_restore() -> ExitCode {
    restore::run_cli();
    ExitCode::SUCCESS
}

pub(crate) fn run_save() -> ExitCode {
    save::run_cli()
}

pub(crate) fn run_maintain() -> ExitCode {
    maintain::run_cli()
}

pub(crate) fn run_stats() -> ExitCode {
    stats::run_cli()
}

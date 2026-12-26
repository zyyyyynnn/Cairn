// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::{artifacts, nsh_bundle, output};
use std::path::Path;
use std::time::Instant;
use std::{env, fs};

pub(crate) fn compile(workspace: &Path, dir: &Path) -> Result<(), String> {
    crate::nsh_hosts::prepare(&workspace.join("desktop"), "rust-describe")?;
    nsh_bundle::compile(&workspace.join("desktop"), dir, &["App", "Setup"])
}

pub(crate) fn publish(workspace: &Path) -> Result<(), String> {
    let dir = xtask::target_dir(workspace).join("bundles");
    compile(workspace, &dir)?;
    super::report_store(workspace)?;
    output("directory", &dir.display().to_string())
}

pub(crate) fn with_bundles(
    workspace: &Path,
    consume: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let staging = tempfile::tempdir().map_err(|err| err.to_string())?;
    let dir = staging.path();
    let lock = fs::File::create(dir.join(nsh_bundle::LOCK)).map_err(|err| err.to_string())?;
    lock.lock().map_err(|err| err.to_string())?;
    artifacts::prepare_while(
        move |cancelled| {
            let started = Instant::now();
            let result = match env::var("CAIRN_BUNDLE_ARTIFACT") {
                Ok(name) if !name.is_empty() => artifacts::receive(dir, &name, cancelled),
                _ => compile(workspace, dir),
            };
            drop(lock);
            eprintln!(
                "NSH bundle preparation took {:.2}s",
                started.elapsed().as_secs_f64()
            );
            result
        },
        || consume(dir),
    )
}

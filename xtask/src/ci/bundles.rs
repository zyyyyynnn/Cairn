// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::{artifacts, nsh_bundle, output};
use std::path::Path;
use std::time::Instant;
use std::{env, fs};

struct BundleWriter<'a> {
    dir: &'a Path,
    _lock: fs::File,
}

impl<'a> BundleWriter<'a> {
    fn new(dir: &'a Path) -> Result<Self, String> {
        fs::create_dir_all(dir).map_err(|err| err.to_string())?;
        let lock = fs::File::create(dir.join(nsh_bundle::LOCK)).map_err(|err| err.to_string())?;
        lock.lock().map_err(|err| err.to_string())?;
        Ok(Self { dir, _lock: lock })
    }

    fn compile(self, workspace: &Path) -> Result<(), String> {
        crate::nsh_hosts::prepare(workspace, "rust-describe")?;
        nsh_bundle::compile(&workspace.join("desktop"), self.dir, &["App", "Setup"])
    }
}

fn directory(workspace: &Path) -> std::path::PathBuf {
    xtask::target_dir(workspace).join("bundles")
}

pub(crate) fn check(workspace: &Path, prepared: bool) -> Result<(), String> {
    if prepared {
        return crate::verify::desktop_checks(workspace, &directory(workspace));
    }
    let dir = tempfile::tempdir().map_err(|err| err.to_string())?;
    BundleWriter::new(dir.path())?.compile(workspace)?;
    crate::verify::desktop_checks(workspace, dir.path())
}

pub(crate) fn publish(workspace: &Path) -> Result<(), String> {
    let dir = directory(workspace);
    BundleWriter::new(&dir)?.compile(workspace)?;
    super::report_store(workspace)?;
    output("directory", &dir.display().to_string())
}

pub(crate) fn with_bundles(
    workspace: &Path,
    consume: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let staging = tempfile::tempdir().map_err(|err| err.to_string())?;
    let dir = staging.path();
    let writer = BundleWriter::new(dir)?;
    artifacts::prepare_while(
        move |cancelled| {
            let started = Instant::now();
            let result = match env::var("CAIRN_BUNDLE_ARTIFACT") {
                Ok(name) if !name.is_empty() => artifacts::receive(writer.dir, &name, cancelled),
                _ => writer.compile(workspace),
            };
            eprintln!(
                "NSH bundle preparation took {:.2}s",
                started.elapsed().as_secs_f64()
            );
            result
        },
        || consume(dir),
    )
}

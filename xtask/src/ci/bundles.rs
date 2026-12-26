// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::{nsh_bundle, output};
use crate::run;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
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

pub(super) fn receive(dir: &Path, name: &str, cancelled: Receiver<()>) -> Result<(), String> {
    let repo = env::var("GITHUB_REPOSITORY").map_err(|e| e.to_string())?;
    let id = env::var("GITHUB_RUN_ID").map_err(|e| e.to_string())?;
    let token = env::var_os("CAIRN_ARTIFACT_TOKEN")
        .filter(|value| !value.is_empty())
        .ok_or("missing artifact download token")?;
    let gh = || {
        let mut command = Command::new("gh");
        command
            .env("GH_TOKEN", &token)
            .env_remove("CAIRN_ARTIFACT_TOKEN");
        command
    };
    let endpoint = format!("repos/{repo}/actions/runs/{id}/artifacts?name={name}");
    loop {
        let query = gh()
            .args(["api", &endpoint, "--jq", ".total_count"])
            .output()
            .map_err(|e| format!("query {name}: {e}"))?;
        if !query.status.success() {
            return Err(String::from_utf8_lossy(&query.stderr).into_owned());
        }
        match String::from_utf8_lossy(&query.stdout).trim() {
            "1" => {
                return run(gh()
                    .args([
                        "run", "download", &id, "--repo", &repo, "--name", name, "--dir",
                    ])
                    .arg(dir));
            }
            "0" => {}
            count => return Err(format!("unexpected artifact count for {name}: {count}")),
        }
        if !matches!(
            cancelled.recv_timeout(Duration::from_secs(3)),
            Err(RecvTimeoutError::Timeout)
        ) {
            return Ok(());
        }
    }
}

pub(crate) fn with_bundles(
    workspace: &Path,
    consume: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let staging = tempfile::tempdir().map_err(|err| err.to_string())?;
    let dir = staging.path();
    let lock = fs::File::create(dir.join(nsh_bundle::LOCK)).map_err(|err| err.to_string())?;
    lock.lock().map_err(|err| err.to_string())?;
    let (cancel, cancelled) = mpsc::channel();
    std::thread::scope(|scope| {
        let producer = scope.spawn(move || {
            let started = Instant::now();
            let result = match env::var("CAIRN_BUNDLE_ARTIFACT") {
                Ok(name) if !name.is_empty() => receive(dir, &name, cancelled),
                _ => compile(workspace, dir),
            };
            drop(lock);
            eprintln!(
                "NSH bundle preparation took {:.2}s",
                started.elapsed().as_secs_f64()
            );
            result
        });
        let result = consume(dir);
        drop(cancel);
        producer
            .join()
            .map_err(|_| "NSH bundle producer panicked")??;
        result
    })
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use crate::run;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;
use std::{env, fs};

pub(super) fn prepare_while(
    prepare: impl FnOnce(Receiver<()>) -> Result<(), String> + Send,
    work: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let (cancel, cancelled) = mpsc::channel();
    std::thread::scope(|scope| {
        let producer = scope.spawn(move || prepare(cancelled));
        let result = work();
        if result.is_err() {
            drop(cancel);
        }
        producer
            .join()
            .map_err(|_| "artifact producer panicked")??;
        result
    })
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

pub(super) fn prepare_installer(
    workspace: &Path,
    programs: &Path,
    engine: &str,
    compile: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let runner = env::var_os("RUNNER_TEMP").ok_or("missing runner temporary directory")?;
    let stage = PathBuf::from(runner).join("cairn-installer");
    let input = stage.join("programs");
    let wix = std::thread::scope(|scope| {
        let wix = scope.spawn(|| install_wix(workspace, &stage));
        prepare_while(|cancelled| receive(&input, engine, cancelled), compile)?;
        wix.join().map_err(|_| "WiX installer thread panicked")?
    })?;
    stage_programs(programs, &input)?;
    super::output("package-input", &input.display().to_string())?;
    super::output("wix", &wix.display().to_string())
}

fn install_wix(workspace: &Path, stage: &Path) -> Result<PathBuf, String> {
    let tools = stage.join("tools");
    let mut cmd = Command::new("pwsh");
    cmd.current_dir(workspace)
        .args([
            "-NoProfile",
            "-File",
            "scripts/install-wix.ps1",
            "-ToolsDir",
        ])
        .arg(&tools)
        .env_remove("CAIRN_ARTIFACT_TOKEN");
    for (key, _) in env::vars_os() {
        if key.to_string_lossy().starts_with("FORGE_STORE_S3_") {
            cmd.env_remove(key);
        }
    }
    run(&mut cmd)?;
    Ok(tools.join("wix/wix.exe"))
}

fn stage_programs(source: &Path, input: &Path) -> Result<(), String> {
    for entry in fs::read_dir(source).map_err(|err| err.to_string())? {
        let entry = entry.map_err(|err| err.to_string())?;
        let program = entry.path();
        if program.extension().is_some_and(|ext| ext == "exe") {
            fs::copy(&program, input.join(entry.file_name()))
                .map_err(|err| format!("stage {}: {err}", program.display()))?;
        }
    }
    Ok(())
}

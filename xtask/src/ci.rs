// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use crate::{forge, test_groups::Group};
use clap::ValueEnum;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

pub(crate) fn run(command: &mut Command) -> Result<(), String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let status = command.status().map_err(|err| format!("{name}: {err}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{name} exited with {status}"))
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum Stage {
    Quality,
    Engine,
    Service,
    Desktop,
    Ui,
}

pub(crate) fn classify(paths: &[String]) -> bool {
    !paths.is_empty()
        && paths.iter().all(|path| {
            path.ends_with(".md")
                || [
                    "docs/",
                    ".agents/",
                    ".codegraph/",
                    ".github/ISSUE_TEMPLATE/",
                ]
                .iter()
                .any(|prefix| path.starts_with(prefix))
                || path == "skills-lock.json"
        })
}

pub(crate) fn docs_only(workspace: &Path) -> Result<bool, String> {
    if env::var("GITHUB_EVENT_NAME").as_deref() != Ok("pull_request") {
        return Ok(false);
    }
    let output = Command::new("git")
        .current_dir(workspace)
        .args(["diff", "--name-only", "-z", "HEAD^1", "HEAD", "--"])
        .output()
        .map_err(|err| err.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    Ok(classify(
        &String::from_utf8_lossy(&output.stdout)
            .split_terminator('\0')
            .map(String::from)
            .collect::<Vec<_>>(),
    ))
}

fn test(workspace: &Path, group: Group) -> Result<(), String> {
    let reports = workspace.join("reports");
    fs::create_dir_all(&reports).map_err(|err| err.to_string())?;
    run(forge::command(workspace, "test")?
        .arg("--junit")
        .arg(reports.join(format!("{}.xml", group.name())))
        .args(group.args()))
}

pub(crate) fn verify(workspace: &Path, stage: Stage) -> Result<(), String> {
    let docs = docs_only(workspace)?;
    if docs && !matches!(stage, Stage::Quality) {
        return Ok(());
    }
    match stage {
        Stage::Quality => {
            run(Command::new("actionlint").current_dir(workspace))?;
            run(Command::new("zizmor").current_dir(workspace).args([
                "-q",
                "--no-progress",
                "--offline",
                ".github/workflows",
                ".github/actions",
            ]))?;
            if !crate::run_check(workspace, docs, false) {
                return Err("repository gates failed".into());
            }
            if docs {
                return Ok(());
            }
            run(Command::new("cargo").args(["fmt", "--all", "--", "--check"]))?;
            run(Command::new("cargo").args(["deny", "check"]))?;
            run(forge::command(workspace, "clippy")?.args([
                "--workspace",
                "--all-targets",
                "--all-features",
                "--",
                "-D",
                "warnings",
            ]))?;
            run(forge::command(workspace, "doc")?
                .args(["--workspace", "--all-features", "--no-deps"])
                .env("RUSTDOCFLAGS", "-D warnings"))
        }
        Stage::Engine => {
            test(workspace, Group::Engine)?;
            verify(workspace, Stage::Service)?;
            run(forge::command(workspace, "run")?.args([
                "-p",
                "xtask",
                "--features",
                "bench",
                "--",
                "bench-query",
                "--check",
            ]))
        }
        Stage::Service => {
            run(forge::command(workspace, "build")?.args([
                "-p",
                "cairn-worker",
                "--bin",
                "CairnWorker",
            ]))?;
            test(workspace, Group::Service)?;
            test(workspace, Group::Tooling)
        }
        Stage::Desktop => {
            test(workspace, Group::Desktop)?;
            run(Command::new("nsh")
                .current_dir(workspace.join("desktop"))
                .env("CARGO", "forge")
                .env_remove("CARGO_TARGET_DIR")
                .arg("check"))?;
            desktop_tests(workspace, "--windows-smoke")
        }
        Stage::Ui => desktop_tests(workspace, "--headless"),
    }
}

fn desktop_tests(workspace: &Path, suite: &str) -> Result<(), String> {
    run(forge::command(workspace, "run")?.args([
        "-p",
        "xtask",
        "--features",
        "desktop-tests",
        "--",
        "test-desktop",
        suite,
    ]))
}

pub(crate) fn release(workspace: &Path, smoke: bool, build_only: bool) -> Result<(), String> {
    if docs_only(workspace)? {
        return Ok(());
    }
    if !crate::run_check(workspace, false, false) {
        return Err("release gates failed".into());
    }
    run(forge::command(workspace, "build")?.args([
        "-p",
        "cairn-service",
        "-p",
        "cairn-worker",
        "-p",
        "cairn-cli",
        "-p",
        "cairn-app",
        "-p",
        "cairn-setup-bin",
        "-p",
        "cairn-install-guard",
    ]))?;
    if build_only {
        return Ok(());
    }
    run(forge::command(workspace, "run")?.args([
        "-p",
        "xtask",
        "--features",
        "package",
        "--",
        "package",
    ]))?;
    if smoke {
        if env::var("GITHUB_REF_TYPE").as_deref() != Ok("tag") {
            run(forge::command(workspace, "test")?.args([
                "-p",
                "xtask",
                "--features",
                "package",
                "--lib",
                "--ignored",
                "--filter",
                "package::tests::real_package_builds_msi_and_setup",
            ]))?;
        }
        smoke_release(workspace)?;
    }
    Ok(())
}

pub(crate) fn smoke_release(workspace: &Path) -> Result<(), String> {
    run(Command::new("pwsh")
        .current_dir(workspace)
        .args([
            "-NoProfile",
            "-File",
            "scripts/smoke-release.ps1",
            "-BinDir",
        ])
        .arg(xtask::target_dir(workspace).join("release")))
}

pub(crate) fn mutants(workspace: &Path) -> Result<(), String> {
    let home = forge::discover_forge_home(workspace, None).ok_or("Forge unavailable")?;
    run(Command::new("cargo-mutants")
        .env("CARGO", home.join("bin/forge.exe"))
        .env("FORGE_NO_LLVM_FALLBACK", "1")
        .args([
            "mutants",
            "--profile",
            "release",
            "--cargo-arg=--locked",
            "-p",
            "cairn-core",
            "-p",
            "cairn-ntfs",
            "--exclude",
            "crates/cairn-ntfs/src/volume.rs",
            "--exclude",
            "crates/cairn-ntfs/src/file_id.rs",
            "--exclude",
            "crates/cairn-ntfs/src/volume_identity.rs",
        ]))
}

#[cfg(test)]
mod tests {
    use super::classify;
    #[test]
    fn a_mixed_change_always_verifies_code() {
        assert!(classify(&["docs/guide.md".into(), "README.md".into()]));
        for path in [
            "Cargo.lock",
            "forge-toolchain.toml",
            ".github/workflows/ci.yml",
            "desktop/App.tsx",
            "xtask/src/main.rs",
        ] {
            assert!(!classify(&["README.md".into(), path.into()]));
        }
        assert!(!classify(&[]));
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use crate::{forge, run, test_groups::Suite};
use clap::ValueEnum;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum Stage {
    Quality,
    Engine,
    Desktop,
    Ui,
    Windows,
    Wrapper,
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

pub(crate) fn reference(workspace: &Path, suite: Suite) -> Result<(), String> {
    let reports = workspace.join("reports");
    fs::create_dir_all(&reports).map_err(|err| err.to_string())?;
    let name = suite.name();
    let path = reports.join(format!("{name}.json"));
    if docs_only(workspace)? {
        return fs::write(path, r#"{"docs_only":true}"#).map_err(|err| err.to_string());
    }
    let output = fs::File::create(path).map_err(|err| err.to_string())?;
    run(Command::new("cargo")
        .current_dir(workspace)
        .args([
            "nextest",
            "list",
            "--locked",
            "--release",
            "--message-format",
            "json",
        ])
        .args(suite.args())
        .stdout(output))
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
            if docs {
                return crate::run_check(workspace, true, false)
                    .then_some(())
                    .ok_or_else(|| "documentation gates failed".to_string());
            }
            crate::verify::checks(workspace)?;
            run(Command::new("cargo")
                .current_dir(workspace)
                .args(["deny", "check"]))?;
            run(forge::command(workspace, "doc")?
                .args(["--workspace", "--all-features", "--no-deps"])
                .env("RUSTDOCFLAGS", "-D warnings"))
        }
        Stage::Engine => crate::verify::suite(workspace, Suite::Engine, false),
        Stage::Desktop => crate::verify::suite(workspace, Suite::Desktop, false),
        Stage::Wrapper => {
            let exe = env::current_exe().map_err(|err| err.to_string())?;
            if env::var_os("FORGE_STORE_S3_BUCKET").is_some_and(|value| !value.is_empty()) {
                forge::Store::Configure.run(workspace)?;
            }
            run(Command::new(&exe).args(["forge", "test", "-p", "cairn-core"]))?;
            run(Command::new(&exe).args(["forge", "diagnose"]))?;
            let missing = "cairn-forge-missing-package";
            let output = Command::new(exe)
                .args(["forge", "build", "-p", missing])
                .output()
                .map_err(|err| err.to_string())?;
            let error = String::from_utf8_lossy(&output.stderr);
            if output.status.success() || !error.contains(missing) {
                return Err(format!("expected a missing-package failure, got {error}"));
            }
            Ok(())
        }
        Stage::Windows => desktop_tests(workspace, "--windows-smoke"),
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

pub(crate) fn release(workspace: &Path, smoke: bool) -> Result<(), String> {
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
    if smoke && env::var("GITHUB_REF_TYPE").as_deref() != Ok("tag") {
        run(forge::command(workspace, "test")?
            .env("CAIRN_PACKAGE_TEST_OUTPUT", workspace.join("dist"))
            .args([
                "-p",
                "xtask",
                "--features",
                "package",
                "--lib",
                "--ignored",
                "--filter",
                "package::tests::real_package_builds_msi_and_setup",
            ]))?;
    } else {
        run(forge::command(workspace, "run")?.args([
            "-p",
            "xtask",
            "--features",
            "package",
            "--",
            "package",
        ]))?;
    }
    if smoke {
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

#[derive(clap::Args)]
pub(crate) struct Mutants {
    /// Zero-based cargo-mutants shard (K/N)
    #[arg(long)]
    shard: Option<String>,
    #[arg(short, long)]
    jobs: Option<std::num::NonZeroUsize>,
    #[arg(long)]
    in_diff: Option<std::path::PathBuf>,
    #[arg(long)]
    list: bool,
}

impl Mutants {
    pub(crate) fn run(self, workspace: &Path) -> Result<(), String> {
        let home = forge::discover_forge_home(workspace, None).ok_or("Forge unavailable")?;
        let mut command = Command::new("cargo-mutants");
        command
            .current_dir(workspace)
            .env_remove("CARGO_TARGET_DIR")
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
            ]);
        if let Some(shard) = self.shard {
            command.args(["--shard", &shard, "--sharding", "round-robin"]);
        }
        if let Some(jobs) = self.jobs {
            command.arg("--jobs").arg(jobs.to_string());
        }
        if let Some(diff) = self.in_diff {
            command.arg("--in-diff").arg(diff);
        }
        if self.list {
            command.arg("--list");
        }
        run(&mut command)
    }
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

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#[path = "../../crates/cairn-shared/nsh_bundle.rs"]
mod nsh_bundle;

use crate::nsh_hosts;
use clap::ValueEnum;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum Workload {
    Libraries,
    NshBytecode,
    NshUi,
    ReleaseEngine,
    ReleaseDesktop,
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let status = cmd.status().map_err(|e| e.to_string())?;
    if status.success() {
        return Ok(());
    }
    Err(format!(
        "{} exited with {status}",
        cmd.get_program().to_string_lossy()
    ))
}

fn desktop_release(workspace: &Path, cmd: &mut Command) -> Result<(), String> {
    let desktop = workspace.join("desktop");
    nsh_hosts::prepare(&desktop, "rust-describe")?;
    let staging = tempfile::tempdir().map_err(|err| err.to_string())?;
    let dir = staging.path();
    let lock = fs::File::create(dir.join(nsh_bundle::LOCK)).map_err(|err| err.to_string())?;
    lock.lock().map_err(|err| err.to_string())?;
    std::thread::scope(|scope| {
        let producer = scope.spawn(move || {
            let result = nsh_bundle::compile(&desktop, dir, &["App", "Setup"], "forge".as_ref());
            drop(lock);
            result
        });
        let result = run(cmd.env(nsh_bundle::DIRECTORY, dir));
        producer
            .join()
            .map_err(|_| "NSH bundle producer panicked")??;
        result
    })
}

impl Workload {
    pub(crate) fn run(self, workspace: &Path) -> Result<(), String> {
        let forge = || {
            let mut cmd = Command::new("forge");
            cmd.current_dir(workspace);
            cmd
        };
        run(forge().args(["store", "s3", "check"]))?;
        match self {
            Self::NshUi => {
                let desktop = workspace.join("desktop");
                nsh_hosts::prepare(&desktop, "rust")?;
                let mut cmd = Command::new("nsh");
                nsh_hosts::configure(&mut cmd, "all")?;
                run(cmd
                    .current_dir(&desktop)
                    .args(["test", "tests/model/result-selection.test.tsx"]))?;
            }
            Self::NshBytecode => {
                let desktop = workspace.join("desktop");
                nsh_hosts::prepare(&desktop, "rust-describe")?;
                nsh_bundle::compile(
                    &desktop,
                    &desktop.join(".nsh/out"),
                    &["App", "Setup"],
                    "forge".as_ref(),
                )?;
            }
            Self::Libraries => run(forge().args([
                "build",
                "--locked",
                "--no-llvm-fallback",
                "--lib",
                "--no-default-features",
                "-p",
                "cairn-host",
                "-p",
                "cairn-native",
                "-p",
                "cairn-maintenance",
            ]))?,
            Self::ReleaseDesktop | Self::ReleaseEngine => {
                let mut cmd = forge();
                cmd.env("FORGE_LAZY_LIBS", "1").args([
                    "build",
                    "--locked",
                    "--no-llvm-fallback",
                    "--release",
                    "--bins",
                    "--config",
                    "profile.release.opt-level=2",
                    "--config",
                    "profile.release.codegen-units=16",
                    "--config",
                    r#"profile.release.debug="line-tables-only""#,
                    "--config",
                    r#"profile.release.package."*".debug=0"#,
                ]);
                if matches!(self, Self::ReleaseDesktop) {
                    desktop_release(
                        workspace,
                        cmd.args([
                            "-p",
                            "cairn-app",
                            "-p",
                            "cairn-setup-bin",
                            "-p",
                            "cairn-install-guard",
                        ]),
                    )?;
                } else {
                    run(cmd.args([
                        "-p",
                        "cairn-service",
                        "-p",
                        "cairn-worker",
                        "-p",
                        "cairn-cli",
                        "-p",
                        "xtask",
                        "--features",
                        "xtask/bench,xtask/package",
                    ]))?;
                }
            }
        }
        let output = forge()
            .args(["store", "status"])
            .stderr(std::process::Stdio::inherit())
            .output()
            .map_err(|err| err.to_string())?;
        if !output.status.success() {
            return Err(format!("forge store status exited with {}", output.status));
        }
        let report = String::from_utf8_lossy(&output.stdout);
        print!("{report}");
        let stats = warm_stats(&report)?;
        if let Some(path) = env::var_os("GITHUB_STEP_SUMMARY") {
            use std::io::Write;
            let mut summary = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|err| err.to_string())?;
            writeln!(summary, "{stats}").map_err(|err| err.to_string())?;
        }
        Ok(())
    }
}

fn warm_stats(report: &str) -> Result<&str, String> {
    let line = report
        .lines()
        .find(|line| line.starts_with("remote stats"))
        .ok_or("Forge did not report remote store activity")?;
    let fields = line
        .trim_start_matches("remote stats")
        .split(',')
        .map(str::trim);
    let reused_or_written = fields.into_iter().any(|field| {
        let mut parts = field.split_whitespace();
        parts
            .next()
            .and_then(|n| n.parse::<u64>().ok())
            .is_some_and(|n| n > 0)
            && matches!(parts.next(), Some("hit" | "hits" | "uploaded"))
    });
    if !reused_or_written || !line.ends_with(", 0 errors") {
        return Err(format!(
            "Expected remote hits or uploads without errors: {line}"
        ));
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    #[test]
    fn warmup_requires_remote_reuse_or_publication_without_errors() {
        for (counts, accepted) in [
            (
                "0 hits (0 B), 346 misses, 344 uploaded (396.7 MB), 0 errors",
                true,
            ),
            ("1 hit (7.8 kB), 0 misses, 0 uploaded (0 B), 0 errors", true),
            (
                "0 hits (0 B), 257 misses, 0 uploaded (0 B), 0 errors",
                false,
            ),
            ("2 hits (1 MB), 1 miss, 0 uploaded (0 B), 1 error", false),
        ] {
            let report = format!("remote stats     {counts}\n");
            assert_eq!(super::warm_stats(&report).is_ok(), accepted, "{counts}");
        }
        assert!(super::warm_stats("local store only").is_err());
    }
}

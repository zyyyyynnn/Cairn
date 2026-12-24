// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use crate::ci::{self, Binaries};
use crate::{nsh_hosts, run};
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
                ci::bundles::compile(workspace, &workspace.join("desktop/.nsh/out"))?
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
            Self::ReleaseEngine => ci::compile_binaries(workspace, Some(Binaries::Engine), true)?,
            Self::ReleaseDesktop => ci::compile_binaries(workspace, Some(Binaries::Desktop), true)?,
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

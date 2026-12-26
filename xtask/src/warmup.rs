// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use crate::ci::{self, Binaries};
use crate::{nsh_hosts, test_groups::Suite};
use clap::ValueEnum;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum Workload {
    DesktopTests,
    EngineTests,
    QualityDesktop,
    QualityEngine,
    NshBindings,
    NshBytecode,
    NshHeadless,
    NshWindows,
    ReleaseEngine,
    ReleaseDesktop,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum Target {
    Snapshot,
    Remote,
}

impl Target {
    fn summary(self, before: &str, after: &str) -> Result<String, String> {
        let start = Activity::parse(before)?;
        let end = Activity::parse(after)?;
        match self {
            Self::Remote => end.since(&start),
            Self::Snapshot => {
                let delta = |label: &str| {
                    let count = |report: &str| {
                        report
                            .lines()
                            .find_map(|line| line.strip_prefix(label))
                            .and_then(|value| value.split_whitespace().next())
                            .and_then(|n| n.parse::<u64>().ok())
                            .ok_or_else(|| format!("missing Forge store counter: {label}"))
                    };
                    count(after)?
                        .checked_sub(count(before)?)
                        .ok_or_else(|| format!("Forge store counter reset: {label}"))
                };
                let reused = delta("reused")?;
                let added = delta("compiled units")?;
                if reused == 0 && added == 0 {
                    return Err("Workload had no Forge unit reuse or growth".into());
                }
                Ok(format!(
                    "Forge snapshot: {reused} units reused, {added} units added"
                ))
            }
        }
    }
}

impl Workload {
    pub(crate) fn run(self, workspace: &Path, target: Target) -> Result<(), String> {
        if matches!(target, Target::Remote) {
            crate::forge::Store::Configure.run(workspace)?;
        }
        let before = store_status(workspace)?;
        match self {
            Self::NshHeadless => ci::verify(workspace, ci::Stage::Headless { shard: None })?,
            Self::NshWindows => ci::verify(workspace, ci::Stage::Windows)?,
            Self::NshBytecode => {
                ci::bundles::compile(workspace, &workspace.join("desktop/.nsh/out"))?
            }
            Self::DesktopTests => crate::verify::compile_suite(workspace, Suite::Desktop)?,
            Self::EngineTests => crate::verify::compile_suite(workspace, Suite::Engine)?,
            Self::QualityDesktop => crate::verify::checks(workspace, Some(Suite::Desktop))?,
            Self::QualityEngine => crate::verify::checks(workspace, Some(Suite::Engine))?,
            Self::NshBindings => nsh_hosts::check(workspace)?,
            Self::ReleaseEngine => ci::compile_binaries(workspace, Some(Binaries::Engine), true)?,
            Self::ReleaseDesktop => ci::compile_binaries(workspace, Some(Binaries::Desktop), true)?,
        }
        let after = store_status(workspace)?;
        let stats = target.summary(&before, &after)?;
        println!("{stats}");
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

fn store_status(workspace: &Path) -> Result<String, String> {
    let output = Command::new("forge")
        .current_dir(workspace)
        .args(["store", "status"])
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|err| err.to_string())?;
    if !output.status.success() {
        return Err(format!("forge store status exited with {}", output.status));
    }
    let report = String::from_utf8_lossy(&output.stdout);
    print!("{report}");
    Ok(report.into_owned())
}

#[derive(Default)]
struct Activity {
    hits: u64,
    uploads: u64,
}

impl Activity {
    fn parse(report: &str) -> Result<Self, String> {
        let Some(line) = report
            .lines()
            .find_map(|line| line.strip_prefix("remote stats"))
        else {
            return Ok(Self::default());
        };
        let count = |label: &str| {
            line.split(',')
                .find_map(|field| {
                    let mut words = field.split_whitespace();
                    let n = words.next()?.parse::<u64>().ok()?;
                    (words.next()?.trim_end_matches('s') == label).then_some(n)
                })
                .ok_or_else(|| format!("missing {label} count in Forge stats: {line}"))
        };
        if count("error")? != 0 {
            return Err(format!("Forge store errors: {line}"));
        }
        Ok(Self {
            hits: count("hit")?,
            uploads: count("uploaded")?,
        })
    }

    fn since(&self, before: &Self) -> Result<String, String> {
        let hits = self
            .hits
            .checked_sub(before.hits)
            .ok_or("Forge hit counter reset")?;
        let uploads = self
            .uploads
            .checked_sub(before.uploads)
            .ok_or("Forge upload counter reset")?;
        if hits == 0 && uploads == 0 {
            return Err("Workload had no Forge remote hits or uploads".into());
        }
        Ok(format!("Forge workload: {hits} hits, {uploads} uploaded"))
    }
}

#[cfg(test)]
mod tests {
    use super::Target;

    #[test]
    fn a_fully_restored_host_refreshes_the_snapshot_without_proving_remote_access() {
        let before = "compiled units   686 (4.9 MB of manifests)
reused           1358 times, 1509.6 s of rustc skipped
remote stats     565 hits (678.6 MB), 42 misses, 10 uploaded (7.5 MB), 0 errors";
        let after = "compiled units   686 (4.9 MB of manifests)
reused           1985 times, 2186.4 s of rustc skipped
remote stats     565 hits (678.6 MB), 48 misses, 10 uploaded (7.5 MB), 0 errors";
        assert_eq!(
            Target::Snapshot.summary(before, after).unwrap(),
            "Forge snapshot: 627 units reused, 0 units added"
        );
        assert!(Target::Remote.summary(before, after).is_err());
        assert!(Target::Snapshot.summary(before, before).is_err());
        assert!(Target::Snapshot.summary(after, before).is_err());
        assert!(
            Target::Snapshot
                .summary(before, &after.replace("0 errors", "1 error"))
                .is_err()
        );
    }

    #[test]
    fn a_cold_snapshot_needs_new_units_even_without_a_remote() {
        let empty = "compiled units   0 (0 B of manifests)\nreused           0 times, 0.0 s of rustc skipped";
        let built = "compiled units   1 (1 kB of manifests)\nreused           0 times, 0.0 s of rustc skipped";
        assert_eq!(
            Target::Snapshot.summary(empty, built).unwrap(),
            "Forge snapshot: 0 units reused, 1 units added"
        );
        assert!(Target::Remote.summary(empty, built).is_err());
        assert!(Target::Snapshot.summary(empty, "local store only").is_err());
    }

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
            assert_eq!(
                super::Activity::parse(&report)
                    .and_then(|end| end.since(&super::Activity::default()))
                    .is_ok(),
                accepted,
                "{counts}"
            );
        }
        let empty = super::Activity::parse("local store only").unwrap();
        assert!(empty.since(&empty).is_err());
        let bootstrap = super::Activity::parse(
            "remote stats 5 hits (3 MB), 0 misses, 1 uploaded (2 kB), 0 errors",
        )
        .unwrap();
        assert!(bootstrap.since(&empty).is_ok());
        assert!(bootstrap.since(&bootstrap).is_err());
        let warm = super::Activity::parse(
            "remote stats 7 hits (4 MB), 1 miss, 1 uploaded (2 kB), 0 errors",
        )
        .unwrap();
        assert_eq!(
            warm.since(&bootstrap).unwrap(),
            "Forge workload: 2 hits, 0 uploaded"
        );
    }
}

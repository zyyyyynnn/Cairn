// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

//! Cairn development, testing, and benchmark tasks (xtask).

#[cfg(feature = "bench")]
mod bench;
mod changelog_check;
mod comment_check;
mod corpus;
mod docs_check;
mod gate_common;
mod hygiene_check;
mod i18n_check;
mod output;
mod size_check;
mod tests_gate;
mod version_check;
mod visibility;

use clap::{Parser, Subcommand};
use std::env;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
#[cfg(feature = "package")]
use xtask::package;

use crate::output::{OutputMode, StepRunner};

#[derive(Parser)]
#[command(name = "CairnXtask", about = "Cairn engineering automation tasks")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[cfg(feature = "bench")]
fn parse_property_ratio(value: &str) -> Result<f64, String> {
    let ratio: f64 = value
        .parse()
        .map_err(|_| format!("`{value}` is not a number"))?;
    if ratio > 0.0 && ratio <= 1.0 {
        Ok(ratio)
    } else {
        Err(format!("property_ratio must be within (0, 1], got {ratio}"))
    }
}

#[derive(Subcommand)]
enum Commands {
    /// Run all fast repository gates (check-i18n, check-size, check-tests, check-comments, check-docs, check-hygiene, version governance, check-changelog)
    Check {
        /// The workspace root to check.
        #[arg(default_value = ".")]
        workspace: PathBuf,
        /// Only run documentation links, repository hygiene, and version gates (for docs-only changes).
        #[arg(long, default_value_t = false)]
        docs_only: bool,
        /// Stop after the first failed gate.
        #[arg(long, default_value_t = false)]
        fail_fast: bool,
    },
    /// Run the local pre-commit verification sequence.
    Verify {
        /// The workspace root to verify.
        #[arg(default_value = ".")]
        workspace: PathBuf,
        /// Limit clippy and tests to a package; may be repeated.
        #[arg(short = 'p', long = "package", value_name = "PKG")]
        packages: Vec<String>,
        /// Continue after a failed top-level command.
        #[arg(long, default_value_t = false)]
        keep_going: bool,
        /// Skip cargo test.
        #[arg(long, default_value_t = false)]
        skip_tests: bool,
    },
    /// Check that every locale pair is aligned, and that the code reading them agrees
    CheckI18n {
        /// The workspace root that holds the crates.
        #[arg(default_value = ".")]
        workspace: PathBuf,
    },
    /// Check required documentation pages and Markdown relative links
    CheckDocs {
        /// The workspace root that holds the documented crates.
        #[arg(default_value = ".")]
        workspace: PathBuf,
    },
    /// Check the 2000-line file limit and the 1000-line production limit with ratchets
    CheckSize {
        /// The workspace root that holds the crates.
        #[arg(default_value = ".")]
        workspace: PathBuf,
    },
    /// Check test-quality rules: silent skips, bare is_err assertions, real sleeps, conditional assertions, and raw GPUI color literals
    CheckTests {
        /// The workspace root that holds the crates.
        #[arg(default_value = ".")]
        workspace: PathBuf,
    },
    /// Check that every Rust file carries the license header and every comment is crate/module documentation, library-public/Clap/unsafe rustdoc, a SAFETY directive adjacent to an unsafe operation, or a validated decision link
    CheckComments {
        /// The workspace root to inspect.
        #[arg(default_value = ".")]
        workspace: PathBuf,
    },
    /// Check workspace lint inheritance, ignored-test registry parity, copy symbols, and version identities
    CheckHygiene {
        /// The workspace root to inspect.
        #[arg(default_value = ".")]
        workspace: PathBuf,
    },
    /// Check CHANGELOG.md structure, category ordering, MSI versions, and reference hygiene
    CheckChangelog {
        /// The workspace root to inspect.
        #[arg(default_value = ".")]
        workspace: PathBuf,
    },
    /// Package the GPUI setup (CairnSetup.exe), WiX MSI, and SHA256 checksums (REL-01, REL-02, REL-04)
    #[cfg(feature = "package")]
    Package {
        #[arg(short, long, default_value = "dist")]
        out_dir: PathBuf,
    },
    /// Generate synthetic file corpus for stress testing
    GenCorpus {
        #[arg(short, long, default_value = "corpus.tsv")]
        output: PathBuf,
        #[arg(short, long, default_value_t = 1_000_000)]
        count: usize,
    },
    /// Run the cost-model benchmark against a synthetic corpus
    #[cfg(feature = "bench")]
    BenchQuery {
        #[arg(short, long, default_value = "corpus.tsv")]
        corpus: PathBuf,
        #[arg(short, long, default_value_t = 6)]
        runs: usize,
        /// Run the fixed 100k fixture as the CI regression gate
        #[arg(long, default_value_t = false)]
        check: bool,
        /// In-memory fixture size for report mode (the check gate stays at 100k)
        #[arg(long, default_value_t = 100_000, conflicts_with = "check")]
        records: usize,
        /// Populate quick property side tables and report their memory and queries
        #[arg(long, default_value_t = false, conflicts_with = "check")]
        property_index: bool,
        /// Fraction of eligible file records that carry a full property set
        #[arg(
            long,
            default_value_t = 0.125,
            conflicts_with = "check",
            value_parser = parse_property_ratio
        )]
        property_ratio: f64,
        /// Use unique author and tag strings to measure high-cardinality storage
        #[arg(
            long,
            default_value_t = false,
            conflicts_with = "check",
            requires = "property_index"
        )]
        unique_property_strings: bool,
    },
}

#[derive(Clone, Copy)]
struct Gate {
    name: &'static str,
    docs_only: bool,
    run: fn(&Path) -> Result<String, String>,
}

fn gates() -> [Gate; 8] {
    [
        Gate {
            name: "i18n",
            docs_only: false,
            run: i18n_check::check_i18n_summary,
        },
        Gate {
            name: "size",
            docs_only: false,
            run: size_check::check_size_summary,
        },
        Gate {
            name: "tests",
            docs_only: false,
            run: tests_gate::check_tests_summary,
        },
        Gate {
            name: "comments",
            docs_only: false,
            run: comment_check::check_comments_summary,
        },
        Gate {
            name: "docs",
            docs_only: true,
            run: docs_check::check_docs_summary,
        },
        Gate {
            name: "hygiene",
            docs_only: true,
            run: hygiene_check::check_hygiene_summary,
        },
        Gate {
            name: "version",
            docs_only: true,
            run: version_check::check_versions_summary,
        },
        Gate {
            name: "changelog",
            docs_only: true,
            run: changelog_check::check_changelog_summary,
        },
    ]
}

fn run_gates_parallel(
    workspace: &Path,
    selected: &[Gate],
) -> Vec<(&'static str, std::time::Duration, Result<String, String>)> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = selected
            .iter()
            .map(|gate| {
                let name = gate.name;
                let run = gate.run;
                scope.spawn(move || {
                    let started = std::time::Instant::now();
                    let outcome = run(workspace);
                    (name, started.elapsed(), outcome)
                })
            })
            .collect();
        handles
            .into_iter()
            .zip(selected)
            .map(|(handle, gate)| match handle.join() {
                Ok(result) => result,
                Err(_) => (
                    gate.name,
                    std::time::Duration::ZERO,
                    Err(format!("gate `{}` panicked", gate.name)),
                ),
            })
            .collect()
    })
}

fn run_check(workspace: &Path, docs_only: bool, fail_fast: bool) -> Result<(), String> {
    let selected: Vec<Gate> = gates()
        .into_iter()
        .filter(|gate| !docs_only || gate.docs_only)
        .collect();
    let mut runner = StepRunner::new(OutputMode::from_env(), selected.len());
    if fail_fast {
        for gate in selected {
            let result = runner.run_step(gate.name, || {
                let summary = (gate.run)(workspace)?;
                println!("{summary}");
                Ok(())
            });
            if result.is_err() {
                break;
            }
        }
    } else {
        for (name, elapsed, outcome) in run_gates_parallel(workspace, &selected) {
            runner.record_completed_step(name, elapsed, &outcome);
        }
    }
    runner.finish()
}

fn collect_gate_summary(workspace: &Path) -> Result<String, String> {
    let all = gates();
    let mut summaries = Vec::with_capacity(all.len());
    let mut failures = Vec::new();
    for (name, _, outcome) in run_gates_parallel(workspace, &all) {
        match outcome {
            Ok(summary) => summaries.push(summary),
            Err(error) => failures.push(format!("{name}:\n{error}")),
        }
    }
    if failures.is_empty() {
        Ok(summaries.join("\n"))
    } else {
        Err(failures.join("\n\n"))
    }
}

fn run_cargo_captured(
    workspace: &Path,
    mode: OutputMode,
    args: &[String],
) -> Result<String, String> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let output = Command::new(cargo)
        .args(args)
        .current_dir(workspace)
        .env("CARGO_TERM_COLOR", mode.cargo_color_arg())
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("could not run cargo {}: {error}", args.join(" ")))?;
    let stdout = String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string();
    let stderr = String::from_utf8_lossy(&output.stderr)
        .trim_end()
        .to_string();
    if output.status.success() {
        Ok(stdout)
    } else {
        let mut details = Vec::new();
        if !stdout.is_empty() {
            details.push(stdout);
        }
        if !stderr.is_empty() {
            details.push(stderr);
        }
        details.push(format!(
            "cargo {} exited with {}",
            args.join(" "),
            output.status
        ));
        Err(details.join("\n"))
    }
}

fn package_target_args(packages: &[String]) -> Vec<String> {
    if packages.is_empty() {
        return vec!["--workspace".to_string()];
    }
    let mut args = Vec::with_capacity(packages.len() * 2);
    for package in packages {
        args.push("-p".to_string());
        args.push(package.clone());
    }
    args
}

fn run_cargo(workspace: &Path, mode: OutputMode, args: &[String]) -> Result<(), String> {
    io::stdout()
        .flush()
        .map_err(|error| format!("could not flush stdout before cargo: {error}"))?;
    let cargo = env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let status = Command::new(cargo)
        .args(args)
        .current_dir(workspace)
        .env("CARGO_TERM_COLOR", mode.cargo_color_arg())
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|error| format!("could not run cargo {}: {error}", args.join(" ")))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("cargo {} exited with {status}", args.join(" ")))
    }
}

fn verify_test_args(packages: &[String], use_nextest: bool) -> Vec<String> {
    let mut args = if use_nextest {
        vec!["nextest".to_string(), "run".to_string()]
    } else {
        vec!["test".to_string()]
    };
    args.extend(package_target_args(packages));
    args
}

fn has_cargo_nextest(workspace: &Path) -> bool {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    Command::new(cargo)
        .args(["nextest", "--version"])
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn run_verify(
    workspace: PathBuf,
    packages: Vec<String>,
    keep_going: bool,
    skip_tests: bool,
) -> Result<(), String> {
    let mode = OutputMode::from_env();
    let total = if skip_tests { 3 } else { 4 };
    let mut runner = StepRunner::new(mode, total);

    let fmt_args = vec![
        "fmt".to_string(),
        "--all".to_string(),
        "--check".to_string(),
    ];
    let ((fmt_elapsed, fmt_result), (gates_elapsed, gates_result), use_nextest) =
        std::thread::scope(|scope| {
            let fmt_handle = scope.spawn(|| {
                let started = std::time::Instant::now();
                let res = run_cargo_captured(&workspace, mode, &fmt_args);
                (started.elapsed(), res)
            });
            let gates_handle = scope.spawn(|| {
                let started = std::time::Instant::now();
                let res = collect_gate_summary(&workspace);
                (started.elapsed(), res)
            });
            let nextest_handle = scope.spawn(|| !skip_tests && has_cargo_nextest(&workspace));
            let fmt_out = fmt_handle.join().unwrap_or_else(|_| {
                (
                    std::time::Duration::ZERO,
                    Err("fmt thread panicked".to_string()),
                )
            });
            let gates_out = gates_handle.join().unwrap_or_else(|_| {
                (
                    std::time::Duration::ZERO,
                    Err("repository-gates thread panicked".to_string()),
                )
            });
            let nextest = nextest_handle.join().unwrap_or(false);
            (fmt_out, gates_out, nextest)
        });

    runner.record_completed_step("fmt", fmt_elapsed, &fmt_result);
    if fmt_result.is_err() && !keep_going {
        return runner.finish();
    }

    runner.record_completed_step("repository-gates", gates_elapsed, &gates_result);
    if gates_result.is_err() && !keep_going {
        return runner.finish();
    }

    let mut clippy_args = vec!["clippy".to_string()];
    clippy_args.extend(package_target_args(&packages));
    clippy_args.extend([
        "--all-targets".to_string(),
        "--".to_string(),
        "-D".to_string(),
        "warnings".to_string(),
    ]);
    let clippy = runner.run_step("clippy", || run_cargo(&workspace, mode, &clippy_args));
    if clippy.is_err() && !keep_going {
        return runner.finish();
    }

    if !skip_tests {
        let test_args = verify_test_args(&packages, use_nextest);
        let tests = runner.run_step("test", || run_cargo(&workspace, mode, &test_args));
        if tests.is_err() && !keep_going {
            return runner.finish();
        }
    }

    runner.finish()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Check {
            workspace,
            docs_only,
            fail_fast,
        } => {
            run_check(&workspace, docs_only, fail_fast)?;
        }
        Commands::Verify {
            workspace,
            packages,
            keep_going,
            skip_tests,
        } => {
            run_verify(workspace, packages, keep_going, skip_tests)?;
        }
        Commands::CheckI18n { workspace } => {
            i18n_check::check_i18n(&workspace)?;
        }
        Commands::CheckDocs { workspace } => {
            docs_check::check_docs(&workspace)?;
        }
        Commands::CheckSize { workspace } => {
            size_check::check_size(&workspace)?;
        }
        Commands::CheckTests { workspace } => {
            tests_gate::check_tests(&workspace)?;
        }
        Commands::CheckHygiene { workspace } => {
            hygiene_check::check_hygiene(&workspace)?;
            version_check::check_versions(&workspace)?;
        }
        Commands::CheckChangelog { workspace } => {
            changelog_check::check_changelog(&workspace)?;
        }
        Commands::CheckComments { workspace } => {
            comment_check::check_comments(&workspace)?;
        }
        #[cfg(feature = "package")]
        Commands::Package { out_dir } => {
            package::run_package(out_dir)?;
        }
        Commands::GenCorpus { output, count } => {
            println!("Generating {count} synthetic records to {output:?}...");
            corpus::generate_synthetic_corpus(&output, count)?;
            println!("Done.");
        }
        #[cfg(feature = "bench")]
        Commands::BenchQuery {
            corpus,
            runs,
            check,
            records,
            property_index,
            property_ratio,
            unique_property_strings,
        } => {
            bench::run_benchmark(
                &corpus,
                runs,
                check,
                records,
                property_index,
                property_ratio,
                unique_property_strings,
            )?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::verify_test_args;

    #[test]
    fn verify_test_args_selects_nextest_when_available_or_falls_back_to_cargo_test() {
        assert_eq!(
            verify_test_args(&[], true),
            vec!["nextest", "run", "--workspace"]
        );
        assert_eq!(verify_test_args(&[], false), vec!["test", "--workspace"]);

        let packages = vec!["cairn-core".to_string(), "cairn-ntfs".to_string()];
        assert_eq!(
            verify_test_args(&packages, true),
            vec!["nextest", "run", "-p", "cairn-core", "-p", "cairn-ntfs"]
        );
        assert_eq!(
            verify_test_args(&packages, false),
            vec!["test", "-p", "cairn-core", "-p", "cairn-ntfs"]
        );
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use crate::{forge, run as execute, test_groups::Suite};
#[cfg(feature = "gates")]
use crate::{gates, gates_table};
#[cfg(feature = "gates")]
use std::env;
#[cfg(feature = "gates")]
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
#[cfg(feature = "gates")]
use std::time::Instant;
use xtask::output::OutputMode;
#[cfg(feature = "gates")]
use xtask::output::{StepRunner, plural, print_title};

#[cfg(feature = "gates")]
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

fn run_tool(
    mut command: Command,
    mode: OutputMode,
    name: &str,
    args: &[String],
) -> Result<(), String> {
    io::stdout()
        .flush()
        .map_err(|error| format!("could not flush stdout before {name}: {error}"))?;
    let status = command
        .args(args)
        .env("CARGO_TERM_COLOR", mode.cargo_color_arg())
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|error| format!("could not run {name} {}: {error}", args.join(" ")))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{name} {} exited with {status}", args.join(" ")))
    }
}

#[cfg(feature = "gates")]
fn run_cargo(workspace: &Path, mode: OutputMode, args: &[String]) -> Result<(), String> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let mut command = Command::new(cargo);
    command.current_dir(workspace);
    run_tool(command, mode, "cargo", args)
}

#[cfg(feature = "gates")]
fn run_forge(
    workspace: &Path,
    home: &Path,
    mode: OutputMode,
    args: &[String],
) -> Result<(), String> {
    let command = forge::base_command(workspace, home, None)?;
    run_tool(command, mode, "forge", args)
}

#[cfg(feature = "gates")]
fn verify_forge_test_args(packages: &[String], verbose: bool) -> Vec<String> {
    let mut args: Vec<_> = ["test"]
        .iter()
        .chain(forge::TEST)
        .chain(forge::POLICY)
        .map(ToString::to_string)
        .collect();
    if verbose {
        args.push("--no-capture".to_string());
    }
    args.extend(package_target_args(packages));
    args.push("--all-features".to_string());
    args
}

#[cfg(feature = "gates")]
fn verify_test_args(packages: &[String], use_nextest: bool, verbose: bool) -> Vec<String> {
    let mut args = if use_nextest {
        let mut nextest = vec!["nextest".to_string(), "run".to_string()];
        if verbose {
            nextest.extend(["--status-level".to_string(), "pass".to_string()]);
        }
        nextest
    } else {
        vec!["test".to_string()]
    };
    args.extend(package_target_args(packages));
    args.push("--all-features".to_string());
    if !use_nextest && !verbose {
        args.extend(["--".to_string(), "--quiet".to_string()]);
    }
    args
}

#[cfg(feature = "gates")]
fn service_tests_selected(packages: &[String]) -> bool {
    packages.is_empty() || packages.iter().any(|package| package == "cairn-service")
}

#[cfg(feature = "gates")]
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

pub(crate) fn reports(workspace: &Path) -> PathBuf {
    workspace.join("target/reports")
}

fn test_programs(workspace: &Path, suite: Suite) -> Result<Command, String> {
    let mut test = forge::command(workspace, "test")?;
    test.args(suite.args());
    Ok(test)
}

pub(crate) fn compile_suite(workspace: &Path, suite: Suite) -> Result<(), String> {
    execute(test_programs(workspace, suite)?.arg("--no-run"))
}

pub(crate) fn suite(workspace: &Path, suite: Suite, verbose: bool) -> Result<(), String> {
    let reports = reports(workspace);
    fs::create_dir_all(&reports).map_err(|err| err.to_string())?;
    let mut test = test_programs(workspace, suite)?;
    test.args(forge::TEST);
    if verbose {
        test.arg("--no-capture");
    }
    execute(
        test.arg("--junit")
            .arg(reports.join(format!("{}.xml", suite.name()))),
    )
}

#[cfg(feature = "gates")]
pub(crate) fn benchmark(workspace: &Path) -> Result<(), String> {
    execute(
        forge::command(workspace, "run")?
            .env_remove(forge::DEV_RUSTFLAGS_ENV)
            .args([
                "--release",
                "-p",
                "xtask",
                "--features",
                "bench",
                "--",
                "bench-query",
                "--check",
            ]),
    )
}

#[cfg(feature = "gates")]
#[derive(clap::Args, Default)]
pub(crate) struct Options {
    /// The workspace root to verify.
    #[arg(default_value = ".")]
    workspace: PathBuf,
    /// Limit clippy and tests to a package; may be repeated.
    #[arg(short = 'p', long = "package", value_name = "PKG")]
    packages: Vec<String>,
    /// Continue after a failed top-level command.
    #[arg(long, default_value_t = false)]
    keep_going: bool,
    /// Skip test execution.
    #[arg(long, default_value_t = false)]
    skip_tests: bool,
    /// Use Cargo for the worker build and tests, with nextest when available.
    #[arg(long, default_value_t = false)]
    cargo: bool,
    /// Show individual passing tests instead of concise summary output.
    #[arg(short = 'v', long, default_value_t = false)]
    verbose: bool,
}

fn clippy_args(packages: &[String], use_forge: bool) -> Vec<String> {
    let mut clippy_args = vec!["clippy".to_string()];
    clippy_args.extend(package_target_args(packages));
    clippy_args.push("--all-features".to_string());
    clippy_args.extend([
        "--all-targets".to_string(),
        "--".to_string(),
        "-D".to_string(),
        "warnings".to_string(),
    ]);
    if use_forge {
        clippy_args.splice(1..1, forge::POLICY.iter().map(ToString::to_string));
    }
    clippy_args
}

pub(crate) fn checks(workspace: &Path, suite: Option<Suite>) -> Result<(), String> {
    let packages = suite.map(Suite::packages).unwrap_or_default();
    let doc_packages = package_target_args(&packages);
    let mut doc = forge::command(workspace, "doc")?;
    doc.args(doc_packages)
        .args(["--all-features", "--no-deps"])
        .env("RUSTDOCFLAGS", "-D warnings");
    if suite == Some(Suite::Desktop) {
        return crate::ci::bundles::with_bundles(workspace, |dir| {
            let home = forge::discover_forge_home(workspace, None).ok_or("Forge unavailable")?;
            let mut clippy = forge::base_command(workspace, &home, None)?;
            clippy.env(crate::ci::nsh_bundle::DIRECTORY, dir);
            run_tool(
                clippy,
                OutputMode::from_env(),
                "forge",
                &clippy_args(&packages, true),
            )?;
            execute(doc.env(crate::ci::nsh_bundle::DIRECTORY, dir))
        });
    }
    #[cfg(feature = "gates")]
    {
        run(Options {
            packages,
            workspace: workspace.to_owned(),
            skip_tests: true,
            ..Options::default()
        })
        .then_some(())
        .ok_or_else(|| "Rust checks failed".to_string())?;
        execute(&mut doc)
    }
    #[cfg(not(feature = "gates"))]
    {
        let _ = doc;
        Err("engine quality checks require the gates feature".into())
    }
}

#[cfg(feature = "gates")]
pub(crate) fn run(options: Options) -> bool {
    let Options {
        workspace,
        packages,
        keep_going,
        skip_tests,
        cargo: force_cargo,
        verbose,
    } = options;
    let mode = OutputMode::from_env();
    let scope_label = if packages.is_empty() {
        "workspace".to_string()
    } else {
        packages.join(", ")
    };
    print_title(mode, "Cairn Verify", Some(&scope_label));
    let suites = packages.is_empty() && !skip_tests && !force_cargo;
    let prebuild_worker = !skip_tests && !suites && service_tests_selected(&packages);
    let total = if suites {
        7
    } else {
        3 + usize::from(!skip_tests) + usize::from(prebuild_worker)
    };
    let mut runner = StepRunner::new(mode, total);

    let forge_home = if !force_cargo {
        let Some(home) = forge::discover_forge_home(&workspace, None) else {
            eprintln!("install Forge with scripts/install-forge.ps1");
            return false;
        };
        Some(home)
    } else {
        None
    };

    let fmt_args = vec![
        "fmt".to_string(),
        "--all".to_string(),
        "--check".to_string(),
    ];
    let ((fmt_elapsed, fmt_result), (gates_elapsed, gates_result), use_nextest) =
        std::thread::scope(|scope| {
            let fmt_handle = scope.spawn(|| {
                let started = Instant::now();
                let res = run_cargo_captured(&workspace, mode, &fmt_args);
                (started.elapsed(), res)
            });
            let gates_handle = scope.spawn(|| {
                let started = Instant::now();
                let res = gates_table(&workspace, mode);
                (started.elapsed(), res)
            });
            let nextest_handle = scope
                .spawn(|| !skip_tests && forge_home.is_none() && has_cargo_nextest(&workspace));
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

    runner.record_completed_step(
        "fmt",
        fmt_elapsed,
        "formatting clean",
        Some("cargo fmt --all --check".to_string()),
        &fmt_result,
    );
    if fmt_result.is_err() && !keep_going {
        return runner.finish();
    }

    let gate_count = gates().len();
    runner.record_completed_step(
        "repository-gates",
        gates_elapsed,
        &format!(
            "{gate_count}/{gate_count} {} passed",
            plural(gate_count, "gate", "gates")
        ),
        Some("cargo xtask check".to_string()),
        &gates_result,
    );
    if gates_result.is_err() && !keep_going {
        return runner.finish();
    }

    let clippy_args = clippy_args(&packages, forge_home.is_some());
    let clippy_repro = format!(
        "{} {}",
        if force_cargo { "cargo" } else { "forge" },
        clippy_args.join(" ")
    );
    let clippy = runner.run_step(
        "clippy",
        "0 warnings",
        Some(clippy_repro),
        || match &forge_home {
            Some(home) => run_forge(&workspace, home, mode, &clippy_args),
            None => run_cargo(&workspace, mode, &clippy_args),
        },
    );
    if clippy.is_err() && !keep_going {
        return runner.finish();
    }

    if suites {
        for selection in [Suite::Engine, Suite::Desktop] {
            let name = selection.name();
            let tests = runner.run_step(
                name,
                "Forge tests passed",
                Some(format!("./scripts/xtask.ps1 ci-verify {name}")),
                || suite(&workspace, selection, verbose),
            );
            if tests.is_err() && !keep_going {
                return runner.finish();
            }
        }
        for (name, task) in [
            (
                "bindings",
                crate::nsh_hosts::check as fn(&Path) -> Result<(), String>,
            ),
            ("benchmark", benchmark),
        ] {
            let result = runner.run_step(
                name,
                "passed",
                Some(if name == "benchmark" {
                    "./scripts/xtask.ps1 bench-query --check".to_string()
                } else {
                    format!("./scripts/xtask.ps1 ci-verify {name}")
                }),
                || task(&workspace),
            );
            if result.is_err() && !keep_going {
                break;
            }
        }
        return runner.finish();
    }
    if prebuild_worker {
        let prebuild = if let Some(home) = &forge_home {
            let args: Vec<_> = ["build"]
                .iter()
                .chain(forge::POLICY)
                .chain(&["-p", "cairn-worker", "--bin", "CairnWorker"])
                .map(ToString::to_string)
                .collect();
            let repro = format!("forge {}", args.join(" "));
            runner.run_step(
                "worker-prebuild",
                "CairnWorker built (forge)",
                Some(repro),
                || run_forge(&workspace, home, mode, &args),
            )
        } else {
            let args = vec![
                "build".to_string(),
                "-p".to_string(),
                "cairn-worker".to_string(),
                "--bin".to_string(),
                "CairnWorker".to_string(),
            ];
            let repro = format!("cargo {}", args.join(" "));
            runner.run_step("worker-prebuild", "CairnWorker built", Some(repro), || {
                run_cargo(&workspace, mode, &args)
            })
        };
        if prebuild.is_err() && !keep_going {
            return runner.finish();
        }
    }

    if !skip_tests {
        let tests = if let Some(home) = &forge_home {
            let args = verify_forge_test_args(&packages, verbose);
            let repro = format!("forge {}", args.join(" "));
            runner.run_step("test", "forge fast tests passed", Some(repro), || {
                run_forge(&workspace, home, mode, &args)
            })
        } else {
            let test_args = verify_test_args(&packages, use_nextest, verbose);
            let test_repro = format!("cargo {}", test_args.join(" "));
            let runner_label = if use_nextest {
                "nextest passed"
            } else {
                "cargo test passed"
            };
            runner.run_step("test", runner_label, Some(test_repro), || {
                run_cargo(&workspace, mode, &test_args)
            })
        };
        if tests.is_err() && !keep_going {
            return runner.finish();
        }
    }

    runner.finish()
}

#[cfg(all(test, feature = "gates"))]
mod tests {
    use super::{service_tests_selected, verify_forge_test_args, verify_test_args};

    #[test]
    fn worker_prebuild_scopes_to_service_test_selection() {
        assert!(service_tests_selected(&[]));
        assert!(service_tests_selected(&["cairn-service".to_string()]));
        assert!(!service_tests_selected(&["cairn-core".to_string()]));
        assert!(!service_tests_selected(&[
            "cairn-core".to_string(),
            "cairn-ntfs".to_string()
        ]));
    }

    #[test]
    fn verify_forge_test_args_uses_fast_runner_without_llvm_fallback() {
        assert_eq!(
            verify_forge_test_args(&[], false),
            vec![
                "test",
                "--fast",
                "--no-fail-fast",
                "--slow",
                "30",
                "--timeout",
                "120",
                "--no-llvm-fallback",
                "--locked",
                "--workspace",
                "--all-features"
            ]
        );
        assert_eq!(
            verify_forge_test_args(&["cairn-core".to_string()], false),
            vec![
                "test",
                "--fast",
                "--no-fail-fast",
                "--slow",
                "30",
                "--timeout",
                "120",
                "--no-llvm-fallback",
                "--locked",
                "-p",
                "cairn-core",
                "--all-features"
            ]
        );
        assert_eq!(
            verify_forge_test_args(&["cairn-core".to_string()], true),
            vec![
                "test",
                "--fast",
                "--no-fail-fast",
                "--slow",
                "30",
                "--timeout",
                "120",
                "--no-llvm-fallback",
                "--locked",
                "--no-capture",
                "-p",
                "cairn-core",
                "--all-features"
            ]
        );
    }

    #[test]
    fn verify_test_args_selects_nextest_when_available_or_falls_back_to_cargo_test() {
        assert_eq!(
            verify_test_args(&[], true, false),
            vec!["nextest", "run", "--workspace", "--all-features"]
        );
        assert_eq!(
            verify_test_args(&[], true, true),
            vec![
                "nextest",
                "run",
                "--status-level",
                "pass",
                "--workspace",
                "--all-features"
            ]
        );
        assert_eq!(
            verify_test_args(&[], false, false),
            vec!["test", "--workspace", "--all-features", "--", "--quiet"]
        );
        assert_eq!(
            verify_test_args(&[], false, true),
            vec!["test", "--workspace", "--all-features"]
        );

        let packages = vec!["cairn-core".to_string(), "cairn-ntfs".to_string()];
        assert_eq!(
            verify_test_args(&packages, true, false),
            vec![
                "nextest",
                "run",
                "-p",
                "cairn-core",
                "-p",
                "cairn-ntfs",
                "--all-features"
            ]
        );
        assert_eq!(
            verify_test_args(&packages, false, false),
            vec![
                "test",
                "-p",
                "cairn-core",
                "-p",
                "cairn-ntfs",
                "--all-features",
                "--",
                "--quiet"
            ]
        );
    }
}

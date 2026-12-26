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
fn service_tests_selected(packages: &[String]) -> bool {
    packages.is_empty() || packages.iter().any(|package| package == "cairn-service")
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
    if suite == Suite::Engine && !verbose {
        let cores = std::thread::available_parallelism()
            .map_err(|e| e.to_string())?
            .get();
        let workers = cores + (cores / 2).min(2);
        test.arg("--test-threads").arg(workers.to_string());
    }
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
    let mut cmd = forge::command(workspace, "run")?;
    forge::clear_dev_env(&mut cmd);
    execute(cmd.args([
        "--release",
        "-p",
        "xtask",
        "--features",
        "bench",
        "--",
        "bench-query",
        "--check",
    ]))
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
    /// Show individual passing tests instead of concise summary output.
    #[arg(short = 'v', long, default_value_t = false)]
    verbose: bool,
}

fn clippy_args(packages: &[String]) -> Vec<String> {
    let mut clippy_args = vec!["clippy".to_string()];
    clippy_args.extend(package_target_args(packages));
    clippy_args.push("--all-features".to_string());
    clippy_args.extend([
        "--all-targets".to_string(),
        "--".to_string(),
        "-D".to_string(),
        "warnings".to_string(),
    ]);
    clippy_args.splice(1..1, forge::POLICY.iter().map(ToString::to_string));
    clippy_args
}

fn rustdoc(workspace: &Path, packages: &[String]) -> Result<Command, String> {
    let mut doc = forge::command(workspace, "doc")?;
    doc.args(package_target_args(packages))
        .args(["--all-features", "--no-deps"])
        .env("RUSTDOCFLAGS", "-D warnings");
    Ok(doc)
}

pub(crate) fn desktop_checks(workspace: &Path, bundles: &Path) -> Result<(), String> {
    let packages = Suite::Desktop.packages();
    let home = forge::discover_forge_home(workspace, None).ok_or("Forge unavailable")?;
    let mut clippy = forge::base_command(workspace, &home, None)?;
    clippy.env(crate::ci::nsh_bundle::DIRECTORY, bundles);
    std::thread::scope(|scope| {
        let bindings = scope.spawn(|| crate::nsh_hosts::check(workspace));
        let rust = run_tool(
            clippy,
            OutputMode::from_env(),
            "forge",
            &clippy_args(&packages),
        )
        .and_then(|()| {
            execute(rustdoc(workspace, &packages)?.env(crate::ci::nsh_bundle::DIRECTORY, bundles))
        });
        bindings
            .join()
            .map_err(|_| "binding check panicked".to_string())??;
        rust
    })
}

pub(crate) fn checks(workspace: &Path, suite: Option<Suite>) -> Result<(), String> {
    #[cfg(feature = "gates")]
    {
        let packages = suite.map(Suite::packages).unwrap_or_default();
        let mut doc = rustdoc(workspace, &packages)?;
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
        let _ = (workspace, suite);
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
        verbose,
    } = options;
    let mode = OutputMode::from_env();
    let scope_label = if packages.is_empty() {
        "workspace".to_string()
    } else {
        packages.join(", ")
    };
    print_title(mode, "Cairn Verify", Some(&scope_label));
    let suites = packages.is_empty() && !skip_tests;
    let prebuild_worker = !skip_tests && !suites && service_tests_selected(&packages);
    let total = if suites {
        7
    } else {
        3 + usize::from(!skip_tests) + usize::from(prebuild_worker)
    };
    let mut runner = StepRunner::new(mode, total);

    let Some(home) = forge::discover_forge_home(&workspace, None) else {
        eprintln!("install Forge with scripts/install-forge.ps1");
        return false;
    };

    let fmt_args = vec![
        "fmt".to_string(),
        "--all".to_string(),
        "--check".to_string(),
    ];
    let ((fmt_elapsed, fmt_result), (gates_elapsed, gates_result)) = std::thread::scope(|scope| {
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
        (fmt_out, gates_out)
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
        Some("./scripts/xtask.ps1 check".to_string()),
        &gates_result,
    );
    if gates_result.is_err() && !keep_going {
        return runner.finish();
    }

    let clippy_args = clippy_args(&packages);
    let clippy = runner.run_step(
        "clippy",
        "0 warnings",
        Some(format!("forge {}", clippy_args.join(" "))),
        || run_forge(&workspace, &home, mode, &clippy_args),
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
        let args: Vec<_> = ["build"]
            .iter()
            .chain(forge::POLICY)
            .chain(&["-p", "cairn-worker", "--bin", "CairnWorker"])
            .map(ToString::to_string)
            .collect();
        let repro = format!("forge {}", args.join(" "));
        let prebuild = runner.run_step(
            "worker-prebuild",
            "CairnWorker built (forge)",
            Some(repro),
            || run_forge(&workspace, &home, mode, &args),
        );
        if prebuild.is_err() && !keep_going {
            return runner.finish();
        }
    }

    if !skip_tests {
        let args = verify_forge_test_args(&packages, verbose);
        let repro = format!("forge {}", args.join(" "));
        let _ = runner.run_step("test", "forge fast tests passed", Some(repro), || {
            run_forge(&workspace, &home, mode, &args)
        });
    }

    runner.finish()
}

#[cfg(all(test, feature = "gates"))]
mod tests {
    use super::{service_tests_selected, verify_forge_test_args};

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
    fn verify_keeps_all_selected_packages_in_both_lint_and_test_commands() {
        let packages = ["cairn-core".to_owned(), "cairn-ntfs".to_owned()];
        for args in [
            super::clippy_args(&packages),
            verify_forge_test_args(&packages, false),
        ] {
            let selected: Vec<_> = args
                .windows(2)
                .filter(|pair| pair[0] == "-p")
                .map(|pair| pair[1].as_str())
                .collect();
            assert_eq!(selected, ["cairn-core", "cairn-ntfs"]);
            assert!(args.iter().any(|flag| flag == "--all-features"));
        }
    }
}

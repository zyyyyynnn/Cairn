// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

//! Cairn development, testing, and benchmark tasks (xtask).

#[cfg(feature = "bench")]
mod bench;
#[cfg(feature = "cache")]
mod cache;
mod cache_slots;
mod changelog_check;
mod ci;
mod comment_check;
#[cfg(feature = "desktop-tests")]
mod desktop_runner;
mod docs_check;
mod forge;
mod gate_common;
mod hygiene_check;
mod i18n_check;
mod size_check;
mod test_groups;
mod tests_gate;
mod verify;
mod version_check;
mod visibility;

use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;
use xtask::output::{
    Cell, OutputMode, StepRecord, StepStatus, Table, TableFooter, finish_check_report,
    format_duration, plural, print_command_failure, print_gate_pass, strip_workspace_prefix,
    summarize_error_for_table,
};
#[cfg(feature = "package")]
use xtask::package;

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
    /// Exercise mutations with the Forge compiler
    Mutants,
    /// Resolve documentation-only PR changes from the checked-out merge
    ClassifyChanges,
    /// Run a verification stage locally or on a Windows runner
    CiVerify { stage: ci::Stage },
    /// Build and package the release
    CiRelease {
        #[arg(long)]
        smoke: bool,
        #[arg(long, conflicts_with = "smoke")]
        build_only: bool,
    },
    /// Inspect the packaged release and exercise the installed programs
    SmokeRelease,
    /// List Forge identities for the reference comparison
    Inventory { group: test_groups::Group },
    /// Print the package and feature selection for reference inventory tools
    TestGroups { group: Option<test_groups::Group> },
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
        /// Skip test execution.
        #[arg(long, default_value_t = false)]
        skip_tests: bool,
        /// Use Cargo for the worker build and tests, with nextest when available.
        #[arg(long, default_value_t = false)]
        cargo: bool,
        /// Show individual passing tests instead of concise summary output.
        #[arg(short = 'v', long, default_value_t = false)]
        verbose: bool,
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
    /// Check for silent skips, bare is_err assertions, real sleeps and conditional assertions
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
    /// Run Forge with the pinned release configuration
    Forge(forge::ForgeArgs),
    /// Restore toolchain, Cargo sources, and target caches from Cloudflare R2
    #[cfg(feature = "cache")]
    Restore,
    /// Save toolchain, Cargo sources, and target caches to Cloudflare R2
    #[cfg(feature = "cache")]
    Save,
    /// Maintain Cloudflare R2 cache slots, stale objects, and sccache LRU budget
    #[cfg(feature = "cache")]
    Maintain,
    /// Report sccache statistics for the current job
    #[cfg(feature = "cache")]
    Stats,
    /// Run desktop tests (defaults to headless fixtures)
    #[cfg(feature = "desktop-tests")]
    TestDesktop(desktop_runner::DesktopTestArgs),
    /// Package the NSH setup (CairnSetup.exe), WiX MSI, and SHA256 checksums
    #[cfg(feature = "package")]
    Package {
        #[arg(short, long, default_value = "dist")]
        out_dir: PathBuf,
    },
    /// Run the cost-model benchmark against a synthetic corpus
    #[cfg(feature = "bench")]
    BenchQuery {
        #[arg(short, long, default_value = "corpus.tsv")]
        corpus: PathBuf,
        #[arg(short, long, default_value_t = 6)]
        runs: usize,
        /// Run the fixed 100k fixture with at least 100 samples per query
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
    needs_inventory: bool,
    repro: &'static str,
    run: fn(&Path, &gate_common::WorkspaceInventory) -> Result<String, String>,
}

fn docs_gate(
    workspace: &Path,
    _inventory: &gate_common::WorkspaceInventory,
) -> Result<String, String> {
    docs_check::check_docs_summary(workspace)
}

fn version_gate(
    workspace: &Path,
    _inventory: &gate_common::WorkspaceInventory,
) -> Result<String, String> {
    version_check::check_versions_summary(workspace)
}

fn changelog_gate(
    workspace: &Path,
    _inventory: &gate_common::WorkspaceInventory,
) -> Result<String, String> {
    changelog_check::check_changelog_summary(workspace)
}

const GATE_I18N: Gate = Gate {
    name: "i18n",
    docs_only: false,
    needs_inventory: true,
    repro: "cargo xtask check-i18n",
    run: i18n_check::check_i18n_with_inventory,
};
const GATE_SIZE: Gate = Gate {
    name: "size",
    docs_only: false,
    needs_inventory: true,
    repro: "cargo xtask check-size",
    run: size_check::check_size_with_inventory,
};
const GATE_TESTS: Gate = Gate {
    name: "tests",
    docs_only: false,
    needs_inventory: true,
    repro: "cargo xtask check-tests",
    run: tests_gate::check_tests_with_inventory,
};
const GATE_COMMENTS: Gate = Gate {
    name: "comments",
    docs_only: false,
    needs_inventory: true,
    repro: "cargo xtask check-comments",
    run: comment_check::check_comments_with_inventory,
};
const GATE_DOCS: Gate = Gate {
    name: "docs",
    docs_only: true,
    needs_inventory: false,
    repro: "cargo xtask check-docs",
    run: docs_gate,
};
const GATE_HYGIENE: Gate = Gate {
    name: "hygiene",
    docs_only: true,
    needs_inventory: true,
    repro: "cargo xtask check-hygiene",
    run: hygiene_check::check_hygiene_with_inventory,
};
const GATE_VERSION: Gate = Gate {
    name: "version",
    docs_only: true,
    needs_inventory: false,
    repro: "cargo xtask check-hygiene",
    run: version_gate,
};
const GATE_CHANGELOG: Gate = Gate {
    name: "changelog",
    docs_only: true,
    needs_inventory: false,
    repro: "cargo xtask check-changelog",
    run: changelog_gate,
};

const GATES: &[Gate] = &[
    GATE_I18N,
    GATE_SIZE,
    GATE_TESTS,
    GATE_COMMENTS,
    GATE_DOCS,
    GATE_HYGIENE,
    GATE_VERSION,
    GATE_CHANGELOG,
];

fn gates() -> Vec<Gate> {
    GATES.to_vec()
}

fn run_gates_parallel(
    workspace: &Path,
    selected: &[Gate],
) -> Vec<(Gate, std::time::Duration, Result<String, String>)> {
    let (inventory, collect_error) = if selected.iter().any(|gate| gate.needs_inventory) {
        match gate_common::WorkspaceInventory::collect(workspace) {
            Ok(inventory) => (std::sync::Arc::new(inventory), None),
            Err(error) => (
                std::sync::Arc::new(gate_common::WorkspaceInventory::empty()),
                Some(error),
            ),
        }
    } else {
        (
            std::sync::Arc::new(gate_common::WorkspaceInventory::empty()),
            None,
        )
    };
    let inventory = inventory.as_ref();
    let collect_error = collect_error.as_ref();
    std::thread::scope(|scope| {
        let handles: Vec<_> = selected
            .iter()
            .map(|gate| {
                let run = gate.run;
                scope.spawn(move || {
                    let started = Instant::now();
                    let outcome = if gate.needs_inventory {
                        match collect_error {
                            Some(error) => Err(error.clone()),
                            None => run(workspace, inventory),
                        }
                    } else {
                        run(workspace, inventory)
                    };
                    (started.elapsed(), outcome)
                })
            })
            .collect();
        handles
            .into_iter()
            .zip(selected.iter().copied())
            .map(|(handle, gate)| match handle.join() {
                Ok((elapsed, outcome)) => (gate, elapsed, outcome),
                Err(_) => (
                    gate,
                    std::time::Duration::ZERO,
                    Err(format!("gate `{}` panicked", gate.name)),
                ),
            })
            .collect()
    })
}

fn gate_record(
    workspace: &Path,
    gate: Gate,
    elapsed: std::time::Duration,
    outcome: Result<String, String>,
) -> StepRecord {
    match outcome {
        Ok(summary) => StepRecord {
            name: gate.name.to_string(),
            status: StepStatus::Pass,
            elapsed,
            summary,
            repro: Some(gate.repro.to_string()),
            error: None,
        },
        Err(raw_error) => {
            let error = strip_workspace_prefix(&raw_error, workspace);
            let summary = summarize_error_for_table(&error);
            StepRecord {
                name: gate.name.to_string(),
                status: StepStatus::Fail,
                elapsed,
                summary,
                repro: Some(gate.repro.to_string()),
                error: Some(error),
            }
        }
    }
}

fn run_check(workspace: &Path, docs_only: bool, fail_fast: bool) -> bool {
    let mode = OutputMode::from_env();
    let started = Instant::now();
    let selected: Vec<Gate> = gates()
        .into_iter()
        .filter(|gate| !docs_only || gate.docs_only)
        .collect();
    let mut records = Vec::with_capacity(selected.len());
    if fail_fast {
        let (inventory, collect_error) = if selected.iter().any(|gate| gate.needs_inventory) {
            match gate_common::WorkspaceInventory::collect(workspace) {
                Ok(inventory) => (std::sync::Arc::new(inventory), None),
                Err(error) => (
                    std::sync::Arc::new(gate_common::WorkspaceInventory::empty()),
                    Some(error),
                ),
            }
        } else {
            (
                std::sync::Arc::new(gate_common::WorkspaceInventory::empty()),
                None,
            )
        };
        for gate in selected {
            let gate_started = Instant::now();
            let outcome = if gate.needs_inventory {
                match &collect_error {
                    Some(error) => Err(error.clone()),
                    None => (gate.run)(workspace, &inventory),
                }
            } else {
                (gate.run)(workspace, &inventory)
            };
            let failed = outcome.is_err();
            records.push(gate_record(
                workspace,
                gate,
                gate_started.elapsed(),
                outcome,
            ));
            if failed {
                break;
            }
        }
    } else {
        for (gate, elapsed, outcome) in run_gates_parallel(workspace, &selected) {
            records.push(gate_record(workspace, gate, elapsed, outcome));
        }
    }
    finish_check_report(mode, &records, started.elapsed(), !fail_fast)
}

fn gates_table(workspace: &Path, mode: OutputMode) -> Result<String, String> {
    let all = gates();
    let started = Instant::now();
    let records: Vec<StepRecord> = run_gates_parallel(workspace, &all)
        .into_iter()
        .map(|(gate, elapsed, outcome)| gate_record(workspace, gate, elapsed, outcome))
        .collect();
    let failures: Vec<String> = records
        .iter()
        .filter(|record| record.status == StepStatus::Fail)
        .map(|record| {
            format!(
                "{}:\n{}",
                record.name,
                record.error.as_deref().unwrap_or_default()
            )
        })
        .collect();
    if !failures.is_empty() {
        return Err(failures.join("\n\n"));
    }
    let mut table = Table::new(&["STATUS", "GATE", "ELAPSED", "DETAIL"]);
    for record in &records {
        table.push_row(vec![
            Cell::pass(),
            Cell::plain(record.name.clone()),
            Cell::plain(format_duration(record.elapsed)),
            Cell::plain(record.summary.clone()),
        ]);
    }
    let footer = TableFooter::pass(format!(
        "{}/{} {} passed ({} wall)",
        records.len(),
        records.len(),
        plural(records.len(), "gate", "gates"),
        format_duration(started.elapsed())
    ));
    Ok(table
        .render_with_footer(mode, 4, &footer)
        .trim_end_matches('\n')
        .to_string())
}
fn run_gate_command(
    workspace: &Path,
    mode: OutputMode,
    command: &str,
    selected: &[&Gate],
) -> ExitCode {
    let (inventory, collect_error) = if selected.iter().any(|gate| gate.needs_inventory) {
        match gate_common::WorkspaceInventory::collect(workspace) {
            Ok(inventory) => (inventory, None),
            Err(error) => (gate_common::WorkspaceInventory::empty(), Some(error)),
        }
    } else {
        (gate_common::WorkspaceInventory::empty(), None)
    };
    let mut failures: Vec<String> = Vec::new();
    for gate in selected {
        let outcome = if gate.needs_inventory {
            match &collect_error {
                Some(error) => Err(error.clone()),
                None => (gate.run)(workspace, &inventory),
            }
        } else {
            (gate.run)(workspace, &inventory)
        };
        match outcome {
            Ok(summary) => print_gate_pass(mode, gate.name, &summary),
            Err(error) => failures.push(format!("{}:\n{}", gate.name, error)),
        }
    }
    if failures.is_empty() {
        ExitCode::SUCCESS
    } else {
        finish_standalone(mode, command, Some(workspace), Err(failures.join("\n\n")))
    }
}

fn finish_standalone(
    mode: OutputMode,
    command: &str,
    workspace: Option<&Path>,
    result: Result<(), String>,
) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let cleaned = workspace.map_or(err.clone(), |ws| strip_workspace_prefix(&err, ws));
            print_command_failure(mode, command, &cleaned);
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let mode = OutputMode::from_env();

    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root");
    match cli.command {
        Commands::Mutants => finish_standalone(mode, "mutants", Some(root), ci::mutants(root)),
        Commands::Inventory { group } => finish_standalone(
            mode,
            "inventory",
            Some(root),
            forge::command(root, "test").and_then(|mut cmd| {
                ci::run(cmd.args(["--include-ignored", "--list"]).args(group.args()))
            }),
        ),
        Commands::TestGroups { group } => {
            if let Some(group) = group {
                for arg in group.args() {
                    println!("{arg}")
                }
            } else {
                for group in test_groups::Group::ALL {
                    println!("{}", group.name())
                }
            }
            ExitCode::SUCCESS
        }
        Commands::ClassifyChanges => finish_standalone(
            mode,
            "classify-changes",
            Some(root),
            ci::docs_only(root).map(|docs| println!("docs_only={docs}")),
        ),
        Commands::CiVerify { stage } => {
            finish_standalone(mode, "ci-verify", Some(root), ci::verify(root, stage))
        }
        Commands::CiRelease { smoke, build_only } => finish_standalone(
            mode,
            "ci-release",
            Some(root),
            ci::release(root, smoke, build_only),
        ),
        Commands::SmokeRelease => {
            finish_standalone(mode, "smoke-release", Some(root), ci::smoke_release(root))
        }
        Commands::Check {
            workspace,
            docs_only,
            fail_fast,
        } => {
            if run_check(&workspace, docs_only, fail_fast) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Commands::Verify {
            workspace,
            packages,
            keep_going,
            skip_tests,
            cargo,
            verbose,
        } => {
            if verify::run(workspace, packages, keep_going, skip_tests, cargo, verbose) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Commands::CheckI18n { workspace } => {
            run_gate_command(&workspace, mode, "check-i18n", &[&GATE_I18N])
        }
        Commands::CheckDocs { workspace } => {
            run_gate_command(&workspace, mode, "check-docs", &[&GATE_DOCS])
        }
        Commands::CheckSize { workspace } => {
            run_gate_command(&workspace, mode, "check-size", &[&GATE_SIZE])
        }
        Commands::CheckTests { workspace } => {
            run_gate_command(&workspace, mode, "check-tests", &[&GATE_TESTS])
        }
        Commands::CheckHygiene { workspace } => run_gate_command(
            &workspace,
            mode,
            "check-hygiene",
            &[&GATE_HYGIENE, &GATE_VERSION],
        ),
        Commands::CheckChangelog { workspace } => {
            run_gate_command(&workspace, mode, "check-changelog", &[&GATE_CHANGELOG])
        }
        Commands::CheckComments { workspace } => {
            run_gate_command(&workspace, mode, "check-comments", &[&GATE_COMMENTS])
        }
        Commands::Forge(args) => finish_standalone(mode, "forge", None, args.run()),
        #[cfg(feature = "cache")]
        Commands::Restore => cache::run_restore(),
        #[cfg(feature = "cache")]
        Commands::Save => cache::run_save(),
        #[cfg(feature = "cache")]
        Commands::Maintain => cache::run_maintain(),
        #[cfg(feature = "cache")]
        Commands::Stats => cache::run_stats(),
        #[cfg(feature = "desktop-tests")]
        Commands::TestDesktop(args) => {
            let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .expect("xtask workspace");
            finish_standalone(mode, "test-desktop", Some(workspace), args.run(workspace))
        }
        #[cfg(feature = "package")]
        Commands::Package { out_dir } => finish_standalone(
            mode,
            "package",
            None,
            package::run_package(out_dir).map_err(|err| err.to_string()),
        ),
        #[cfg(feature = "bench")]
        Commands::BenchQuery {
            corpus,
            runs,
            check,
            records,
            property_index,
            property_ratio,
            unique_property_strings,
        } => finish_standalone(
            mode,
            "bench-query",
            None,
            bench::run_benchmark(
                &corpus,
                runs,
                check,
                records,
                property_index,
                property_ratio,
                unique_property_strings,
            )
            .map_err(|err| err.to_string()),
        ),
    }
}

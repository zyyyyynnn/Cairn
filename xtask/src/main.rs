// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

//! Cairn development, testing, and benchmark tasks (xtask).

#[cfg(feature = "bench")]
mod bench;
mod comment_check;
mod corpus;
mod docs_check;
mod gate_common;
mod hygiene_check;
mod i18n_check;
mod size_check;
mod tests_gate;
mod version_check;
mod visibility;

use clap::{Parser, Subcommand};
use std::path::PathBuf;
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
    /// Run all fast repository gates (check-i18n, check-size, check-tests, check-comments, check-docs, check-hygiene, version governance)
    Check {
        /// The workspace root to check.
        #[arg(default_value = ".")]
        workspace: PathBuf,
        /// Only run documentation links, repository hygiene, and version gates (for docs-only changes).
        #[arg(long, default_value_t = false)]
        docs_only: bool,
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

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Check {
            workspace,
            docs_only,
        } => {
            if !docs_only {
                i18n_check::check_i18n(&workspace)?;
                size_check::check_size(&workspace)?;
                tests_gate::check_tests(&workspace)?;
                comment_check::check_comments(&workspace)?;
            }
            docs_check::check_docs(&workspace)?;
            hygiene_check::check_hygiene(&workspace)?;
            version_check::check_versions(&workspace)?;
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

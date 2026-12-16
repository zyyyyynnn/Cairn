// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Isolated development builds and targeted tests with Forge.

use clap::{Args, Subcommand};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Args)]
pub(crate) struct ForgeArgs {
    /// Directory containing bin/forge.exe and the backend (defaults to FORGE_HOME)
    #[arg(long, global = true)]
    forge_home: Option<PathBuf>,
    /// Content store to share across worktrees (defaults to target/forge/store)
    #[arg(long, global = true)]
    store: Option<PathBuf>,
    #[command(subcommand)]
    action: Action,
}

#[derive(Debug, Subcommand)]
enum Action {
    /// Build development artifacts for the selected packages or the whole workspace
    Build {
        #[arg(short = 'p', long = "package", value_name = "PKG", value_parser = parse_package)]
        packages: Vec<String>,
    },
    /// Run the selected packages with the Forge fast runner
    Test {
        #[arg(short = 'p', long = "package", required = true, value_name = "PKG", value_parser = parse_package)]
        packages: Vec<String>,
        /// List matching tests without running them
        #[arg(long)]
        list: bool,
    },
}

fn parse_package(value: &str) -> Result<String, String> {
    if value.is_empty() || value.starts_with('-') {
        return Err(format!("invalid package name: {value:?}"));
    }
    Ok(value.to_owned())
}

fn directory(path: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(path)
        .and_then(|()| path.canonicalize())
        .map_err(|err| format!("prepare {}: {err}", path.display()))
}

impl ForgeArgs {
    pub(crate) fn run(self) -> Result<(), String> {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask workspace");
        let mut command = self.command(workspace)?;
        let status = command
            .status()
            .map_err(|err| format!("run {}: {err}", Path::new(command.get_program()).display()))?;
        if !status.success() {
            return Err(format!("Forge failed with {status}"));
        }
        Ok(())
    }

    fn command(self, workspace: &Path) -> Result<Command, String> {
        let home = self
            .forge_home
            .or_else(|| env::var_os("FORGE_HOME").map(PathBuf::from))
            .filter(|dir| !dir.as_os_str().is_empty())
            .ok_or("set FORGE_HOME or pass --forge-home to select a Forge installation")?;
        let home = workspace.join(home);
        let root = workspace.join("target").join("forge");
        let target = root.join("target");
        let store = match self.store {
            None => root.join("store"),
            Some(path) => {
                let path = workspace.join(path);
                let build_dir = directory(&target)?;
                let store_dir = directory(&path)?;
                if store_dir.starts_with(&build_dir) || build_dir.starts_with(&store_dir) {
                    return Err("Forge store and build directories must be separate".into());
                }
                path
            }
        };

        let mut command = Command::new(home.join("bin/forge.exe"));
        command
            .current_dir(workspace)
            .env("FORGE_HOME", home)
            .env("FORGE_EXPERIMENTAL_WINDOWS", "1")
            .env("CARGO_TARGET_DIR", target)
            .env("FORGE_STORE", store);
        for key in [
            "RUSTC_WRAPPER",
            "RUSTC_WORKSPACE_WRAPPER",
            "CARGO_BUILD_RUSTC_WRAPPER",
            "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
        ] {
            command.env_remove(key);
        }

        let packages = match self.action {
            Action::Build { packages } => {
                command.arg("build");
                if packages.is_empty() {
                    command.arg("--workspace");
                }
                packages
            }
            Action::Test { packages, list } => {
                command.args(["test", "--fast"]);
                if list {
                    command.arg("--list");
                }
                packages
            }
        };
        command.arg("--no-llvm-fallback");
        for package in packages {
            command.arg("-p").arg(package);
        }
        Ok(command)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Cli, Commands};
    use clap::Parser;
    use std::ffi::OsStr;
    use std::path::Path;
    use std::process::Command;

    fn invocation(root: &Path, args: &[&str]) -> Result<Command, String> {
        let cli = Cli::try_parse_from(
            ["xtask", "forge", "--forge-home", "tools/forge"]
                .into_iter()
                .chain(args.iter().copied()),
        )
        .map_err(|err| err.to_string())?;
        let Commands::Forge(forge) = cli.command else {
            unreachable!()
        };
        forge.command(root)
    }

    #[test]
    fn development_build_owns_its_artifacts_and_disables_competing_wrappers() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let cmd = invocation(root, &["build"]).unwrap();
        assert_eq!(cmd.get_current_dir(), Some(root));
        assert_eq!(
            Path::new(cmd.get_program()),
            root.join("tools/forge/bin/forge.exe")
        );
        assert!(
            cmd.get_args()
                .eq(["build", "--workspace", "--no-llvm-fallback"])
        );
        let env = |name: &str| cmd.get_envs().find(|(k, _)| *k == name).unwrap().1;
        assert_eq!(
            env("CARGO_TARGET_DIR").map(Path::new),
            Some(root.join("target/forge/target").as_path())
        );
        assert_eq!(
            env("FORGE_STORE").map(Path::new),
            Some(root.join("target/forge/store").as_path())
        );
        assert_eq!(env("FORGE_EXPERIMENTAL_WINDOWS"), Some(OsStr::new("1")));
        assert_eq!(env("RUSTC_WRAPPER"), None);
        assert_eq!(env("CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER"), None);
    }

    #[test]
    fn tests_are_targeted_and_package_arguments_cannot_override_build_policy() {
        let root = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| invocation(root.path(), args);
        let cmd = run(&["test", "-p", "cairn-core", "--list", "-p", "cairn-ntfs"]).unwrap();
        assert!(cmd.get_args().eq([
            "test",
            "--fast",
            "--list",
            "--no-llvm-fallback",
            "-p",
            "cairn-core",
            "-p",
            "cairn-ntfs"
        ]));
        assert!(run(&["test"]).is_err());
        assert!(run(&["build", "--release"]).is_err());
        assert!(run(&["build", "-p=--target-dir=x"]).is_err());
    }

    #[test]
    fn shared_store_is_separate_even_through_directory_aliases() {
        let root = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let run = |store: &str| invocation(root.path(), &["build", "--store", store]);
        assert!(run(external.path().to_str().unwrap()).is_ok());
        assert!(run("target/forge").is_err());
        assert!(run("target/forge/target/nested").is_err());
        assert!(run("target/forge/target/../store").is_ok());
        assert!(run("target/forge/store/../target").is_err());
        #[cfg(windows)]
        assert!(run("TARGET/FORGE/TARGET").is_err());
    }
}

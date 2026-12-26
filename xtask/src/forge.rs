// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use clap::{Args, Subcommand};
use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

#[derive(Debug, Args)]
pub(crate) struct ForgeArgs {
    /// Directory containing bin/forge.exe and the backend (defaults to FORGE_HOME)
    #[arg(long, global = true)]
    forge_home: Option<PathBuf>,
    /// Content store to share across worktrees (defaults to target/forge/store)
    #[arg(long, global = true)]
    store: Option<PathBuf>,
    /// Use the release profile for tests (build always produces release binaries)
    #[arg(long, global = true)]
    release: bool,
    #[command(subcommand)]
    action: Action,
}

#[derive(Debug, Subcommand)]
enum Action {
    /// Report the active compiler and store configuration
    Diagnose,
    /// Build release artifacts for the selected packages or the whole workspace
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
        /// Include ignored tests
        #[arg(long)]
        include_ignored: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum Store {
    /// Validate the configured native S3 store and bucket access
    Configure,
    /// Populate the native store with a trusted build workload
    Warm {
        #[arg(value_enum, default_value = "desktop-tests")]
        workload: crate::warmup::Workload,
    },
    /// Report Forge store usage
    Status,
    /// Prune unused entries or enforce the R2 storage budget
    Gc {
        #[arg(long)]
        remote: bool,
        #[arg(long, requires = "remote")]
        dry_run: bool,
    },
    /// Remove all entries from the selected Forge store
    Purge {
        #[arg(long)]
        remote: bool,
        #[arg(long, requires = "remote")]
        dry_run: bool,
    },
}

impl Store {
    pub(crate) fn run(self, workspace: &Path) -> Result<(), String> {
        let args: &[&str] = match self {
            Self::Configure => &["s3", "check"],
            Self::Warm { workload } => return workload.run(workspace),
            Self::Status => &["status"],
            Self::Gc { remote: false, .. } => &["gc"],
            Self::Purge { remote: false, .. } => &["gc", "--all"],
            Self::Gc {
                remote: true,
                dry_run,
            }
            | Self::Purge {
                remote: true,
                dry_run,
            } => {
                #[cfg(feature = "cache")]
                return crate::cache::forge_store::maintain(
                    matches!(self, Self::Purge { .. }),
                    dry_run,
                );
                #[cfg(not(feature = "cache"))]
                {
                    let _ = dry_run;
                    return Err("remote store maintenance requires the cache feature".into());
                }
            }
        };
        let home = discover_forge_home(workspace, None).ok_or("Forge unavailable")?;
        crate::run(
            base_command(workspace, &home, None)?
                .arg("store")
                .args(args),
        )
    }
}

fn parse_package(value: &str) -> Result<String, String> {
    if value.is_empty() || value.starts_with('-') {
        return Err(format!("invalid package name: {value:?}"));
    }
    Ok(value.to_owned())
}

fn resolve_path(path: &Path) -> Result<PathBuf, String> {
    resolve_path_depth(path, 0)
}

fn resolve_path_depth(path: &Path, depth: u8) -> Result<PathBuf, String> {
    const MAX_LINK_DEPTH: u8 = 32;
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match current.components().next_back() {
                Some(Component::Normal(_)) => {
                    current.pop();
                }
                Some(Component::RootDir) => {}
                _ => current.push(Component::ParentDir.as_os_str()),
            },
            Component::Prefix(_) => {
                current.push(component.as_os_str());
            }
            Component::RootDir => {
                current.push(component.as_os_str());
                if let Ok(canonical) = current.canonicalize() {
                    current = canonical;
                }
            }
            Component::Normal(part) => {
                current.push(part);
                if fs::symlink_metadata(&current).is_ok() {
                    if let Ok(target) = fs::read_link(&current) {
                        if depth >= MAX_LINK_DEPTH {
                            return Err(format!("symlink loop resolving {}", path.display()));
                        }
                        let joined = if target.is_absolute() {
                            target
                        } else {
                            current
                                .parent()
                                .map_or_else(|| target.clone(), |parent| parent.join(&target))
                        };
                        current = resolve_path_depth(&joined, depth + 1)?;
                    } else if let Ok(canonical) = current.canonicalize() {
                        current = canonical;
                    }
                }
            }
        }
    }
    if let Ok(canonical) = current.canonicalize() {
        current = canonical;
    }
    Ok(current)
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    let parts = |path: &Path| -> Vec<String> {
        path.components()
            .map(|component| {
                let text = component.as_os_str().to_string_lossy();
                #[cfg(windows)]
                {
                    text.to_lowercase()
                }
                #[cfg(not(windows))]
                {
                    text.into_owned()
                }
            })
            .collect()
    };
    let left = parts(left);
    let right = parts(right);
    left.starts_with(&right) || right.starts_with(&left)
}

pub(crate) fn discover_forge_home(workspace: &Path, explicit: Option<PathBuf>) -> Option<PathBuf> {
    let workspace = std::path::absolute(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    if let Some(home) = explicit.filter(|dir| !dir.as_os_str().is_empty()) {
        return Some(workspace.join(home));
    }
    if let Some(home) = env::var_os("FORGE_HOME")
        .map(PathBuf::from)
        .filter(|dir| !dir.as_os_str().is_empty())
    {
        return Some(workspace.join(home));
    }
    discover_forge_in_tools(&workspace)
}

fn discover_forge_in_tools(workspace: &Path) -> Option<PathBuf> {
    let pin: toml::Table = include_str!("../../forge-toolchain.toml").parse().ok()?;
    let version = pin.get("version")?.as_str()?;
    let home = workspace
        .join("target/tools")
        .join(format!("forge-v{version}"));
    home.join("bin/forge.exe").is_file().then_some(home)
}

pub(crate) const POLICY: &[&str] = &["--no-llvm-fallback", "--locked"];
pub(crate) const DEV_RUSTFLAGS_ENV: &str = "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS";
pub(crate) const DEV_RUSTFLAGS: &str = "-Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE";
pub(crate) const DEV_CODEGEN_THREADS_ENV: &str = "FORGE_CODEGEN_THREADS";
pub(crate) const TEST: &[&str] = &[
    "--fast",
    "--no-fail-fast",
    "--slow",
    "30",
    "--timeout",
    "120",
];

fn discover_llvm_ar() -> Option<PathBuf> {
    if let Some(configured) = env::var_os("AR_x86_64_pc_windows_msvc")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
    {
        return Some(configured);
    }
    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            let candidate = dir.join("llvm-ar.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    for fixed in [
        r"C:\Program Files\LLVM\bin\llvm-ar.exe",
        r"C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Tools\Llvm\x64\bin\llvm-ar.exe",
        r"C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Tools\Llvm\x64\bin\llvm-ar.exe",
    ] {
        let candidate = PathBuf::from(fixed);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let rustup_home = env::var_os("RUSTUP_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(".rustup")))?;
    if let Ok(toolchain) = env::var("RUSTUP_TOOLCHAIN") {
        let candidate = rustup_home
            .join("toolchains")
            .join(format!("{toolchain}-x86_64-pc-windows-msvc"))
            .join("lib/rustlib/x86_64-pc-windows-msvc/bin/llvm-ar.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let toolchains = rustup_home.join("toolchains");
    let entries = fs::read_dir(toolchains).ok()?;
    for entry in entries.flatten() {
        let candidate = entry
            .path()
            .join("lib/rustlib/x86_64-pc-windows-msvc/bin/llvm-ar.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn configure_native_archive(command: &mut Command) {
    if let Some(ar) = discover_llvm_ar() {
        command
            .env("AR_x86_64_pc_windows_msvc", ar)
            .env_remove("ARFLAGS_x86_64_pc_windows_msvc");
    } else {
        command.env("ARFLAGS_x86_64_pc_windows_msvc", "/Brepro");
    }
}

pub(crate) fn configure_dev_env(command: &mut Command) {
    command
        .env(DEV_RUSTFLAGS_ENV, DEV_RUSTFLAGS)
        .env(DEV_CODEGEN_THREADS_ENV, "1");
}

pub(crate) fn clear_dev_env(command: &mut Command) {
    command
        .env_remove(DEV_RUSTFLAGS_ENV)
        .env_remove(DEV_CODEGEN_THREADS_ENV);
}

pub(crate) fn apply_forge_env(command: &mut Command) {
    command
        .env("FORGE_NO_LLVM_FALLBACK", "1")
        .env("FORGE_EXPERIMENTAL_WINDOWS", "1")
        .env("FORGE_LTO", "0")
        .env("FORGE_TURBO", "1")
        .env("FORGE_LINKER", "lld");
    configure_native_archive(command);
}

pub(crate) fn command(workspace: &Path, action: &str) -> Result<Command, String> {
    let home =
        discover_forge_home(workspace, None).ok_or("install the pinned Forge toolchain first")?;
    let mut cmd = base_command(
        workspace,
        &home,
        env::var_os("FORGE_STORE").map(PathBuf::from),
    )?;
    cmd.arg(action);
    cmd.args(POLICY);
    Ok(cmd)
}

pub(crate) fn base_command(
    workspace: &Path,
    home: &Path,
    store: Option<PathBuf>,
) -> Result<Command, String> {
    configured_command(
        workspace,
        home,
        store.or_else(|| env::var_os("FORGE_STORE").map(PathBuf::from)),
        xtask::target_dir(workspace),
    )
}

fn configured_command(
    workspace: &Path,
    home: &Path,
    store: Option<PathBuf>,
    target: PathBuf,
) -> Result<Command, String> {
    let workspace = std::path::absolute(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let home = std::path::absolute(home).unwrap_or_else(|_| home.to_path_buf());
    let root = workspace.join("target").join("forge");
    let store = match store {
        None => root.join("store"),
        Some(path) => {
            let path = workspace.join(path);
            let build_dir = resolve_path(&target)?;
            let store_dir = resolve_path(&path)?;
            if paths_overlap(&store_dir, &build_dir) {
                return Err("Forge store and build directories must be separate".into());
            }
            path
        }
    };

    let mut command = Command::new(home.join("bin/forge.exe"));
    command
        .current_dir(&workspace)
        .env("FORGE_HOME", &home)
        .env("CARGO_TARGET_DIR", target)
        .env("FORGE_STORE", store);
    configure_dev_env(&mut command);
    apply_forge_env(&mut command);
    for key in [
        "CAIRN_BUNDLE_TOKEN",
        "FORGE_LAZY_LIBS",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "CARGO_BUILD_RUSTC_WRAPPER",
        "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
    ] {
        command.env_remove(key);
    }
    Ok(command)
}

impl ForgeArgs {
    pub(crate) fn run(self) -> Result<(), String> {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask workspace");
        if matches!(self.action, Action::Diagnose) {
            let home =
                discover_forge_home(workspace, self.forge_home).ok_or("Forge unavailable")?;
            for args in [&["--version"][..], &["store", "status"]] {
                crate::run(
                    base_command(
                        workspace,
                        &home,
                        self.store
                            .clone()
                            .or_else(|| env::var_os("FORGE_STORE").map(PathBuf::from)),
                    )?
                    .args(args),
                )?;
            }
            return Ok(());
        }
        let mut command = self.command(
            workspace,
            xtask::target_dir(workspace),
            env::var_os("FORGE_STORE").map(PathBuf::from),
        )?;
        let status = command
            .status()
            .map_err(|err| format!("run {}: {err}", Path::new(command.get_program()).display()))?;
        if !status.success() {
            return Err(format!("Forge failed with {status}"));
        }
        Ok(())
    }

    fn command(
        self,
        workspace: &Path,
        target: PathBuf,
        store: Option<PathBuf>,
    ) -> Result<Command, String> {
        let home = discover_forge_home(workspace, self.forge_home)
            .ok_or("set FORGE_HOME, run scripts/install-forge.ps1, or pass --forge-home")?;
        let mut command = configured_command(workspace, &home, self.store.or(store), target)?;

        let optimized = self.release || matches!(self.action, Action::Build { .. });
        let packages = match self.action {
            Action::Diagnose => unreachable!(),
            Action::Build { packages } => {
                command.arg("build");
                if packages.is_empty() {
                    command.arg("--workspace");
                }
                packages
            }
            Action::Test {
                packages,
                list,
                include_ignored,
            } => {
                command.arg("test").args(TEST);
                if list {
                    command.arg("--list");
                }
                if include_ignored {
                    command.arg("--include-ignored");
                }
                packages
            }
        };
        if optimized {
            command.arg("--release");
            clear_dev_env(&mut command);
        }
        command.args(POLICY);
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
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    #[test]
    fn rustup_alias_is_shared_only_for_the_pinned_release() {
        let output = Command::new("pwsh")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["-NoProfile", "-Command", r#"
                $ErrorActionPreference = 'Stop'
                $env:RUSTUP_HOME = [IO.Path]::Combine([IO.Path]::GetTempPath(), "cairn-rustup-$([guid]::NewGuid())")
                $pin = ((Select-String -Path ../rust-toolchain.toml -Pattern '^channel').Line -split '"')[1]
                function rustup {
                    $global:LASTEXITCODE = 0
                    switch ($args -join ' ') {
                        'toolchain list' {
                            if ($env:RUSTUP_AUTO_INSTALL -ne '0') { throw 'implicit toolchain install' }
                            "stable-host"
                            if ($release -ne $pin) { "$pin-host" }
                        }
                        'run stable rustc --version' { "rustc $release (build)" }
                        default { throw "Unexpected rustup command: $args" }
                    }
                }
                $env:RUSTUP_AUTO_INSTALL = '1'
                $release = $pin
                if ((& ./rust-toolchain.ps1) -cne 'stable') { throw 'split compiler identities' }
                if ($env:RUSTUP_AUTO_INSTALL -ne '1') { throw 'leaked rustup policy' }
                $release = "${pin}0"
                if ((& ./rust-toolchain.ps1) -cne $pin) { throw 'unlocked compiler' }
            "#])
            .output().expect("check rustup resolution");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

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
        forge.command(root, root.join("target/forge/target"), None)
    }

    #[test]
    fn discovery_only_uses_the_pinned_version() {
        let tmp = tempfile::tempdir().unwrap();
        let pin: toml::Table = include_str!("../../forge-toolchain.toml").parse().unwrap();
        let version = pin["version"].as_str().unwrap();
        let home = tmp.path().join(format!("target/tools/forge-v{version}"));
        for dir in [tmp.path().join("target/tools/forge-v99.0.0"), home.clone()] {
            fs::create_dir_all(dir.join("bin")).unwrap();
            fs::write(dir.join("bin/forge.exe"), "").unwrap();
        }
        assert_eq!(super::discover_forge_in_tools(tmp.path()), Some(home));
    }

    #[test]
    fn release_build_owns_its_artifacts_and_disables_competing_wrappers() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let cmd = invocation(root, &["build"]).unwrap();
        assert_eq!(cmd.get_current_dir(), Some(root));
        assert_eq!(
            Path::new(cmd.get_program()),
            root.join("tools/forge/bin/forge.exe")
        );
        assert!(cmd.get_args().eq([
            "build",
            "--workspace",
            "--release",
            "--no-llvm-fallback",
            "--locked"
        ]));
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
        assert_eq!(env("FORGE_LTO"), Some(OsStr::new("0")));
        assert_eq!(env("FORGE_TURBO"), Some(OsStr::new("1")));
        assert_eq!(env("FORGE_LINKER"), Some(OsStr::new("lld")));
        assert_eq!(env(super::DEV_RUSTFLAGS_ENV), None);
        assert_eq!(env(super::DEV_CODEGEN_THREADS_ENV), None);
        assert_eq!(env("FORGE_LAZY_LIBS"), None);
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
            "--no-fail-fast",
            "--slow",
            "30",
            "--timeout",
            "120",
            "--list",
            "--no-llvm-fallback",
            "--locked",
            "-p",
            "cairn-core",
            "-p",
            "cairn-ntfs"
        ]));
        let listed_ignored =
            run(&["test", "-p", "cairn-core", "--list", "--include-ignored"]).unwrap();
        assert!(listed_ignored.get_args().eq([
            "test",
            "--fast",
            "--no-fail-fast",
            "--slow",
            "30",
            "--timeout",
            "120",
            "--list",
            "--include-ignored",
            "--no-llvm-fallback",
            "--locked",
            "-p",
            "cairn-core"
        ]));
        fn env<'a>(c: &'a Command, name: &str) -> Option<&'a OsStr> {
            c.get_envs().find(|(k, _)| *k == name).and_then(|(_, v)| v)
        }
        assert_eq!(
            env(&cmd, super::DEV_RUSTFLAGS_ENV),
            Some(OsStr::new(super::DEV_RUSTFLAGS))
        );
        assert_eq!(
            env(&cmd, super::DEV_CODEGEN_THREADS_ENV),
            Some(OsStr::new("1"))
        );
        let optimized = run(&["test", "--release", "-p", "cairn-core"]).unwrap();
        assert!(optimized.get_args().any(|arg| arg == "--release"));
        assert_eq!(env(&optimized, super::DEV_RUSTFLAGS_ENV), None);
        assert_eq!(env(&optimized, super::DEV_CODEGEN_THREADS_ENV), None);
        let missing_pkg = run(&["test"]).expect_err("test requires at least one package");
        assert!(missing_pkg.contains("--package"), "{missing_pkg}");
        let release = run(&["build", "--release"]).unwrap();
        assert_eq!(
            release.get_args().filter(|arg| *arg == "--release").count(),
            1
        );
        let flag_pkg =
            run(&["build", "-p=--target-dir=x"]).expect_err("flag-like package is disallowed");
        assert!(flag_pkg.contains("invalid package name"), "{flag_pkg}");
    }

    #[test]
    fn shared_store_is_separate_even_through_directory_aliases() {
        let root = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let run = |store: &str| invocation(root.path(), &["build", "--store", store]);
        assert!(run(external.path().to_str().unwrap()).is_ok());
        assert!(run("target/forge/target/../store").is_ok());
        for overlapping in [
            "target/forge",
            "target/forge/target/nested",
            "target/forge/store/../target",
            #[cfg(windows)]
            "TARGET/FORGE/TARGET",
        ] {
            let err = run(overlapping).expect_err("overlapping store must be rejected");
            assert_eq!(err, "Forge store and build directories must be separate");
        }
        assert!(
            !root.path().join("target/forge").exists(),
            "store validation must not create directories on disk"
        );
        #[cfg(windows)]
        {
            let target_dir = root.path().join("target").join("forge").join("target");
            let alias = root.path().join("store-alias");
            let status = Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&alias)
                .arg(&target_dir)
                .status()
                .expect("create junction for alias test");
            assert!(status.success(), "mklink /J failed: {status}");
            let err = run("store-alias").expect_err("dangling junction to target must be rejected");
            assert_eq!(err, "Forge store and build directories must be separate");
            let nested_err = run("store-alias/sub")
                .expect_err("path beneath dangling junction to target must be rejected");
            assert_eq!(
                nested_err,
                "Forge store and build directories must be separate"
            );
            let sub_alias = root.path().join("sub-alias");
            let sub_status = Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&sub_alias)
                .arg(target_dir.join("sub"))
                .status()
                .expect("create nested junction for parent traversal test");
            assert!(sub_status.success(), "mklink /J failed: {sub_status}");
            let parent_err = run("sub-alias/..")
                .expect_err("parent traversal through junction to target must be rejected");
            assert_eq!(
                parent_err,
                "Forge store and build directories must be separate"
            );
            assert!(
                !root.path().join("target").join("forge").exists(),
                "dangling junction validation must not create target directories"
            );
        }
    }
}

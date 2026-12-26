// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

mod artifacts;
pub(crate) mod bundles;
#[path = "../../crates/cairn-shared/nsh_bundle.rs"]
pub(crate) mod nsh_bundle;

use crate::{forge, run, test_groups::Suite};
use clap::ValueEnum;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

#[derive(Clone, Copy, Debug, clap::Args)]
pub(crate) struct TestOptions {
    /// Compare the Forge JUnit report with an independent Nextest inventory
    #[arg(long)]
    compare_inventory: bool,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Shard {
    index: usize,
    total: usize,
}

impl std::str::FromStr for Shard {
    type Err = &'static str;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let error = "expected I/N where 1 <= I <= N";
        let (i, n) = s.split_once('/').ok_or(error)?;
        let shard = Self {
            index: i.parse().map_err(|_| error)?,
            total: n.parse().map_err(|_| error)?,
        };
        if !(1..=shard.total).contains(&shard.index) {
            return Err(error);
        }
        Ok(shard)
    }
}

#[cfg(feature = "desktop-tests")]
impl Shard {
    pub(crate) fn select<T>(self, ordered: Vec<T>, weight: impl Fn(&T) -> u64) -> Vec<T> {
        let mut loads = vec![0u64; self.total.min(ordered.len())];
        ordered
            .into_iter()
            .filter(|file| {
                let slot = loads
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, load)| **load)
                    .unwrap()
                    .0;
                loads[slot] += weight(file);
                slot + 1 == self.index
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, clap::Subcommand)]
pub(crate) enum Stage {
    Quality,
    Automation,
    Repository,
    Docs,
    EngineQuality,
    DependencyPolicy,
    DesktopQuality,
    Engine(TestOptions),
    Desktop(TestOptions),
    Bindings,
    Ui,
    Headless {
        #[arg(long, value_name = "I/N")]
        shard: Option<Shard>,
    },
    Windows,
    Wrapper,
}

pub(crate) fn classify(workspace: &Path) -> Result<(), String> {
    run(Command::new("pwsh").current_dir(workspace).args([
        "-NoProfile",
        "-File",
        "xtask/changes.ps1",
    ]))
}

fn enumerate(workspace: &Path, suite: Suite) -> Result<(), String> {
    let reports = crate::verify::reports(workspace);
    fs::create_dir_all(&reports).map_err(|err| err.to_string())?;
    let name = suite.name();
    let path = reports.join(format!("{name}.json"));
    let output = fs::File::create(path).map_err(|err| err.to_string())?;
    let home = forge::discover_forge_home(workspace, None).ok_or("Forge unavailable")?;
    let mut cmd = Command::new("cargo-nextest");
    cmd.current_dir(workspace)
        .env("CARGO", home.join("bin/forge.exe"))
        .env("CARGO_TARGET_DIR", xtask::target_dir(workspace))
        .args(["nextest", "list", "--locked", "--message-format", "json"])
        .args(suite.args())
        .stdout(output);
    crate::forge_env::configure_dev(&mut cmd)?;
    run(&mut cmd)
}

fn compare(workspace: &Path, suite: Suite) -> Result<(), String> {
    run(Command::new("pwsh").current_dir(workspace).args([
        "-NoProfile",
        "-File",
        "scripts/forge-validation.ps1",
        "-Suites",
        suite.name(),
    ]))
}

fn report_store(workspace: &Path) -> Result<(), String> {
    if env::var_os("FORGE_STORE_S3_BUCKET").is_some_and(|bucket| !bucket.is_empty()) {
        forge::Store::Status.run(workspace)?;
    }
    Ok(())
}

fn test(workspace: &Path, suite: Suite, options: TestOptions) -> Result<(), String> {
    if !options.compare_inventory {
        return crate::verify::suite(workspace, suite, false);
    }
    std::thread::scope(|scope| {
        let inventory = scope.spawn(|| enumerate(workspace, suite));
        let tests = crate::verify::suite(workspace, suite, false);
        inventory
            .join()
            .map_err(|_| "test inventory thread panicked")??;
        tests
    })?;
    compare(workspace, suite)
}

pub(crate) fn verify(workspace: &Path, stage: Stage) -> Result<(), String> {
    verify_stage(workspace, stage)?;
    if !matches!(stage, Stage::Wrapper) {
        report_store(workspace)?;
    }
    Ok(())
}

fn dependency_policy(workspace: &Path) -> Result<(), String> {
    run(Command::new("cargo")
        .current_dir(workspace)
        .args(["deny", "check"]))
}

fn run_workflow_linters(workspace: &Path) -> Result<(), String> {
    let run_quiet = |program: &str, args: &[&str]| -> Result<(), String> {
        let output = Command::new(program)
            .current_dir(workspace)
            .args(args)
            .output()
            .map_err(|err| format!("{program}: {err}"))?;
        if output.status.success() {
            return Ok(());
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = [stdout.trim(), stderr.trim()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if detail.is_empty() {
            Err(format!("{program} exited with {}", output.status))
        } else {
            Err(format!("{program} failed:\n{detail}"))
        }
    };
    std::thread::scope(|scope| {
        let actionlint = scope.spawn(|| run_quiet("actionlint", &[]));
        let zizmor = scope.spawn(|| {
            run_quiet(
                "zizmor",
                &[
                    "-q",
                    "--no-progress",
                    "--offline",
                    ".github/workflows",
                    ".github/actions",
                ],
            )
        });
        actionlint
            .join()
            .map_err(|_| "actionlint thread panicked".to_owned())??;
        zizmor
            .join()
            .map_err(|_| "zizmor thread panicked".to_owned())?
    })
}

fn verify_stage(workspace: &Path, stage: Stage) -> Result<(), String> {
    match stage {
        Stage::Docs | Stage::Repository => {
            #[cfg(feature = "gates")]
            return crate::run_check(workspace, matches!(stage, Stage::Docs), false)
                .then_some(())
                .ok_or_else(|| "repository gates failed".to_owned());
            #[cfg(not(feature = "gates"))]
            Err("repository gates require the gates feature".into())
        }
        Stage::Quality | Stage::EngineQuality | Stage::Automation => {
            if matches!(stage, Stage::Automation) {
                #[cfg(feature = "gates")]
                return std::thread::scope(|scope| {
                    let linters = scope.spawn(|| run_workflow_linters(workspace));
                    let gates_ok = crate::run_check(workspace, false, false);
                    linters
                        .join()
                        .map_err(|_| "workflow linters thread panicked".to_owned())??;
                    gates_ok
                        .then_some(())
                        .ok_or_else(|| "repository gates failed".to_string())
                });
                #[cfg(not(feature = "gates"))]
                return Err("repository gates require the gates feature".into());
            }
            let suite = matches!(stage, Stage::EngineQuality).then_some(Suite::Engine);
            std::thread::scope(|scope| {
                let linters = scope.spawn(|| run_workflow_linters(workspace));
                let checks_res = crate::verify::checks(workspace, suite);
                let linters_res = linters
                    .join()
                    .map_err(|_| "workflow linters thread panicked".to_owned())?;
                checks_res?;
                linters_res
            })?;
            if matches!(stage, Stage::Quality) {
                dependency_policy(workspace)?;
            }
            Ok(())
        }
        Stage::DependencyPolicy => dependency_policy(workspace),
        Stage::DesktopQuality => crate::verify::checks(workspace, Some(Suite::Desktop)),
        Stage::Bindings => crate::nsh_hosts::check(workspace),
        Stage::Engine(options) => test(workspace, Suite::Engine, options),
        Stage::Desktop(options) => test(workspace, Suite::Desktop, options),
        Stage::Wrapper => {
            let exe = env::current_exe().map_err(|err| err.to_string())?;
            if env::var_os("FORGE_STORE_S3_BUCKET").is_some_and(|value| !value.is_empty()) {
                forge::Store::Configure.run(workspace)?;
            }
            run(Command::new(&exe).args(["forge", "test", "-p", "cairn-core"]))?;
            run(Command::new(&exe).args(["forge", "diagnose"]))?;
            let missing = "cairn-forge-missing-package";
            let output = Command::new(exe)
                .args(["forge", "build", "-p", missing])
                .output()
                .map_err(|err| err.to_string())?;
            let error = String::from_utf8_lossy(&output.stderr);
            if output.status.success() || !error.contains(missing) {
                return Err(format!("expected a missing-package failure, got {error}"));
            }
            Ok(())
        }
        #[cfg(feature = "desktop-tests")]
        Stage::Ui => crate::desktop_runner::DesktopTestArgs::all().run(workspace),
        #[cfg(feature = "desktop-tests")]
        Stage::Headless { shard } => {
            crate::desktop_runner::DesktopTestArgs::headless(shard).run(workspace)
        }
        #[cfg(feature = "desktop-tests")]
        Stage::Windows => crate::desktop_runner::DesktopTestArgs::windows().run(workspace),
        #[cfg(not(feature = "desktop-tests"))]
        Stage::Windows | Stage::Headless { .. } | Stage::Ui => {
            Err("desktop verification requires the desktop-tests feature".into())
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum Binaries {
    Engine,
    Desktop,
}

impl Binaries {
    fn packages(self) -> &'static [&'static str] {
        match self {
            Self::Engine => &["cairn-service", "cairn-worker", "cairn-cli"],
            Self::Desktop => &["cairn-app", "cairn-setup-bin", "cairn-install-guard"],
        }
    }
}

pub(crate) fn compile_binaries(workspace: &Path, group: Option<Binaries>) -> Result<(), String> {
    let mut cmd = forge::command(workspace, "build")?;
    cmd.args(["--release", "--bins"]);
    forge::clear_dev_env(&mut cmd);
    let groups: &[Binaries] = match &group {
        Some(set) => std::slice::from_ref(set),
        None => &[Binaries::Engine, Binaries::Desktop],
    };
    for set in groups {
        for package in set.packages() {
            cmd.args(["-p", package]);
        }
    }
    match group {
        Some(Binaries::Engine) => {
            run(cmd.args(["-p", "xtask", "--features", "xtask/bench,xtask/package"]))
        }
        Some(Binaries::Desktop) | None => {
            bundles::with_bundles(workspace, |dir| run(cmd.env(nsh_bundle::DIRECTORY, dir)))
        }
    }
}

pub(crate) fn build(workspace: &Path, group: Option<Binaries>) -> Result<(), String> {
    let dir = xtask::target_dir(workspace).join("release");
    let compile = || compile_binaries(workspace, group);
    let engine = env::var("CAIRN_ENGINE_ARTIFACT")
        .ok()
        .filter(|name| !name.is_empty());
    if let (Some(Binaries::Desktop), Some(name)) = (group, engine) {
        artifacts::prepare_installer(workspace, &dir, &name, compile)?;
    } else {
        compile()?;
    }
    report_store(workspace)?;
    output("directory", &dir.display().to_string())
}

fn output(name: &str, value: &str) -> Result<(), String> {
    if let Some(output) = env::var_os("GITHUB_OUTPUT") {
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(output)
            .map_err(|e| e.to_string())?;
        writeln!(file, "{name}={value}").map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(feature = "package")]
pub(crate) fn release(workspace: &Path, smoke: bool, input: Option<&Path>) -> Result<(), String> {
    if !crate::run_check(workspace, false, false) {
        return Err("release gates failed".to_owned());
    }
    let bin_dir = if let Some(path) = input {
        workspace.join(path)
    } else {
        build(workspace, None)?;
        xtask::target_dir(workspace).join("release")
    };
    xtask::package::run_package_from(workspace, &workspace.join("dist"), &bin_dir, smoke)
        .map_err(|err| err.to_string())?;
    if smoke {
        smoke_release(workspace, &bin_dir)?;
    }
    Ok(())
}

pub(crate) fn smoke_release(workspace: &Path, bin_dir: &Path) -> Result<(), String> {
    run(Command::new("pwsh")
        .current_dir(workspace)
        .args([
            "-NoProfile",
            "-File",
            "scripts/smoke-release.ps1",
            "-BinDir",
        ])
        .arg(bin_dir))
}

#[derive(clap::Args)]
pub(crate) struct Mutants {
    /// Zero-based cargo-mutants shard (K/N)
    #[arg(long)]
    shard: Option<String>,
    #[arg(short, long)]
    jobs: Option<std::num::NonZeroUsize>,
    #[arg(long)]
    in_diff: Option<std::path::PathBuf>,
    #[arg(long)]
    list: bool,
}

impl Mutants {
    pub(crate) fn run(self, workspace: &Path) -> Result<(), String> {
        let home = forge::discover_forge_home(workspace, None).ok_or("Forge unavailable")?;
        let mut command = Command::new("cargo-mutants");
        crate::forge_env::configure(&mut command)?;
        command
            .current_dir(workspace)
            .env_remove("CARGO_TARGET_DIR")
            .env("CARGO", home.join("bin/forge.exe"))
            .args([
                "mutants",
                "--cargo-arg=--locked",
                "-p",
                "cairn-core",
                "-p",
                "cairn-ntfs",
                "--exclude",
                "crates/cairn-ntfs/src/volume.rs",
                "--exclude",
                "crates/cairn-ntfs/src/file_id.rs",
                "--exclude",
                "crates/cairn-ntfs/src/volume_identity.rs",
            ]);
        if let Some(shard) = self.shard {
            command.args(["--shard", &shard, "--sharding", "round-robin"]);
        }
        if let Some(jobs) = self.jobs {
            command.arg("--jobs").arg(jobs.to_string());
        }
        if let Some(diff) = self.in_diff {
            command.arg("--in-diff").arg(diff);
        }
        if self.list {
            command.arg("--list");
        }
        run(&mut command)
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    #[test]
    fn only_the_workload_uses_remote_store_capacity() {
        let output = Command::new("pwsh")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env("DOTNET_PROCESSOR_COUNT", "4")
            .env("FORGE_STORE_S3_BUCKET", "test-bucket")
            .env("FORGE_STORE_S3_READ_ONLY", "true")
            .env_remove("FORGE_JOBS")
            .env_remove("CARGO_BUILD_JOBS")
            .env_remove("FORGE_POWER")
            .args(["-NoProfile", "-Command", r#"
                $ErrorActionPreference = 'Stop'
                $bootstrap = & ./forge-process.ps1 -Bootstrap forge
                if (@($bootstrap.Environment.Keys) -like 'FORGE_STORE_S3_*') { throw 'Remote bootstrap' }
                $task = & ./forge-process.ps1 -Task CairnXtask
                if ($task.Environment.FORGE_STORE_S3_READ_ONLY -ne 'true') { throw 'Read policy lost' }
                if ([int]$task.Environment.FORGE_JOBS -le 4) { throw 'No room for blocking transfers' }
                $env:CARGO_BUILD_JOBS = '2'
                $limited = & ./forge-process.ps1 -Task CairnXtask
                if ($limited.Environment.FORGE_JOBS) { throw 'Replaced caller job limit' }
                Remove-Item Env:CARGO_BUILD_JOBS, Env:FORGE_STORE_S3_BUCKET
                $local = & ./forge-process.ps1 -Task CairnXtask
                if ($local.Environment.FORGE_JOBS) { throw 'Changed local scheduling' }
            "#])
            .output().expect("launch Forge process policy probe");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn native_host_identity_tracks_dependencies_but_not_product_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let output = Command::new("pwsh")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env("TEST_MANIFEST", dir.path().join("app.json"))
            .args(["-NoProfile", "-Command", r#"
                $ErrorActionPreference = 'Stop'
                $app = Get-Content -Raw ../desktop/nsh.json | ConvertFrom-Json -AsHashtable
                function Get-TestKey {
                    ConvertTo-Json $app -Depth 100 | Set-Content -LiteralPath $env:TEST_MANIFEST
                    & ./native-input.ps1 -AppManifest $env:TEST_MANIFEST
                }
                $initial = & ./native-input.ps1
                $app.version = '8.7.6'
                $app.build += 1
                if ((Get-TestKey) -cne $initial) { throw 'Product metadata invalidated the host' }
                $app.dependencies.Remove('cairn-native')
                if ((Get-TestKey) -ceq $initial) { throw 'Changed native dependency reused the host' }
            "#])
            .output().expect("launch native input probe");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn a_mixed_change_always_verifies_code() {
        let output = Command::new("pwsh")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["-NoProfile", "-Command", r#"
                $ErrorActionPreference = 'Stop'
                function Assert-Plan([string[]]$files, [string]$expected) {
                    $plan = & ./changes.ps1 -Paths $files
                    $quality = @($plan[1].Substring(7) | ConvertFrom-Json)
                    $tests = @($plan[2].Substring(6) | ConvertFrom-Json)
                    $desktop = @($plan[3].Substring(8) | ConvertFrom-Json)
                    $stages = ($quality + $tests + $desktop).stage -join ','
                    if (($tests.Count -gt 0) -ne ($plan[0] -eq 'rust=true')) { throw "Rust plan mismatch" }
                    if ($tests.stage -match '^(ui|windows|headless)$') { throw "UI blocks Rust inventory comparison" }
                    if ($desktop.Count) {
                        $hosts = @($desktop | Where-Object host)
                        if (($hosts.host -join ',') -cne 'test,windows-host') { throw "Missing UI host" }
                        if (@($hosts | Where-Object publish -eq 'always').Count -ne 1) { throw "Expected one UI tool cache publisher" }
                        if (@($hosts | Where-Object publish -eq 'rebuilt').Count -ne 1) { throw "Missing cold UI publisher" }
                        if (($hosts.lineage | Sort-Object -Unique).Count -ne 2) { throw "Host graphs share a cache" }
                        foreach ($target in $hosts) {
                            $warm = & ./changes.ps1 -Warmup "nsh-$($target.stage)"
                            if ($warm -cnotcontains "lineage=$($target.lineage)") { throw "Warmup and CI disagree" }
                        }
                    }
                    if ($stages -cne $expected) { throw "$files produced $stages" }
                }
                $full = 'engine-quality,desktop-quality,engine,desktop,headless,windows'
                Assert-Plan @() $full
                $hot = & ./changes.ps1 -Paths @() -HeadlessReady
                $ui = $hot[3].Substring(8) | ConvertFrom-Json
                if (($ui.stage -join ',') -cne 'headless,headless,windows') { throw "Unexpected hot stages" }
                if (($ui.shard -join ',') -cne '1/2,2/2,') { throw "Incomplete partition" }
                if (($ui.publish -join ',') -cne 'always,never,rebuilt') { throw "Duplicate host publisher" }
                Assert-Plan @('docs/a.md', 'README.md') 'docs'
                Assert-Plan @('.github/workflows/forge-warmup.yml') 'automation'
                Assert-Plan @('desktop/tests/a.test.tsx') 'repository,headless,windows,bindings'
                Assert-Plan @('crates/cairn-worker/src/lib.rs') 'engine-quality,desktop-quality,engine,desktop'
                foreach ($path in 'Cargo.lock', 'forge-toolchain.toml', '.github/workflows/ci.yml', 'desktop/App.tsx', 'xtask/src/main.rs', 'unclassified') {
                    Assert-Plan @('README.md', $path) $full
                }
            "#])
            .output().expect("launch plan checks");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

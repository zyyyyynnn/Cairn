// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#[path = "../../crates/cairn-shared/nsh_bundle.rs"]
mod nsh_bundle;

use crate::{forge, run, test_groups::Suite};
use clap::ValueEnum;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum Stage {
    Quality,
    EngineQuality,
    DesktopQuality,
    Engine,
    Desktop,
    Bindings,
    Ui,
    Windows,
    Wrapper,
}

pub(crate) fn classify(paths: &[String]) -> bool {
    !paths.is_empty()
        && paths.iter().all(|path| {
            path.ends_with(".md")
                || [
                    "docs/",
                    ".agents/",
                    ".codegraph/",
                    ".github/ISSUE_TEMPLATE/",
                ]
                .iter()
                .any(|prefix| path.starts_with(prefix))
                || path == "skills-lock.json"
        })
}

pub(crate) fn docs_only(workspace: &Path) -> Result<bool, String> {
    if env::var("GITHUB_EVENT_NAME").as_deref() != Ok("pull_request") {
        return Ok(false);
    }
    let output = Command::new("git")
        .current_dir(workspace)
        .args(["diff", "--name-only", "-z", "HEAD^1", "HEAD", "--"])
        .output()
        .map_err(|err| err.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    Ok(classify(
        &String::from_utf8_lossy(&output.stdout)
            .split_terminator('\0')
            .map(String::from)
            .collect::<Vec<_>>(),
    ))
}

pub(crate) fn reference(workspace: &Path, suite: Suite) -> Result<(), String> {
    let reports = crate::verify::reports(workspace);
    fs::create_dir_all(&reports).map_err(|err| err.to_string())?;
    let name = suite.name();
    let path = reports.join(format!("{name}.json"));
    if docs_only(workspace)? {
        return fs::write(path, r#"{"docs_only":true}"#).map_err(|err| err.to_string());
    }
    let output = fs::File::create(path).map_err(|err| err.to_string())?;
    run(Command::new("cargo")
        .current_dir(workspace)
        .args(["nextest", "list", "--locked", "--message-format", "json"])
        .args(suite.args())
        .stdout(output))
}

fn report_store(workspace: &Path) -> Result<(), String> {
    if env::var_os("FORGE_STORE_S3_BUCKET").is_some_and(|bucket| !bucket.is_empty()) {
        forge::Store::Status.run(workspace)?;
    }
    Ok(())
}

pub(crate) fn verify(workspace: &Path, stage: Stage) -> Result<(), String> {
    verify_stage(workspace, stage)?;
    if !matches!(stage, Stage::Wrapper) {
        report_store(workspace)?;
    }
    Ok(())
}

fn verify_stage(workspace: &Path, stage: Stage) -> Result<(), String> {
    let docs = docs_only(workspace)?;
    if docs && !matches!(stage, Stage::Quality | Stage::EngineQuality) {
        return Ok(());
    }
    match stage {
        Stage::Quality | Stage::EngineQuality => {
            run(Command::new("actionlint").current_dir(workspace))?;
            run(Command::new("zizmor").current_dir(workspace).args([
                "-q",
                "--no-progress",
                "--offline",
                ".github/workflows",
                ".github/actions",
            ]))?;
            if docs {
                return crate::run_check(workspace, true, false)
                    .then_some(())
                    .ok_or_else(|| "documentation gates failed".to_string());
            }
            let suite = matches!(stage, Stage::EngineQuality).then_some(Suite::Engine);
            crate::verify::checks(workspace, suite)?;
            run(Command::new("cargo")
                .current_dir(workspace)
                .args(["deny", "check"]))
        }
        Stage::DesktopQuality => crate::verify::checks(workspace, Some(Suite::Desktop)),
        Stage::Bindings => crate::verify::bindings(workspace),
        Stage::Engine => crate::verify::suite(workspace, Suite::Engine, false),
        Stage::Desktop => crate::verify::suite(workspace, Suite::Desktop, false),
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
        Stage::Windows | Stage::Ui => {
            #[cfg(feature = "desktop-tests")]
            return crate::desktop_runner::DesktopTestArgs::run_ci(
                workspace,
                matches!(stage, Stage::Windows),
            );
            #[cfg(not(feature = "desktop-tests"))]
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

pub(crate) fn build(
    workspace: &Path,
    group: Option<Binaries>,
    benchmark: bool,
) -> Result<(), String> {
    if docs_only(workspace)? {
        output("docs_only", "true")?;
        return Ok(());
    }
    let mut cmd = forge::command(workspace, "build")?;
    cmd.env("FORGE_LAZY_LIBS", "1")
        .args(["--release", "--bins"]);
    let groups: &[Binaries] = match &group {
        Some(set) => std::slice::from_ref(set),
        None => &[Binaries::Engine, Binaries::Desktop],
    };
    for set in groups {
        for package in set.packages() {
            cmd.args(["-p", package]);
        }
    }
    let check = benchmark && !matches!(group, Some(Binaries::Desktop));
    if check {
        cmd.args(["-p", "xtask", "--features", "xtask/bench,xtask/package"]);
    }
    match group {
        Some(Binaries::Engine) => run(&mut cmd)?,
        Some(Binaries::Desktop) | None => build_with_bundles(workspace, &mut cmd)?,
    }
    let dir = xtask::target_dir(workspace).join("release");
    if check {
        run(Command::new(dir.join("CairnXtask.exe"))
            .current_dir(workspace)
            .args(["bench-query", "--check"]))?;
    }
    report_store(workspace)?;
    output("directory", &dir.display().to_string())
}

fn build_with_bundles(workspace: &Path, cmd: &mut Command) -> Result<(), String> {
    let staging = tempfile::tempdir().map_err(|err| err.to_string())?;
    let dir = staging.path();
    let lock = fs::File::create(dir.join(nsh_bundle::LOCK)).map_err(|err| err.to_string())?;
    lock.lock().map_err(|err| err.to_string())?;
    cmd.env(nsh_bundle::DIRECTORY, dir);
    std::thread::scope(|scope| {
        let bundles = scope.spawn(move || {
            let started = std::time::Instant::now();
            let result = nsh_bundle::compile(&workspace.join("desktop"), dir, &["App", "Setup"]);
            drop(lock);
            eprintln!(
                "NSH bundle compilation took {:.2}s",
                started.elapsed().as_secs_f64()
            );
            result
        });
        let binaries = run(cmd);
        bundles
            .join()
            .map_err(|_| "NSH compiler thread panicked")??;
        binaries
    })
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
    if docs_only(workspace)? {
        return Ok(());
    }
    if !crate::run_check(workspace, false, false) {
        return Err("release gates failed".into());
    }
    let bin_dir = if let Some(path) = input {
        workspace.join(path)
    } else {
        build(workspace, None, false)?;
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
        command
            .current_dir(workspace)
            .env_remove("CARGO_TARGET_DIR")
            .env("CARGO", home.join("bin/forge.exe"))
            .env("FORGE_NO_LLVM_FALLBACK", "1")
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
    use super::classify;
    #[test]
    fn a_mixed_change_always_verifies_code() {
        assert!(classify(&["docs/guide.md".into(), "README.md".into()]));
        for path in [
            "Cargo.lock",
            "forge-toolchain.toml",
            ".github/workflows/ci.yml",
            "desktop/App.tsx",
            "xtask/src/main.rs",
        ] {
            assert!(!classify(&["README.md".into(), path.into()]));
        }
        assert!(!classify(&[]));
    }
}

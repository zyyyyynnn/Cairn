// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! NSH must finish linking its shared headless host before concurrent test processes can open it.

use clap::Args;
use std::path::{Path, PathBuf};

#[cfg(windows)]
pub(crate) const NSH_HOST: &str = "CAIRN_NSH_HOST";

#[cfg(windows)]
pub(crate) fn build_host(host: std::ffi::OsString) -> std::process::ExitCode {
    use std::process::{Command, ExitCode};
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut forge = Command::new("forge");
    forge.env_remove(NSH_HOST).env("CARGO", "forge").args(&args);
    for package in companions(&args, &host) {
        forge.arg("-p").arg(package);
    }
    match forge.status() {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("launch Forge for NSH: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(any(windows, test))]
fn companions(args: &[std::ffi::OsString], host: &std::ffi::OsStr) -> Vec<String> {
    let package = args
        .windows(2)
        .find(|pair| pair[0] == "-p")
        .and_then(|pair| pair[1].to_str());
    let Some(name) = package.filter(|name| args[0] == "build" && name.starts_with("nsh-app-"))
    else {
        return Vec::new();
    };
    let targets = ["describe", "test", "windows-host"];
    for target in targets {
        if let Some(prefix) = name.strip_suffix(&format!("-{target}")) {
            return targets
                .into_iter()
                .filter(|other| {
                    *other != target && (host == "all" || (target == "describe" && host == *other))
                })
                .map(|other| format!("{prefix}-{other}"))
                .collect();
        }
    }
    Vec::new()
}

#[derive(Debug, Args, Default)]
pub(crate) struct DesktopTestArgs {
    /// Run model tests, fixtures and synthetic integrations without opening windows
    #[arg(long, conflicts_with_all = ["integration", "windows_smoke", "all"])]
    headless: bool,
    /// Run integration tests against an isolated synthetic Cairn IPC pipe
    #[arg(long, default_value_t = false)]
    integration: bool,
    /// Run Win32 smoke tests in real windows
    #[arg(long, default_value_t = false)]
    windows_smoke: bool,
    /// Run headless fixtures, headless integration tests, and Win32 smoke tests
    #[arg(long, default_value_t = false)]
    all: bool,
    /// Run one deterministic partition of the selected files (I/N, starting at one)
    #[arg(long, value_name = "I/N")]
    shard: Option<Shard>,
    /// Forward --filter to `nsh test`
    #[arg(long, value_name = "PATTERN")]
    filter: Option<String>,
    /// Path to `nsh.exe` (defaults to `nsh` on PATH)
    #[arg(long, value_name = "PATH")]
    nsh: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy)]
struct Shard {
    index: usize,
    total: usize,
}

impl std::str::FromStr for Shard {
    type Err = &'static str;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let error = "expected I/N where 1 <= I <= N";
        let (i, n) = s.split_once('/').ok_or(error)?;
        let index = i.parse().map_err(|_| error)?;
        let total = n.parse().map_err(|_| error)?;
        if !(1..=total).contains(&index) {
            return Err(error);
        }
        Ok(Self { index, total })
    }
}
impl Shard {
    fn contains(self, offset: usize) -> bool {
        offset % self.total == self.index - 1
    }
}

impl DesktopTestArgs {
    pub(crate) fn run_ci(workspace: &Path, windows: bool) -> Result<(), String> {
        Self {
            windows_smoke: windows,
            all: !windows,
            ..Self::default()
        }
        .run(workspace)
    }

    pub(crate) fn run(self, workspace: &Path) -> Result<(), String> {
        #[cfg(not(windows))]
        {
            let _ = (self, workspace);
            Err("desktop tests require Windows".into())
        }
        #[cfg(windows)]
        {
            windows_runner::run(self, workspace)
        }
    }
}

#[cfg(windows)]
mod windows_runner {
    use super::DesktopTestArgs;
    use super::synthetic_pipe::SyntheticPipe;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    #[derive(Clone, Copy)]
    enum Suite {
        Fixture,
        Integration,
        Windows,
    }

    struct TestFile {
        path: PathBuf,
        suite: Suite,
    }

    pub(super) fn run(args: DesktopTestArgs, workspace: &Path) -> Result<(), String> {
        let desktop = workspace.join("desktop");
        let tests = desktop.join("tests");
        let mut headless = Vec::new();
        let fixtures = args.all || (!args.integration && !args.windows_smoke);
        if fixtures {
            headless.extend(collect_test_files(&tests.join("model"), Suite::Fixture)?);
        }
        if args.all || args.headless || args.integration {
            headless.extend(collect_test_files(
                &tests.join("integration"),
                Suite::Integration,
            )?);
        }
        if fixtures {
            headless.extend(collect_test_files(&tests, Suite::Fixture)?);
        }
        let mut windows = if args.all || args.windows_smoke {
            collect_test_files(&tests.join("windows"), Suite::Windows)?
        } else {
            Vec::new()
        };
        if let Some(shard) = args.shard {
            let mut offset = 0;
            let mut select = |_: &TestFile| {
                let keep = shard.contains(offset);
                offset += 1;
                keep
            };
            headless.retain(&mut select);
            windows.retain(select);
            if headless.is_empty() && windows.is_empty() {
                return Err("desktop shard has no files".into());
            }
        }
        let hosts = match (headless.is_empty(), windows.is_empty()) {
            (false, false) => "all",
            (true, _) => "windows-host",
            _ => "test",
        };
        NshRunner {
            nsh: args.nsh.as_deref().unwrap_or(Path::new("nsh")),
            desktop: &desktop,
            filter: args.filter.as_deref(),
            hosts,
        }
        .run(&headless, &windows)
    }

    fn collect_test_files(dir: &Path, suite: Suite) -> Result<Vec<TestFile>, String> {
        let mut files = Vec::new();
        for entry in std::fs::read_dir(dir).map_err(|err| format!("{}: {err}", dir.display()))? {
            let entry = entry.map_err(|err| format!("{}: {err}", dir.display()))?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".test.ts") || name.ends_with(".test.tsx") {
                files.push(path);
            }
        }
        files.sort();
        if files.is_empty() {
            return Err(format!("no test files found under {}", dir.display()));
        }
        Ok(files
            .into_iter()
            .map(|path| TestFile { path, suite })
            .collect())
    }

    struct NshRunner<'a> {
        nsh: &'a Path,
        desktop: &'a Path,
        filter: Option<&'a str>,
        hosts: &'static str,
    }

    impl NshRunner<'_> {
        fn run(&self, headless: &[TestFile], windows: &[TestFile]) -> Result<(), String> {
            let Some((bootstrap, pending)) = headless.split_first() else {
                return self.run_windows(windows);
            };
            self.run_test(bootstrap)?;
            let workers = thread::available_parallelism()
                .map_err(|err| format!("determine desktop test parallelism: {err}"))?
                .get()
                .saturating_mul(2)
                .min(6)
                .min(pending.len() + usize::from(!windows.is_empty()));
            let next = AtomicUsize::new(0);
            let drain = || -> Result<(), String> {
                while let Some(test) = pending.get(next.fetch_add(1, Ordering::Relaxed)) {
                    self.run_test(test)?;
                }
                Ok(())
            };
            thread::scope(|scope| {
                let handles: Vec<_> = (1..workers).map(|_| scope.spawn(drain)).collect();
                self.run_windows(windows)?;
                drain()?;
                for handle in handles {
                    handle
                        .join()
                        .map_err(|_| "desktop test worker panicked")??;
                }
                Ok(())
            })
        }

        fn run_windows(&self, windows: &[TestFile]) -> Result<(), String> {
            for test in windows {
                self.run_test(test)?;
            }
            Ok(())
        }

        fn run_test(&self, test: &TestFile) -> Result<(), String> {
            let path = &test.path;
            let pipe = match test.suite {
                Suite::Fixture => None,
                Suite::Integration | Suite::Windows => Some(SyntheticPipe::start()?),
            };
            let mut command = Command::new(self.nsh);
            command
                .current_dir(self.desktop)
                .arg("test")
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit());
            let xtask = std::env::current_exe().map_err(|err| err.to_string())?;
            command
                .env("CARGO", xtask)
                .env(super::NSH_HOST, self.hosts)
                .env_remove("CARGO_TARGET_DIR");
            if matches!(test.suite, Suite::Windows) {
                command.args(["--target", "windows"]);
            }
            if let Some(filter) = self.filter {
                command.args(["--filter", filter]);
            }
            if let Some(service) = &pipe {
                command.env("CAIRN_TEST_PIPE", service.name());
            } else {
                command.env_remove("CAIRN_TEST_PIPE");
            }
            let status = command.status().map_err(|err| {
                format!("run {} test {}: {err}", self.nsh.display(), path.display())
            })?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("nsh test {} failed with {status}", path.display()))
            }
        }
    }
}

#[cfg(windows)]
mod synthetic_pipe;

#[cfg(test)]
mod tests {
    use super::Shard;
    #[test]
    fn shared_hosts_keep_one_feature_graph_for_every_nsh_request() {
        let select = |command: &str, host: &str| {
            let args: Vec<_> = command.split_whitespace().map(Into::into).collect();
            super::companions(&args, std::ffi::OsStr::new(host))
        };
        for target in ["test", "describe", "windows-host"] {
            let package = format!("nsh-app-x-abc-{target}");
            let mut packages = select(
                &format!("build --manifest-path Cargo.toml -p {package}"),
                "all",
            );
            packages.push(package);
            packages.sort();
            assert_eq!(
                packages,
                [
                    "nsh-app-x-abc-describe",
                    "nsh-app-x-abc-test",
                    "nsh-app-x-abc-windows-host"
                ]
            );
        }
        assert_eq!(
            select("build -p nsh-app-x-describe", "test"),
            ["nsh-app-x-test"]
        );
        assert!(select("build -p nsh-app-x-windows-host", "windows-host").is_empty());
        for command in [
            "tree -p nsh-app-x-describe",
            "metadata --format-version 1",
            "build -p another-describe",
        ] {
            assert!(select(command, "all").is_empty());
        }
    }
    #[test]
    fn shards_cover_each_file_once() {
        for n in 1..=11 {
            let partitions: Vec<Shard> = (1..=n)
                .map(|i| format!("{i}/{n}").parse().unwrap())
                .collect();
            for offset in 0..31 {
                assert_eq!(partitions.iter().filter(|s| s.contains(offset)).count(), 1);
            }
        }
        for invalid in ["0/2", "1/0", "3/2", "2", "2/3/4"] {
            assert!(invalid.parse::<Shard>().is_err());
        }
    }
}

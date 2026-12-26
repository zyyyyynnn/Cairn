// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! NSH must finish linking its shared headless host before concurrent test processes can open it.

use clap::Args;
use std::path::{Path, PathBuf};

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
    pub(crate) fn all() -> Self {
        Self {
            all: true,
            ..Self::default()
        }
    }

    pub(crate) fn headless() -> Self {
        Self {
            headless: true,
            ..Self::default()
        }
    }

    pub(crate) fn windows() -> Self {
        Self {
            windows_smoke: true,
            ..Self::default()
        }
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
    use crate::nsh_hosts::Hosts;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum Suite {
        Fixture,
        Integration,
        Windows,
    }

    #[derive(Debug)]
    pub(super) struct TestFile {
        pub(super) path: PathBuf,
        pub(super) suite: Suite,
        pub(super) size: u64,
    }

    pub(super) fn order_headless(mut files: Vec<TestFile>) -> Vec<TestFile> {
        let bootstrap_idx = files
            .iter()
            .enumerate()
            .filter(|(_, file)| file.suite == Suite::Fixture)
            .min_by(|(_, left), (_, right)| {
                left.size
                    .cmp(&right.size)
                    .then_with(|| left.path.cmp(&right.path))
            })
            .map(|(idx, _)| idx);
        let bootstrap = bootstrap_idx.map(|idx| files.remove(idx));
        files.sort_by(|left, right| {
            let rank = |suite| match suite {
                Suite::Integration => 0u8,
                Suite::Fixture => 1u8,
                Suite::Windows => 2u8,
            };
            rank(left.suite)
                .cmp(&rank(right.suite))
                .then_with(|| right.size.cmp(&left.size))
                .then_with(|| left.path.cmp(&right.path))
        });
        if let Some(first) = bootstrap {
            files.insert(0, first);
        }
        files
    }

    pub(super) fn run(args: DesktopTestArgs, workspace: &Path) -> Result<(), String> {
        let desktop = workspace.join("desktop");
        crate::nsh_hosts::prepare(&desktop, "rust")?;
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
        let mut headless = order_headless(headless);
        let mut windows = if args.all || args.windows_smoke {
            let mut items = collect_test_files(&tests.join("windows"), Suite::Windows)?;
            items.sort_by(|left, right| {
                right
                    .size
                    .cmp(&left.size)
                    .then_with(|| left.path.cmp(&right.path))
            });
            items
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
        NshRunner {
            hosts: match (headless.is_empty(), windows.is_empty()) {
                (false, false) => Hosts::All,
                (true, _) => Hosts::Windows,
                (_, true) => Hosts::Headless,
            },
            nsh: args.nsh.as_deref().unwrap_or(Path::new("nsh")),
            desktop: &desktop,
            filter: args.filter.as_deref(),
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
                let size = entry
                    .metadata()
                    .map_err(|err| format!("{}: {err}", path.display()))?
                    .len();
                files.push(TestFile { path, suite, size });
            }
        }
        files.sort_by(|left, right| left.path.cmp(&right.path));
        if files.is_empty() {
            return Err(format!("no test files found under {}", dir.display()));
        }
        Ok(files)
    }

    struct NshRunner<'a> {
        hosts: Hosts,
        nsh: &'a Path,
        desktop: &'a Path,
        filter: Option<&'a str>,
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
            self.hosts.configure(&mut command)?;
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

    #[cfg(windows)]
    #[test]
    fn headless_scheduling_bootstraps_smallest_fixture_then_runs_longest_integrations_first() {
        use super::windows_runner::{Suite, TestFile, order_headless};
        use std::path::PathBuf;
        let ordered = order_headless(vec![
            TestFile {
                path: PathBuf::from("tests/model/big.test.tsx"),
                suite: Suite::Fixture,
                size: 20_000,
            },
            TestFile {
                path: PathBuf::from("tests/model/tiny.test.tsx"),
                suite: Suite::Fixture,
                size: 400,
            },
            TestFile {
                path: PathBuf::from("tests/integration/short.test.tsx"),
                suite: Suite::Integration,
                size: 4_000,
            },
            TestFile {
                path: PathBuf::from("tests/integration/long.test.tsx"),
                suite: Suite::Integration,
                size: 9_000,
            },
            TestFile {
                path: PathBuf::from("tests/about.test.tsx"),
                suite: Suite::Fixture,
                size: 15_000,
            },
        ]);
        let names: Vec<_> = ordered
            .iter()
            .map(|file| file.path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            vec![
                "tests/model/tiny.test.tsx",
                "tests/integration/long.test.tsx",
                "tests/integration/short.test.tsx",
                "tests/model/big.test.tsx",
                "tests/about.test.tsx",
            ]
        );
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Fast tiered Native Shell desktop test runner with an isolated synthetic IPC service.

use clap::Args;
use std::path::{Path, PathBuf};

#[derive(Debug, Args)]
pub(crate) struct DesktopTestArgs {
    /// Run integration tests against an isolated synthetic Cairn IPC pipe
    #[arg(long, default_value_t = false)]
    integration: bool,
    /// Run the minimal Win32 real-window smoke test suite (--target windows)
    #[arg(long, default_value_t = false)]
    windows_smoke: bool,
    /// Run headless fixtures, headless integration tests, and Win32 smoke tests
    #[arg(long, default_value_t = false)]
    all: bool,
    /// Forward --filter to `nsh test`
    #[arg(long, value_name = "PATTERN")]
    filter: Option<String>,
    /// Path to `nsh.exe` (defaults to `nsh` on PATH)
    #[arg(long, value_name = "PATH")]
    nsh: Option<PathBuf>,
}

impl DesktopTestArgs {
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

    const FIXTURE_CARGO_ENVS: &[(&str, &str)] = &[
        ("CARGO_PROFILE_DEV_PACKAGE_QUICKJS_JIT_SYS_OPT_LEVEL", "0"),
        ("CARGO_PROFILE_DEV_PACKAGE_QUICKJS_JIT_SYS_DEBUG", "0"),
        ("CARGO_PROFILE_DEV_PACKAGE_TAFFY_OPT_LEVEL", "0"),
        ("CARGO_PROFILE_DEV_PACKAGE_TAFFY_DEBUG", "0"),
    ];

    pub(super) fn run(args: DesktopTestArgs, workspace: &Path) -> Result<(), String> {
        let desktop = workspace.join("desktop");
        let nsh = args.nsh.unwrap_or_else(|| PathBuf::from("nsh"));
        let run_fixtures = args.all || (!args.integration && !args.windows_smoke);
        let run_integration = args.all || args.integration;
        let run_smoke = args.all || args.windows_smoke;
        let filter = args.filter.as_deref();

        if run_fixtures {
            let fixtures = collect_test_files(&desktop.join("tests"))?;
            NshRunner {
                nsh: &nsh,
                desktop: &desktop,
                target: None,
                pipe_name: None,
                filter,
            }
            .run(&fixtures)?;
        }

        if run_integration || run_smoke {
            let pipe = SyntheticPipe::start()?;
            if run_integration {
                let integration = collect_test_files(&desktop.join("tests/integration"))?;
                NshRunner {
                    nsh: &nsh,
                    desktop: &desktop,
                    target: None,
                    pipe_name: Some(pipe.name()),
                    filter,
                }
                .run(&integration)?;
            }
            if run_smoke {
                let smoke = collect_test_files(&desktop.join("tests/windows"))?;
                NshRunner {
                    nsh: &nsh,
                    desktop: &desktop,
                    target: Some("windows"),
                    pipe_name: Some(pipe.name()),
                    filter,
                }
                .run(&smoke)?;
            }
        }

        Ok(())
    }

    fn collect_test_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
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
        Ok(files)
    }

    struct NshRunner<'a> {
        nsh: &'a Path,
        desktop: &'a Path,
        target: Option<&'a str>,
        pipe_name: Option<&'a str>,
        filter: Option<&'a str>,
    }

    impl NshRunner<'_> {
        fn run(&self, files: &[PathBuf]) -> Result<(), String> {
            for file in files {
                self.run_file(file)?;
            }
            Ok(())
        }

        fn run_file(&self, path: &Path) -> Result<(), String> {
            let mut command = Command::new(self.nsh);
            command
                .current_dir(self.desktop)
                .arg("test")
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit());
            for (key, value) in FIXTURE_CARGO_ENVS {
                command.env(key, value);
            }
            if let Some(target) = self.target {
                command.args(["--target", target]);
            }
            if let Some(filter) = self.filter {
                command.args(["--filter", filter]);
            }
            if let Some(pipe_name) = self.pipe_name {
                command.env("CAIRN_TEST_PIPE", pipe_name);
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

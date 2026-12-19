// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::env::Runtime;
use std::io;
use std::process::{Command, ExitCode};

fn run_stats(runtime: &Runtime) {
    if runtime.get("CAIRN_CACHE_SCCACHE_ENABLED") != Some("true") {
        return;
    }
    let names: &[&str] = if runtime.is_windows() {
        &["sccache", "sccache.exe"]
    } else {
        &["sccache"]
    };
    for name in names {
        match Command::new(name).arg("--show-stats").status() {
            Ok(status) if status.success() => break,
            Ok(status) => {
                runtime.warn(&format!("sccache --show-stats exited with {status}"));
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                runtime.warn(&format!("sccache stats unavailable: {error}"));
                break;
            }
        }
    }
}

pub(crate) fn run_cli() -> ExitCode {
    let runtime = Runtime::process();
    run_stats(&runtime);
    ExitCode::SUCCESS
}

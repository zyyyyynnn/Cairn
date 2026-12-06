// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Structured command output for terminals, pipes, and GitHub Actions.

use std::env;
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::time::{Duration, Instant};

const RESET: &str = "\x1b[0m";
const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const CYAN: &str = "\x1b[36m";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OutputMode {
    GitHubActions,
    Terminal,
    Plain,
}

impl OutputMode {
    pub(crate) fn from_env() -> Self {
        Self::from_values(
            env::var("GITHUB_ACTIONS").ok().as_deref(),
            env::var("NO_COLOR").ok().as_deref(),
            env::var("CLICOLOR_FORCE").ok().as_deref(),
            io::stdout().is_terminal(),
        )
    }

    fn from_values(
        github_actions: Option<&str>,
        no_color: Option<&str>,
        clicolor_force: Option<&str>,
        is_terminal: bool,
    ) -> Self {
        if github_actions == Some("true") {
            Self::GitHubActions
        } else if no_color.is_some_and(|value| !value.is_empty()) {
            Self::Plain
        } else if is_terminal
            || clicolor_force.is_some_and(|value| !value.is_empty() && value != "0")
        {
            Self::Terminal
        } else {
            Self::Plain
        }
    }

    pub(crate) fn cargo_color_arg(self) -> &'static str {
        match self {
            Self::GitHubActions | Self::Terminal => "always",
            Self::Plain => "never",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StepStatus {
    Pass,
    Fail,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StepRecord {
    pub(crate) name: String,
    pub(crate) status: StepStatus,
    pub(crate) elapsed: Duration,
}

pub(crate) struct StepRunner {
    mode: OutputMode,
    total: usize,
    records: Vec<StepRecord>,
    started: Instant,
}

impl StepRunner {
    pub(crate) fn new(mode: OutputMode, total: usize) -> Self {
        Self {
            mode,
            total,
            records: Vec::with_capacity(total),
            started: Instant::now(),
        }
    }

    pub(crate) fn run_step<F>(&mut self, name: &str, action: F) -> Result<(), String>
    where
        F: FnOnce() -> Result<(), String>,
    {
        let index = self.records.len() + 1;
        self.open_step(name, index);
        let started = Instant::now();
        let result = action();
        let elapsed = started.elapsed();
        self.finish_step(name, elapsed, &result);
        result
    }

    pub(crate) fn record_completed_step(
        &mut self,
        name: &str,
        elapsed: Duration,
        result: &Result<String, String>,
    ) {
        let index = self.records.len() + 1;
        self.open_step(name, index);
        let mapped = match result {
            Ok(summary) => {
                if !summary.is_empty() {
                    let _ = writeln!(io::stdout(), "{summary}");
                }
                Ok(())
            }
            Err(error) => Err(error.clone()),
        };
        self.finish_step(name, elapsed, &mapped);
    }

    fn finish_step(&mut self, name: &str, elapsed: Duration, result: &Result<(), String>) {
        let status = if result.is_ok() {
            StepStatus::Pass
        } else {
            StepStatus::Fail
        };

        if let Err(error) = result {
            let _ = writeln!(io::stderr(), "{error}");
            let _ = io::stderr().flush();
            if self.mode == OutputMode::GitHubActions {
                let title = escape_workflow(name, true);
                let message = escape_workflow(error, false);
                let _ = writeln!(io::stderr(), "::error title={title}::{message}");
                let _ = io::stderr().flush();
            }
        }

        let _ = io::stdout().flush();
        let _ = io::stderr().flush();
        self.close_step();
        self.records.push(StepRecord {
            name: name.to_string(),
            status,
            elapsed,
        });
    }

    pub(crate) fn finish(self) -> Result<(), String> {
        let total_elapsed = self.started.elapsed();
        let summary = render_summary(
            &self.records,
            total_elapsed,
            self.mode == OutputMode::Terminal,
        );
        let _ = write!(io::stdout(), "{summary}");
        let _ = io::stdout().flush();

        let mut failures: Vec<String> = self
            .records
            .iter()
            .filter(|record| record.status == StepStatus::Fail)
            .map(|record| record.name.clone())
            .collect();

        if self.mode == OutputMode::GitHubActions
            && let Some(path) = env::var_os("GITHUB_STEP_SUMMARY").filter(|value| !value.is_empty())
            && let Err(error) =
                append_markdown_summary(Path::new(&path), &self.records, total_elapsed)
        {
            failures.push(format!("could not write GITHUB_STEP_SUMMARY: {error}"));
        }

        if failures.is_empty() {
            Ok(())
        } else {
            Err(format!("failed steps: {}", failures.join(", ")))
        }
    }

    fn open_step(&self, name: &str, index: usize) {
        match self.mode {
            OutputMode::GitHubActions => {
                let name = escape_workflow(name, false);
                let _ = writeln!(io::stdout(), "::group::[{index}/{}] {name}", self.total);
            }
            OutputMode::Terminal => {
                let heading = colorize(&format!("==> [{index}/{}] {name}", self.total), CYAN, true);
                let _ = writeln!(io::stdout(), "{heading}");
            }
            OutputMode::Plain => {
                let _ = writeln!(io::stdout(), "==> [{index}/{}] {name}", self.total);
            }
        }
        let _ = io::stdout().flush();
    }

    fn close_step(&self) {
        if self.mode == OutputMode::GitHubActions {
            let _ = writeln!(io::stdout(), "::endgroup::");
            let _ = io::stdout().flush();
        }
    }
}

fn colorize(text: &str, color: &str, enabled: bool) -> String {
    if enabled {
        format!("{color}{text}{RESET}")
    } else {
        text.to_string()
    }
}

fn format_duration(duration: Duration) -> String {
    if duration < Duration::from_secs(1) {
        format!("{}ms", duration.as_millis())
    } else {
        format!("{:.2}s", duration.as_secs_f64())
    }
}

fn render_summary(records: &[StepRecord], total_elapsed: Duration, color: bool) -> String {
    let name_width = records
        .iter()
        .map(|record| record.name.len())
        .max()
        .unwrap_or(4)
        .max(4);
    let duration_width = records
        .iter()
        .map(|record| format_duration(record.elapsed).len())
        .max()
        .unwrap_or(7)
        .max(7);
    let rule = "-".repeat(name_width + duration_width + 10);
    let mut out = String::new();
    let _ = writeln!(out, "{rule}");
    let _ = writeln!(
        out,
        "{:<6}  {:<name_width$}  {:>duration_width$}",
        "STATUS", "NAME", "ELAPSED"
    );
    for record in records {
        let status = match record.status {
            StepStatus::Pass => colorize("PASS", GREEN, color),
            StepStatus::Fail => colorize("FAIL", RED, color),
        };
        let status = format!("{status}    ");
        let _ = writeln!(
            out,
            "{status}{:<name_width$}  {:>duration_width$}",
            record.name,
            format_duration(record.elapsed)
        );
    }
    let passed = records
        .iter()
        .filter(|record| record.status == StepStatus::Pass)
        .count();
    let failed = records.len() - passed;
    let _ = writeln!(out, "{rule}");
    let _ = writeln!(
        out,
        "TOTAL {passed} passed, {failed} failed, {}",
        format_duration(total_elapsed)
    );
    out
}

fn render_markdown_summary(records: &[StepRecord], total_elapsed: Duration) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "## Cairn xtask summary");
    let _ = writeln!(out);
    let _ = writeln!(out, "| Result | Name | Elapsed |");
    let _ = writeln!(out, "| --- | --- | ---: |");
    for record in records {
        let status = match record.status {
            StepStatus::Pass => "PASS",
            StepStatus::Fail => "FAIL",
        };
        let name = escape_markdown(&record.name);
        let _ = writeln!(
            out,
            "| {status} | {name} | {} |",
            format_duration(record.elapsed)
        );
    }
    let passed = records
        .iter()
        .filter(|record| record.status == StepStatus::Pass)
        .count();
    let failed = records.len() - passed;
    let _ = writeln!(
        out,
        "| **TOTAL** | **{passed} passed, {failed} failed** | **{}** |",
        format_duration(total_elapsed)
    );
    let _ = writeln!(out);
    out
}

fn append_markdown_summary(
    path: &Path,
    records: &[StepRecord],
    total_elapsed: Duration,
) -> io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(render_markdown_summary(records, total_elapsed).as_bytes())
}

fn escape_markdown(value: &str) -> String {
    value.replace(['\r', '\n'], " ").replace('|', "\\|")
}

fn escape_workflow(value: &str, title: bool) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '%' => escaped.push_str("%25"),
            '\r' => escaped.push_str("%0D"),
            '\n' => escaped.push_str("%0A"),
            ':' if title => escaped.push_str("%3A"),
            ',' if title => escaped.push_str("%2C"),
            _ => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(name: &str, status: StepStatus, elapsed: Duration) -> StepRecord {
        StepRecord {
            name: name.to_string(),
            status,
            elapsed,
        }
    }

    #[test]
    fn duration_formatting_uses_milliseconds_below_one_second() {
        assert_eq!(format_duration(Duration::from_millis(42)), "42ms");
        assert_eq!(format_duration(Duration::from_millis(999)), "999ms");
        assert_eq!(format_duration(Duration::from_millis(1_840)), "1.84s");
    }

    fn strip_ansi(value: &str) -> String {
        let mut out = String::with_capacity(value.len());
        let mut chars = value.chars();
        while let Some(character) = chars.next() {
            if character != '\x1b' {
                out.push(character);
                continue;
            }
            if chars.next() == Some('[') {
                for code in chars.by_ref() {
                    if code.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        }
        out
    }

    #[test]
    fn summary_rows_align_names_and_elapsed_values() {
        let records = vec![
            record("i18n", StepStatus::Pass, Duration::from_millis(42)),
            record(
                "documentation",
                StepStatus::Fail,
                Duration::from_millis(1_840),
            ),
        ];
        let summary = render_summary(&records, Duration::from_millis(1_900), false);
        let colored = render_summary(&records, Duration::from_millis(1_900), true);
        assert!(!summary.contains('\x1b'));
        assert!(colored.contains('\x1b'));
        assert_eq!(strip_ansi(&colored), summary);

        let lines: Vec<&str> = summary.lines().collect();
        let rule = lines[0];
        let header = lines[1];
        let rows = &lines[2..4];
        let duration_width = records
            .iter()
            .map(|record| format_duration(record.elapsed).len())
            .max()
            .unwrap_or(7)
            .max(7);
        let name_start = header.find("NAME").expect("name header");
        let elapsed_start = header.find("ELAPSED").expect("elapsed header");

        assert_eq!(rule.len(), header.len());
        assert_eq!(lines[4], rule);
        for (row, record) in rows.iter().zip(&records) {
            assert_eq!(row.len(), header.len());
            assert_eq!(row.find(&record.name), Some(name_start));
            assert_eq!(row.len() - duration_width, elapsed_start);
            assert!(row.ends_with(&format_duration(record.elapsed)));
        }
        assert!(summary.contains("TOTAL 1 passed, 1 failed, 1.90s"));
    }

    #[test]
    fn markdown_summary_renders_status_totals_and_escapes_names() {
        let records = vec![
            record("i18n", StepStatus::Pass, Duration::from_millis(42)),
            record("docs|extra", StepStatus::Fail, Duration::from_millis(1_840)),
        ];
        let summary = render_markdown_summary(&records, Duration::from_millis(1_900));
        assert!(summary.contains("| PASS | i18n | 42ms |"));
        assert!(summary.contains("| FAIL | docs\\|extra | 1.84s |"));
        assert!(summary.contains("| **TOTAL** | **1 passed, 1 failed** | **1.90s** |"));
    }

    #[test]
    fn output_mode_priority_matches_the_contract() {
        assert_eq!(
            OutputMode::from_values(Some("true"), Some("1"), Some("1"), false),
            OutputMode::GitHubActions
        );
        assert_eq!(
            OutputMode::from_values(None, Some("1"), Some("1"), true),
            OutputMode::Plain
        );
        assert_eq!(
            OutputMode::from_values(None, Some(""), Some("1"), false),
            OutputMode::Terminal
        );
        assert_eq!(
            OutputMode::from_values(None, None, Some("0"), true),
            OutputMode::Terminal
        );
        assert_eq!(
            OutputMode::from_values(None, None, Some("0"), false),
            OutputMode::Plain
        );
        assert_eq!(
            OutputMode::from_values(None, None, None, false),
            OutputMode::Plain
        );
    }

    #[test]
    fn cargo_color_tracks_the_output_mode() {
        assert_eq!(OutputMode::GitHubActions.cargo_color_arg(), "always");
        assert_eq!(OutputMode::Terminal.cargo_color_arg(), "always");
        assert_eq!(OutputMode::Plain.cargo_color_arg(), "never");
    }

    #[test]
    fn workflow_errors_escape_properties_newlines_and_title_separators() {
        assert_eq!(
            escape_workflow("name:one,two%\r\nnext", true),
            "name%3Aone%2Ctwo%25%0D%0Anext"
        );
        assert_eq!(
            escape_workflow("name:one,two%\r\nnext", false),
            "name:one,two%25%0D%0Anext"
        );
    }
}

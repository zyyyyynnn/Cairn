// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step telemetry, failure diagnostic formatting, and GitHub Actions summary reporting.

use super::{
    COL_GAP, Cell, OutputMode, Table, TableFooter, Tone, char_display_width, clean_path,
    display_width, format_duration, paint, plural, print_section, print_title, print_warning,
};
use std::env;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, Instant};

const MAX_FAILURE_PREVIEW_WIDTH: usize = 72;

/// Execution outcome of a tracked step or repository gate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StepStatus {
    /// Completed without errors.
    Pass,
    /// Returned an error.
    Fail,
}

/// Recorded telemetry for a completed step or repository gate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StepRecord {
    /// Short stable identifier for the step or gate.
    pub name: String,
    /// Pass or fail outcome.
    pub status: StepStatus,
    /// Measured step execution duration.
    pub elapsed: Duration,
    /// Concise single-line outcome detail shown in the summary table.
    pub summary: String,
    /// Optional command to re-run only this failed step.
    pub repro: Option<String>,
    /// Optional full error details shown in the failure footer.
    pub error: Option<String>,
}

/// Prints a formatted multi-line failure block for standalone commands without debug escaping.
pub fn print_command_failure(mode: OutputMode, command: &str, error: &str) {
    let _ = io::stdout().flush();
    let block = render_command_failure(mode, command, error);
    let _ = write!(io::stderr(), "{block}");
    let _ = io::stderr().flush();
    if mode == OutputMode::GitHubActions {
        emit_gha_error(&mut io::stderr(), command, error);
    }
}

fn render_command_failure(mode: OutputMode, command: &str, error: &str) -> String {
    let tag = paint(mode, Tone::Fail, "FAIL");
    let label = paint(mode, Tone::Bold, command);
    let rail = mode.rail();
    let mut out = String::new();
    let _ = writeln!(out, "{tag}{COL_GAP}{label}");
    for line in error.lines() {
        if line.is_empty() {
            let _ = writeln!(out, "  {rail}");
        } else {
            let _ = writeln!(out, "  {rail} {line}");
        }
    }
    out
}

/// Strips redundant workspace root path prefixes from diagnostic lines for concise display.
pub fn strip_workspace_prefix(error: &str, workspace: &Path) -> String {
    let mut bases = Vec::new();
    let mut push_base = |raw: String| {
        let trimmed = raw.trim_end_matches(['\\', '/']);
        if trimmed.is_empty() || trimmed == "." {
            return;
        }
        let native = trimmed.to_string();
        let slash = trimmed.replace('\\', "/");
        if !bases.contains(&native) {
            bases.push(native);
        }
        if !bases.contains(&slash) {
            bases.push(slash);
        }
    };

    push_base(workspace.display().to_string());
    push_base(clean_path(workspace));
    if let Ok(canon) = fs::canonicalize(workspace) {
        let canon_str = canon.display().to_string();
        if let Some(stripped) = canon_str.strip_prefix(r"\\?\") {
            push_base(stripped.to_string());
        }
        push_base(canon_str);
    }
    bases.sort_by_key(|b| std::cmp::Reverse(b.len()));

    let mut out = error.to_string();
    for base in &bases {
        out = out
            .replace(&format!("{base}\\"), "")
            .replace(&format!("{base}/"), "");
        let escaped = base.replace('\\', "\\\\");
        out = out.replace(&format!("{escaped}\\\\"), "");
    }
    out
}

/// Condenses a multi-line or overly wide error into a single bounded table preview cell.
pub fn summarize_error_for_table(error: &str) -> String {
    let mut lines = error.lines().map(str::trim).filter(|line| !line.is_empty());
    let Some(first) = lines.next() else {
        return "failed".to_string();
    };
    let rest = lines.count();
    if rest == 0 {
        return truncate_display_width(first, MAX_FAILURE_PREVIEW_WIDTH);
    }

    let head = first.trim_end_matches([':', '.']).trim_end();
    if let Some(normalized) = normalize_counted_headline(head) {
        return truncate_display_width(&normalized, MAX_FAILURE_PREVIEW_WIDTH);
    }
    let suffix = format!(" ({rest})");
    let max_head = MAX_FAILURE_PREVIEW_WIDTH.saturating_sub(display_width(&suffix));
    format!("{}{suffix}", truncate_display_width(head, max_head))
}

fn normalize_counted_headline(head: &str) -> Option<String> {
    let (digits, _) = head.split_once(' ')?;
    let count: usize = digits.parse().ok()?;
    if head.contains("(s)") {
        let replacement = if count == 1 { "" } else { "s" };
        Some(head.replace("(s)", replacement))
    } else {
        Some(head.to_string())
    }
}

fn truncate_display_width(text: &str, max_width: usize) -> String {
    if display_width(text) <= max_width {
        return text.to_string();
    }
    if max_width <= 3 {
        return ".".repeat(max_width);
    }
    let limit = max_width - 3;
    let mut width = 0usize;
    let mut end = 0usize;
    for (idx, ch) in text.char_indices() {
        let w = char_display_width(ch);
        if width + w > limit {
            break;
        }
        width += w;
        end = idx + ch.len_utf8();
    }
    format!("{}...", text[..end].trim_end())
}

/// Streaming multi-step runner used by `cargo xtask verify`.
pub struct StepRunner {
    mode: OutputMode,
    total: usize,
    records: Vec<StepRecord>,
    started: Instant,
}

impl StepRunner {
    /// Creates a runner expecting `total` sequential or pre-collected steps.
    pub fn new(mode: OutputMode, total: usize) -> Self {
        Self {
            mode,
            total,
            records: Vec::with_capacity(total),
            started: Instant::now(),
        }
    }

    /// Runs a live step, wrapping output in a section heading or GitHub Actions group.
    pub fn run_step<F>(
        &mut self,
        name: &str,
        detail_on_pass: &str,
        repro: Option<String>,
        action: F,
    ) -> Result<(), String>
    where
        F: FnOnce() -> Result<(), String>,
    {
        let index = self.records.len() + 1;
        self.open_step(name, index);
        let started = Instant::now();
        let result = action();
        self.finish_step(name, started.elapsed(), detail_on_pass, repro, &result);
        result
    }

    /// Records a step whose work already completed in parallel and emits a concise stage report.
    pub fn record_completed_step(
        &mut self,
        name: &str,
        elapsed: Duration,
        detail_on_pass: &str,
        repro: Option<String>,
        result: &Result<String, String>,
    ) {
        let index = self.records.len() + 1;
        let has_body = result.as_ref().is_ok_and(|body| !body.trim().is_empty());
        if result.is_ok() && !has_body && self.mode != OutputMode::GitHubActions {
            let step_tag = paint(
                self.mode,
                Tone::Accent,
                &format!("[{index}/{}] {name}", self.total),
            );
            let status = paint(self.mode, Tone::Pass, "PASS");
            let meta = paint(
                self.mode,
                Tone::Dim,
                &format!("{}  {detail_on_pass}", format_duration(elapsed)),
            );
            let _ = writeln!(io::stdout(), "  {step_tag}{COL_GAP}{status}{COL_GAP}{meta}");
            let _ = io::stdout().flush();
            self.records.push(StepRecord {
                name: name.to_string(),
                status: StepStatus::Pass,
                elapsed,
                summary: detail_on_pass.to_string(),
                repro,
                error: None,
            });
            return;
        }

        self.open_step(name, index);
        let mapped = match result {
            Ok(body) => {
                if !body.is_empty() {
                    let _ = writeln!(io::stdout(), "{body}");
                }
                Ok(())
            }
            Err(error) => Err(error.clone()),
        };
        self.finish_step(name, elapsed, detail_on_pass, repro, &mapped);
    }

    fn finish_step(
        &mut self,
        name: &str,
        elapsed: Duration,
        detail_on_pass: &str,
        repro: Option<String>,
        result: &Result<(), String>,
    ) {
        let (status, summary, error) = match result {
            Ok(()) => (StepStatus::Pass, detail_on_pass.to_string(), None),
            Err(err) => {
                let _ = writeln!(io::stdout(), "{err}");
                if self.mode == OutputMode::GitHubActions {
                    emit_gha_error(&mut io::stdout(), name, err);
                }
                (
                    StepStatus::Fail,
                    summarize_error_for_table(err),
                    Some(err.clone()),
                )
            }
        };

        let _ = io::stdout().flush();
        let _ = io::stderr().flush();
        self.close_step();
        self.records.push(StepRecord {
            name: name.to_string(),
            status,
            elapsed,
            summary,
            repro,
            error,
        });
    }

    /// Prints the unified left-aligned summary table, writes step summary in CI, and returns pass/fail.
    pub fn finish(self) -> bool {
        let total_elapsed = self.started.elapsed();
        print_section(self.mode, "Summary");
        let summary = render_step_summary("STEP", &self.records, total_elapsed, self.mode, true);
        let _ = write!(io::stdout(), "{summary}");
        let _ = io::stdout().flush();

        let failed_records: Vec<&StepRecord> = self
            .records
            .iter()
            .filter(|record| record.status == StepStatus::Fail)
            .collect();
        if !failed_records.is_empty() {
            let footer = render_failure_footer(&failed_records, self.mode, false);
            let _ = write!(io::stdout(), "{footer}");
            let _ = io::stdout().flush();
        }

        finalize_records(self.mode, &self.records, total_elapsed)
    }

    fn open_step(&self, name: &str, index: usize) {
        match self.mode {
            OutputMode::GitHubActions => {
                let escaped = escape_workflow(name, false);
                let _ = writeln!(io::stdout(), "::group::[{index}/{}] {escaped}", self.total);
            }
            OutputMode::Terminal | OutputMode::Plain => {
                let heading = paint(
                    self.mode,
                    Tone::Accent,
                    &format!("\n  [{index}/{}] {name}", self.total),
                );
                let _ = writeln!(io::stdout(), "{heading}");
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

/// Renders a single-table repository gate report for `cargo xtask check` and returns pass/fail.
pub fn finish_check_report(
    mode: OutputMode,
    records: &[StepRecord],
    total_elapsed: Duration,
    parallel: bool,
) -> bool {
    let subtitle = format!(
        "{} {}",
        records.len(),
        plural(records.len(), "gate", "gates")
    );
    print_title(mode, "Cairn Check", Some(&subtitle));
    let summary = render_step_summary("GATE", records, total_elapsed, mode, parallel);
    let _ = write!(io::stdout(), "{summary}");
    let _ = io::stdout().flush();

    let failed_records: Vec<&StepRecord> = records
        .iter()
        .filter(|record| record.status == StepStatus::Fail)
        .collect();
    if !failed_records.is_empty() {
        let footer = render_failure_footer(&failed_records, mode, true);
        let _ = write!(io::stdout(), "{footer}");
        for record in &failed_records {
            if mode == OutputMode::GitHubActions
                && let Some(err) = &record.error
            {
                emit_gha_error(&mut io::stdout(), &record.name, err);
            }
        }
        let _ = io::stdout().flush();
    }

    finalize_records(mode, records, total_elapsed)
}

fn finalize_records(mode: OutputMode, records: &[StepRecord], total_elapsed: Duration) -> bool {
    let mut ok = records
        .iter()
        .all(|record| record.status == StepStatus::Pass);

    if mode == OutputMode::GitHubActions
        && let Some(path) = env::var_os("GITHUB_STEP_SUMMARY").filter(|value| !value.is_empty())
        && let Err(error) = append_markdown_summary(Path::new(&path), records, total_elapsed)
    {
        print_warning(
            mode,
            &format!("could not write GITHUB_STEP_SUMMARY: {error}"),
        );
        ok = false;
    }

    ok
}

fn emit_gha_error(writer: &mut impl Write, name: &str, error: &str) {
    let title = escape_workflow(name, true);
    let message = escape_workflow(error, false);
    let _ = writeln!(writer, "::error title={title}::{message}");
    let _ = writer.flush();
}

fn render_step_summary(
    name_header: &str,
    records: &[StepRecord],
    total_elapsed: Duration,
    mode: OutputMode,
    show_wall: bool,
) -> String {
    let has_detail = records.iter().any(|record| !record.summary.is_empty());
    let mut table = if has_detail {
        Table::new(&["STATUS", name_header, "ELAPSED", "DETAIL"])
    } else {
        Table::new(&["STATUS", name_header, "ELAPSED"])
    };
    for record in records {
        let status = match record.status {
            StepStatus::Pass => Cell::pass(),
            StepStatus::Fail => Cell::fail(),
        };
        let elapsed = Cell::plain(format_duration(record.elapsed));
        if has_detail {
            table.push_row(vec![
                status,
                Cell::plain(&record.name),
                elapsed,
                Cell::plain(&record.summary),
            ]);
        } else {
            table.push_row(vec![status, Cell::plain(&record.name), elapsed]);
        }
    }

    let passed = records
        .iter()
        .filter(|record| record.status == StepStatus::Pass)
        .count();
    let failed = records.len() - passed;
    let elapsed_label = if show_wall {
        format!("{} wall", format_duration(total_elapsed))
    } else {
        format_duration(total_elapsed)
    };
    let footer = if failed == 0 {
        TableFooter::pass(format!(
            "{passed}/{} passed ({elapsed_label})",
            records.len()
        ))
    } else {
        TableFooter::fail(format!(
            "{passed} passed, {failed} failed ({elapsed_label})"
        ))
    };
    table.render_with_footer(mode, 2, &footer)
}

fn render_failure_footer(
    failed: &[&StepRecord],
    mode: OutputMode,
    include_details: bool,
) -> String {
    let mut out = String::new();
    let rail = mode.rail();

    if include_details {
        let detailed: Vec<&&StepRecord> = failed
            .iter()
            .filter(|record| {
                record.error.as_deref().is_some_and(|err| {
                    let trimmed = err.trim();
                    !trimmed.is_empty() && trimmed != record.summary.trim()
                })
            })
            .collect();
        if !detailed.is_empty() {
            let _ = writeln!(out, "\n{}", paint(mode, Tone::Fail, "Failures"));
            for (idx, record) in detailed.iter().enumerate() {
                if idx > 0 {
                    out.push('\n');
                }
                let _ = writeln!(out, "  {}", paint(mode, Tone::Bold, &record.name));
                if let Some(error) = &record.error {
                    for line in error.lines() {
                        if line.is_empty() {
                            let _ = writeln!(out, "  {rail}");
                        } else {
                            let _ = writeln!(out, "  {rail} {line}");
                        }
                    }
                }
            }
        }
    }

    let mut repros: Vec<&str> = Vec::new();
    for record in failed {
        if let Some(repro) = record.repro.as_deref()
            && !repros.contains(&repro)
        {
            repros.push(repro);
        }
    }
    if !repros.is_empty() {
        let _ = writeln!(out, "\n{}", paint(mode, Tone::Accent, "Re-run"));
        for cmd in repros {
            let _ = writeln!(out, "  {cmd}");
        }
    }
    out
}

fn render_markdown_summary(records: &[StepRecord], total_elapsed: Duration) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "## Cairn xtask summary\n");
    let _ = writeln!(out, "| Status | Name | Elapsed | Detail |");
    let _ = writeln!(out, "| --- | --- | --- | --- |");
    for record in records {
        let status = match record.status {
            StepStatus::Pass => "PASS",
            StepStatus::Fail => "FAIL",
        };
        let _ = writeln!(
            out,
            "| {status} | {} | {} | {} |",
            escape_markdown(&record.name),
            format_duration(record.elapsed),
            escape_markdown(&record.summary)
        );
    }
    let passed = records
        .iter()
        .filter(|record| record.status == StepStatus::Pass)
        .count();
    let failed = records.len() - passed;
    let _ = writeln!(
        out,
        "| **TOTAL** | **{passed} passed, {failed} failed** | **{} wall** | |\n",
        format_duration(total_elapsed)
    );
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

    fn record(name: &str, status: StepStatus, elapsed: Duration, detail: &str) -> StepRecord {
        StepRecord {
            name: name.to_string(),
            status,
            elapsed,
            summary: detail.to_string(),
            repro: Some(format!("cargo xtask check-{name}")),
            error: (status == StepStatus::Fail).then(|| format!("crates/foo.rs:12: {detail}")),
        }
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
    fn summary_and_failure_blocks_use_left_rails_and_deduplicated_rerun_commands() {
        let mut version = record(
            "version",
            StepStatus::Fail,
            Duration::from_millis(12),
            "Cargo.toml missing",
        );
        version.repro = Some("cargo xtask check-hygiene".to_string());
        let mut changelog = record(
            "changelog",
            StepStatus::Fail,
            Duration::from_millis(1),
            "missing required `CHANGELOG.md`",
        );
        changelog.error = Some("missing required `CHANGELOG.md`".to_string());
        let records = vec![
            record(
                "i18n",
                StepStatus::Pass,
                Duration::from_millis(42),
                "2 crates aligned",
            ),
            record(
                "hygiene",
                StepStatus::Fail,
                Duration::from_millis(1_840),
                "Cargo.toml missing",
            ),
            version,
            changelog,
        ];
        let plain = render_step_summary(
            "GATE",
            &records,
            Duration::from_millis(1_900),
            OutputMode::Plain,
            true,
        );
        let colored = render_step_summary(
            "GATE",
            &records,
            Duration::from_millis(1_900),
            OutputMode::Terminal,
            true,
        );
        assert_eq!(strip_ansi(&colored).replace('─', "-"), plain);

        let lines: Vec<&str> = plain.lines().collect();
        let header = lines[0];
        let gate_col = header.find("GATE").expect("gate header");
        let elapsed_col = header.find("ELAPSED").expect("elapsed header");
        let detail_col = header.find("DETAIL").expect("detail header");
        assert_eq!(lines[2].find("i18n"), Some(gate_col));
        assert_eq!(lines[2].find("42ms"), Some(elapsed_col));
        assert_eq!(lines[2].find("2 crates aligned"), Some(detail_col));
        assert_eq!(
            lines[7].find("1 passed, 3 failed (1.90s wall)"),
            Some(gate_col)
        );

        let failed: Vec<&StepRecord> = records
            .iter()
            .filter(|r| r.status == StepStatus::Fail)
            .collect();
        let footer = render_failure_footer(&failed, OutputMode::Plain, true);
        assert!(footer.contains("Failures\n  hygiene\n  | crates/foo.rs:12: Cargo.toml missing"));
        assert!(footer.contains("\n\n  version\n  | crates/foo.rs:12: Cargo.toml missing"));
        assert!(
            !footer.contains("  changelog\n"),
            "verbatim single-line error already shown in table must not repeat in Failures"
        );
        assert_eq!(footer.matches("cargo xtask check-hygiene").count(), 1);
        assert!(
            footer.contains(
                "\n\nRe-run\n  cargo xtask check-hygiene\n  cargo xtask check-changelog\n"
            )
        );

        let verify_footer = render_failure_footer(&failed, OutputMode::Plain, false);
        assert!(!verify_footer.contains("Failures"));
        assert_eq!(
            verify_footer,
            "\nRe-run\n  cargo xtask check-hygiene\n  cargo xtask check-changelog\n"
        );

        let standalone = render_command_failure(OutputMode::Plain, "check-docs", "line 1\nline 2");
        assert_eq!(standalone, "FAIL  check-docs\n  | line 1\n  | line 2\n");
    }

    #[test]
    fn strip_workspace_prefix_makes_diagnostic_paths_workspace_relative() {
        let ws = Path::new(r"C:\Users\Demo\scratch\empty-dir");
        let err = r"C:\Users\Demo\scratch\empty-dir\Cargo.toml: not found";
        assert_eq!(strip_workspace_prefix(err, ws), "Cargo.toml: not found");
        let slash = "C:/Users/Demo/scratch/empty-dir/docs/SPEC.md:12: broken link";
        assert_eq!(
            strip_workspace_prefix(slash, ws),
            "docs/SPEC.md:12: broken link"
        );
    }

    #[test]
    fn summarize_error_for_table_normalizes_counts_and_caps_wide_lines() {
        assert_eq!(summarize_error_for_table(""), "failed");
        assert_eq!(
            summarize_error_for_table("missing required `CHANGELOG.md`"),
            "missing required `CHANGELOG.md`"
        );
        assert_eq!(
            summarize_error_for_table("required documentation is missing:\n  README.md\n  SPEC.md"),
            "required documentation is missing (2)"
        );
        assert_eq!(
            summarize_error_for_table("3 broken relative link(s):\n  a\n  b\n  c"),
            "3 broken relative links"
        );
        assert_eq!(
            summarize_error_for_table("1 hygiene violation(s):\n  a"),
            "1 hygiene violation"
        );
        let long_path = format!(
            "{}: 系统找不到指定的文件。 (os error 2)",
            "C:\\Users\\Example\\Very\\Long\\Directory\\Path\\Segment\\Workspace\\Cargo.toml"
        );
        let preview = summarize_error_for_table(&long_path);
        assert!(preview.ends_with("..."));
        assert!(display_width(&preview) <= MAX_FAILURE_PREVIEW_WIDTH);
    }

    #[test]
    fn markdown_summary_renders_status_totals_and_escapes_names() {
        let records = vec![
            record("i18n", StepStatus::Pass, Duration::from_millis(42), "ok"),
            record(
                "docs|extra",
                StepStatus::Fail,
                Duration::from_millis(1_840),
                "bad|link",
            ),
        ];
        let summary = render_markdown_summary(&records, Duration::from_millis(1_900));
        assert!(summary.contains("| PASS | i18n | 42ms | ok |"));
        assert!(summary.contains("| FAIL | docs\\|extra | 1.84s | bad\\|link |"));
        assert!(summary.contains("| **TOTAL** | **1 passed, 1 failed** | **1.90s wall** | |"));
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

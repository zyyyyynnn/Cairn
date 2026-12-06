// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Unified, left-aligned terminal and GitHub Actions output renderer for `xtask`.

mod report;

pub use report::{
    StepRecord, StepRunner, StepStatus, finish_check_report, print_command_failure,
    strip_workspace_prefix, summarize_error_for_table,
};

use std::env;
use std::fmt::Write as _;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::time::Duration;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const RED: &str = "\x1b[1;31m";
const GREEN: &str = "\x1b[1;32m";
const YELLOW: &str = "\x1b[33m";
const CYAN: &str = "\x1b[36m";
pub(crate) const COL_GAP: &str = "  ";

/// Output destination mode controlling ANSI color, rule glyphs, and workflow annotations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutputMode {
    /// GitHub Actions runner: ANSI color, Unicode rules, groups, annotations, and step summaries.
    GitHubActions,
    /// Interactive terminal: ANSI color and Unicode rules.
    Terminal,
    /// Piped or `NO_COLOR` stream: plain ASCII text without ANSI escapes.
    Plain,
}

impl OutputMode {
    /// Detects the active output mode from environment variables and stdout TTY state.
    pub fn from_env() -> Self {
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
        let no_color_set = no_color.is_some_and(|v| !v.is_empty());
        if no_color_set {
            Self::Plain
        } else if github_actions == Some("true") {
            Self::GitHubActions
        } else if is_terminal || clicolor_force.is_some_and(|v| !v.is_empty() && v != "0") {
            Self::Terminal
        } else {
            Self::Plain
        }
    }

    /// Returns whether ANSI semantic colors should be emitted.
    pub fn color_enabled(self) -> bool {
        matches!(self, Self::GitHubActions | Self::Terminal)
    }

    /// Returns whether Unicode horizontal rule characters should be emitted.
    pub fn unicode_rules(self) -> bool {
        matches!(self, Self::GitHubActions | Self::Terminal)
    }

    /// Returns the matching `CARGO_TERM_COLOR` value for child Cargo invocations.
    pub fn cargo_color_arg(self) -> &'static str {
        if self.color_enabled() {
            "always"
        } else {
            "never"
        }
    }

    /// Renders a horizontal divider line of `width` terminal cells.
    pub fn rule(self, width: usize) -> String {
        let ch = if self.unicode_rules() { '─' } else { '-' };
        let line: String = std::iter::repeat_n(ch, width).collect();
        paint(self, Tone::Dim, &line)
    }

    pub(crate) fn rail(self) -> String {
        let glyph = if self.unicode_rules() { "│" } else { "|" };
        paint(self, Tone::Dim, glyph)
    }
}

/// Semantic text styling applied when ANSI color is enabled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tone {
    /// Default terminal foreground.
    Normal,
    /// Emphasized title or header text.
    Bold,
    /// Secondary labels, dividers, and muted hints.
    Dim,
    /// Success status (`PASS`).
    Pass,
    /// Failure status (`FAIL`).
    Fail,
    /// Warning or degraded status (`WARN`).
    Warn,
    /// Section heading accent.
    Accent,
}

/// Applies a semantic ANSI tone when `mode.color_enabled()` is true.
pub fn paint(mode: OutputMode, tone: Tone, text: &str) -> String {
    if !mode.color_enabled() || text.is_empty() {
        return text.to_string();
    }
    let code = match tone {
        Tone::Normal => return text.to_string(),
        Tone::Bold => BOLD,
        Tone::Dim => DIM,
        Tone::Pass => GREEN,
        Tone::Fail => RED,
        Tone::Warn => YELLOW,
        Tone::Accent => CYAN,
    };
    format!("{code}{text}{RESET}")
}

/// Computes terminal display cell width, ignoring ANSI CSI escapes and counting wide CJK glyphs as 2.
pub fn display_width(text: &str) -> usize {
    let mut width = 0usize;
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.next() == Some('[') {
                for code in chars.by_ref() {
                    if code.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        width += char_display_width(ch);
    }
    width
}

pub(crate) fn char_display_width(ch: char) -> usize {
    let cp = ch as u32;
    if ch.is_control()
        || matches!(
            cp,
            0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F
        )
    {
        return 0;
    }
    if matches!(
        cp,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0x303E
            | 0x3040..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

/// Pads `text` on the right to `target_width` display cells so text stays strictly left-aligned.
pub fn pad_left(text: &str, target_width: usize) -> String {
    let width = display_width(text);
    if width >= target_width {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + (target_width - width));
    out.push_str(text);
    for _ in 0..(target_width - width) {
        out.push(' ');
    }
    out
}

/// Formats an elapsed duration using compact `ms`, `s`, or `m`/`s`.
pub fn format_duration(duration: Duration) -> String {
    let total_secs = duration.as_secs_f64();
    if duration < Duration::from_secs(1) {
        format!("{}ms", duration.as_millis())
    } else if (total_secs * 100.0).round() < 6_000.0 {
        format!("{total_secs:.2}s")
    } else {
        let tenths = (total_secs * 10.0).round() as u64;
        let mins = tenths / 600;
        let rem = tenths % 600;
        format!("{mins}m{:02}.{}s", rem / 10, rem % 10)
    }
}

/// Formats benchmark latencies with uniform compact millisecond precision (`0.10ms`).
pub fn format_latency_ms(duration: Duration) -> String {
    format!("{:.2}ms", duration.as_secs_f64() * 1_000.0)
}

/// Formats byte counts into human-readable binary units.
pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let value = bytes as f64;
    if value < KIB {
        format!("{bytes} B")
    } else if value < MIB {
        format!("{:.1} KiB", value / KIB)
    } else if value < GIB {
        format!("{:.2} MiB", value / MIB)
    } else {
        format!("{:.2} GiB", value / GIB)
    }
}

/// Formats byte counts uniformly in MiB for comparable ledger tables.
pub fn format_mib(bytes: usize) -> String {
    format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
}

/// Formats an integer with ASCII comma thousands separators.
pub fn format_count(value: usize) -> String {
    let digits = value.to_string();
    let len = digits.len();
    if len <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Selects singular or plural noun form for `count`.
pub fn plural<'a>(count: usize, singular: &'a str, plural_form: &'a str) -> &'a str {
    if count == 1 { singular } else { plural_form }
}

/// Normalizes path separators for display on the current host platform.
pub fn clean_path(path: &Path) -> String {
    let raw = path.display().to_string();
    if cfg!(windows) {
        raw.replace('/', "\\")
    } else {
        raw
    }
}

/// A single styled cell in a left-aligned [`Table`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cell {
    text: String,
    tone: Tone,
}

impl Cell {
    /// Creates an unstyled cell.
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: Tone::Normal,
        }
    }

    /// Creates a cell with an explicit semantic [`Tone`].
    pub fn toned(text: impl Into<String>, tone: Tone) -> Self {
        Self {
            text: text.into(),
            tone,
        }
    }

    /// Creates a green `PASS` status cell.
    pub fn pass() -> Self {
        Self::toned("PASS", Tone::Pass)
    }

    /// Creates a red `FAIL` status cell.
    pub fn fail() -> Self {
        Self::toned("FAIL", Tone::Fail)
    }
}

/// An aligned summary footer rendered directly under a [`Table`]'s closing divider.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TableFooter {
    tag: String,
    tone: Tone,
    detail: String,
}

impl TableFooter {
    /// Creates a green `PASS` table footer aligned to the table's first two columns.
    pub fn pass(detail: impl Into<String>) -> Self {
        Self {
            tag: "PASS".to_string(),
            tone: Tone::Pass,
            detail: detail.into(),
        }
    }

    /// Creates a red `FAIL` table footer aligned to the table's first two columns.
    pub fn fail(detail: impl Into<String>) -> Self {
        Self {
            tag: "FAIL".to_string(),
            tone: Tone::Fail,
            detail: detail.into(),
        }
    }
}

/// A strictly left-aligned borderless table with per-column header underlines and 2-space gutters.
#[derive(Clone, Debug, Default)]
pub struct Table {
    headers: Vec<String>,
    rows: Vec<Vec<Cell>>,
}

impl Table {
    /// Creates a table with the given column headers.
    pub fn new(headers: &[&str]) -> Self {
        Self {
            headers: headers.iter().map(|h| (*h).to_string()).collect(),
            rows: Vec::new(),
        }
    }

    /// Appends a row of cells matching the table columns.
    pub fn push_row(&mut self, row: Vec<Cell>) {
        self.rows.push(row);
    }

    /// Renders the table without a summary footer.
    pub fn render(&self, mode: OutputMode, indent: usize) -> String {
        self.render_inner(mode, indent, None)
    }

    /// Renders the table with an aligned summary footer under the closing rule.
    pub fn render_with_footer(
        &self,
        mode: OutputMode,
        indent: usize,
        footer: &TableFooter,
    ) -> String {
        self.render_inner(mode, indent, Some(footer))
    }

    fn render_inner(
        &self,
        mode: OutputMode,
        indent: usize,
        footer: Option<&TableFooter>,
    ) -> String {
        let cols = self.headers.len();
        if cols == 0 {
            return String::new();
        }
        let mut widths: Vec<usize> = self.headers.iter().map(|h| display_width(h)).collect();
        for row in &self.rows {
            for (idx, cell) in row.iter().take(cols).enumerate() {
                widths[idx] = widths[idx].max(display_width(&cell.text));
            }
        }
        if let Some(foot) = footer {
            widths[0] = widths[0].max(display_width(&foot.tag));
        }

        let prefix = " ".repeat(indent);
        let footer_width = footer.map_or(0, |foot| {
            let tag_width = if cols == 1 {
                display_width(&foot.tag)
            } else {
                widths[0]
            };
            tag_width + COL_GAP.len() + display_width(&foot.detail)
        });
        let total_width = (widths.iter().sum::<usize>() + COL_GAP.len() * cols.saturating_sub(1))
            .max(footer_width);

        let mut out = String::new();
        out.push_str(&prefix);
        for (idx, header) in self.headers.iter().enumerate() {
            let styled = paint(mode, Tone::Dim, header);
            if idx + 1 == cols {
                out.push_str(&styled);
            } else {
                out.push_str(&pad_left(&styled, widths[idx]));
                out.push_str(COL_GAP);
            }
        }
        out.push('\n');

        out.push_str(&prefix);
        for (idx, &width) in widths.iter().enumerate() {
            out.push_str(&mode.rule(width));
            if idx + 1 < cols {
                out.push_str(COL_GAP);
            }
        }
        out.push('\n');

        for row in &self.rows {
            out.push_str(&prefix);
            for (idx, &width) in widths.iter().enumerate() {
                let (raw, tone) = row
                    .get(idx)
                    .map_or(("", Tone::Normal), |c| (c.text.as_str(), c.tone));
                let styled = paint(mode, tone, raw);
                if idx + 1 == cols {
                    out.push_str(&styled);
                } else {
                    out.push_str(&pad_left(&styled, width));
                    out.push_str(COL_GAP);
                }
            }
            out.push('\n');
        }

        let _ = writeln!(out, "{prefix}{}", mode.rule(total_width));
        if let Some(foot) = footer {
            let styled_tag = paint(mode, foot.tone, &foot.tag);
            let left = if cols == 1 {
                styled_tag
            } else {
                pad_left(&styled_tag, widths[0])
            };
            let _ = writeln!(out, "{prefix}{left}{COL_GAP}{}", foot.detail);
        }
        out
    }
}

/// A strictly left-aligned key-value metadata block with uniform 2-space key-value separation.
#[derive(Clone, Debug, Default)]
pub struct KeyValues {
    entries: Vec<(String, String)>,
}

impl KeyValues {
    /// Creates an empty key-value block.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a key-value pair.
    pub fn push(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.entries.push((key.into(), value.into()));
    }

    /// Renders all pairs with keys left-aligned to the widest key plus 2 spaces.
    pub fn render(&self, mode: OutputMode, indent: usize) -> String {
        if self.entries.is_empty() {
            return String::new();
        }
        let key_width = self
            .entries
            .iter()
            .map(|(k, _)| display_width(k))
            .max()
            .unwrap_or(0);
        let prefix = " ".repeat(indent);
        let mut out = String::new();
        for (key, value) in &self.entries {
            let styled_key = paint(mode, Tone::Dim, key);
            let _ = writeln!(
                out,
                "{prefix}{}{COL_GAP}{value}",
                pad_left(&styled_key, key_width)
            );
        }
        out
    }
}

/// Prints a top-level command title line followed by a blank line.
pub fn print_title(mode: OutputMode, title: &str, subtitle: Option<&str>) {
    let head = paint(mode, Tone::Bold, title);
    match subtitle {
        Some(sub) if !sub.is_empty() => {
            let detail = paint(mode, Tone::Dim, &format!("({sub})"));
            let _ = writeln!(io::stdout(), "{head} {detail}\n");
        }
        _ => {
            let _ = writeln!(io::stdout(), "{head}\n");
        }
    }
}

/// Prints a section heading line preceded by a blank line.
pub fn print_section(mode: OutputMode, title: &str) {
    let _ = writeln!(io::stdout(), "\n{}", paint(mode, Tone::Accent, title));
}

/// Prints a final `PASS` or `FAIL` verdict line aligned to the 2-space gridline.
pub fn print_verdict(mode: OutputMode, passed: bool, detail: &str) {
    let tag = if passed {
        paint(mode, Tone::Pass, "PASS")
    } else {
        paint(mode, Tone::Fail, "FAIL")
    };
    let _ = writeln!(io::stdout(), "\n  {tag}{COL_GAP}{detail}");
}

/// Prints a yellow warning line aligned to the 2-space gridline on stderr.
pub fn print_warning(mode: OutputMode, message: &str) {
    let tag = paint(mode, Tone::Warn, "WARN");
    let _ = writeln!(io::stderr(), "  {tag}{COL_GAP}{message}");
}

/// Prints a single standalone gate pass line for `cargo xtask check-*` subcommands.
pub fn print_gate_pass(mode: OutputMode, gate: &str, detail: &str) {
    let tag = paint(mode, Tone::Pass, "PASS");
    let label = paint(mode, Tone::Bold, gate);
    let _ = writeln!(io::stdout(), "{tag}{COL_GAP}{label}{COL_GAP}{detail}");
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn duration_and_metric_formatters_are_uniform() {
        assert_eq!(format_duration(Duration::from_millis(42)), "42ms");
        assert_eq!(format_duration(Duration::from_millis(999)), "999ms");
        assert_eq!(format_duration(Duration::from_millis(1_840)), "1.84s");
        assert_eq!(format_duration(Duration::from_millis(59_996)), "1m00.0s");
        assert_eq!(format_duration(Duration::from_millis(85_800)), "1m25.8s");
        assert_eq!(format_duration(Duration::from_millis(119_960)), "2m00.0s");

        assert_eq!(format_latency_ms(Duration::from_micros(100)), "0.10ms");
        assert_eq!(format_latency_ms(Duration::from_micros(2_247)), "2.25ms");

        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2_048), "2.0 KiB");
        assert_eq!(format_bytes(58_212_352), "55.52 MiB");
        assert_eq!(format_mib(0), "0.00 MiB");
        assert_eq!(format_mib(1_048_576), "1.00 MiB");

        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1,000");
        assert_eq!(format_count(100_000), "100,000");

        assert_eq!(plural(1, "gate", "gates"), "gate");
        assert_eq!(plural(2, "gate", "gates"), "gates");
    }

    #[test]
    fn table_left_aligns_columns_underlines_each_header_and_expands_rule_for_footer() {
        let mut table = Table::new(&["MATCHES", "MEDIAN", "P95", "QUERY"]);
        table.push_row(vec![
            Cell::plain("6,667"),
            Cell::plain("2.25ms"),
            Cell::plain("2.43ms"),
            Cell::plain("cairn"),
        ]);
        table.push_row(vec![
            Cell::plain("6,665"),
            Cell::plain("1.96ms"),
            Cell::plain("1.99ms"),
            Cell::plain("架构"),
        ]);
        table.push_row(vec![
            Cell::plain("1,667"),
            Cell::plain("3.13ms"),
            Cell::plain("3.34ms"),
            Cell::plain(r"C:\Work\Cairn\src ext:rs"),
        ]);

        let footer = TableFooter::pass("3 queries · worst P95 3.34ms (budget <= 250.00ms)");
        let plain = table.render_with_footer(OutputMode::Plain, 2, &footer);
        let lines: Vec<&str> = plain.lines().collect();
        assert_eq!(lines.len(), 7);

        let header = lines[0];
        let median_col = header.find("MEDIAN").expect("median header");
        let p95_col = header.find("P95").expect("p95 header");
        let query_col = header.find("QUERY").expect("query header");

        let expected = [
            ("2.25ms", "2.43ms", "cairn"),
            ("1.96ms", "1.99ms", "架构"),
            ("3.13ms", "3.34ms", r"C:\Work\Cairn\src ext:rs"),
        ];
        for (row, (med, p95, q)) in lines[2..5].iter().zip(expected) {
            assert!(!row.ends_with(' '), "unexpected trailing space in `{row}`");
            assert_eq!(row.find(med), Some(median_col));
            assert_eq!(row.find(p95), Some(p95_col));
            assert_eq!(row.find(q), Some(query_col));
        }

        let footer_line = lines[6];
        let detail_idx = footer_line.find("3 queries").expect("footer detail");
        assert_eq!(detail_idx, median_col);
        assert!(display_width(lines[5]) >= display_width(footer_line));

        let term = table.render_with_footer(OutputMode::Terminal, 2, &footer);
        assert!(term.contains('─'));
        assert!(term.contains('\x1b'));
        assert_eq!(strip_ansi(&term).replace('─', "-"), plain);
    }

    #[test]
    fn output_mode_priority_matches_the_contract() {
        assert_eq!(
            OutputMode::from_values(Some("true"), None, None, false),
            OutputMode::GitHubActions
        );
        assert_eq!(
            OutputMode::from_values(Some("true"), Some("1"), Some("1"), false),
            OutputMode::Plain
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
    fn cargo_color_and_unicode_rules_track_output_mode() {
        assert!(OutputMode::GitHubActions.color_enabled());
        assert!(OutputMode::GitHubActions.unicode_rules());
        assert_eq!(OutputMode::GitHubActions.cargo_color_arg(), "always");
        assert!(OutputMode::Terminal.color_enabled());
        assert!(OutputMode::Terminal.unicode_rules());
        assert_eq!(OutputMode::Terminal.cargo_color_arg(), "always");
        assert!(!OutputMode::Plain.color_enabled());
        assert!(!OutputMode::Plain.unicode_rules());
        assert_eq!(OutputMode::Plain.cargo_color_arg(), "never");
    }
}

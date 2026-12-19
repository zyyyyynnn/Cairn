// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static MULTILINE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default)]
pub(crate) struct Runtime {
    vars: BTreeMap<String, String>,
    github_env: Option<PathBuf>,
    github_summary: Option<PathBuf>,
    is_windows: bool,
}

impl Runtime {
    pub(crate) fn process() -> Self {
        Self {
            vars: std::env::vars().collect(),
            github_env: std::env::var_os("GITHUB_ENV").map(PathBuf::from),
            github_summary: std::env::var_os("GITHUB_STEP_SUMMARY").map(PathBuf::from),
            is_windows: cfg!(windows),
        }
    }

    #[cfg(test)]
    pub(crate) fn from_vars(vars: &[(&str, &str)]) -> Self {
        Self {
            vars: vars
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
            github_env: None,
            github_summary: None,
            is_windows: cfg!(windows),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_command_files(
        mut self,
        github_env: Option<PathBuf>,
        github_summary: Option<PathBuf>,
    ) -> Self {
        self.github_env = github_env;
        self.github_summary = github_summary;
        self
    }

    pub(crate) fn is_windows(&self) -> bool {
        self.is_windows
    }

    pub(crate) fn get(&self, key: &str) -> Option<&str> {
        self.vars.get(key).map(String::as_str)
    }

    pub(crate) fn trimmed(&self, key: &str) -> Option<String> {
        self.get(key)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    }

    pub(crate) fn credential(&self, suffix: &str) -> String {
        self.trimmed(&format!("CAIRN_R2_{suffix}"))
            .unwrap_or_default()
    }

    pub(crate) fn state(&self, name: &str, fallback: &str) -> String {
        self.get(&state_env_name(name))
            .unwrap_or(fallback)
            .to_owned()
    }

    pub(crate) fn export_env(&self, name: &str, value: &str) -> io::Result<()> {
        let Some(path) = &self.github_env else {
            return Ok(());
        };
        append_github_command(path, name, value)
    }

    pub(crate) fn export_state(&self, name: &str, value: &str) -> io::Result<()> {
        self.export_env(&state_env_name(name), value)
    }

    pub(crate) fn append_summary(&self, markdown: &str) -> io::Result<()> {
        let Some(path) = &self.github_summary else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        writeln!(file, "{markdown}")
    }

    pub(crate) fn warn(&self, message: &str) {
        println!("::warning::{message}");
    }

    pub(crate) fn log_archive_failure(&self, title: &str, message: &str) {
        let one_line = message.split_whitespace().collect::<Vec<_>>().join(" ");
        println!("::error title={title}::{one_line}");
    }

    pub(crate) fn output_mode(&self) -> OutputMode {
        if self.get("NO_COLOR").is_some_and(|value| !value.is_empty()) {
            return OutputMode::Plain;
        }
        if self.get("GITHUB_ACTIONS") == Some("true") {
            return OutputMode::GitHubActions;
        }
        if io::stdout().is_terminal()
            || self
                .get("CLICOLOR_FORCE")
                .is_some_and(|value| !value.is_empty() && value != "0")
        {
            return OutputMode::Terminal;
        }
        OutputMode::Plain
    }
}

pub(crate) fn state_env_name(name: &str) -> String {
    format!("CAIRN_CACHE_STATE_{}", name.to_ascii_uppercase())
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

pub(crate) fn append_github_command(path: &Path, name: &str, value: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    if value.contains('\n') || value.contains('\r') {
        let delimiter = format!(
            "EOF_{}_{}",
            std::process::id(),
            MULTILINE_COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        writeln!(file, "{name}<<{delimiter}")?;
        writeln!(file, "{value}")?;
        writeln!(file, "{delimiter}")?;
    } else {
        writeln!(file, "{name}={value}")?;
    }
    Ok(())
}

pub(crate) fn format_mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}

pub(crate) fn format_sec(ms: u64) -> String {
    format!("{:.1}s", ms as f64 / 1000.0)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OutputMode {
    Plain,
    Terminal,
    GitHubActions,
}

impl OutputMode {
    pub(crate) fn is_plain(self) -> bool {
        self == Self::Plain
    }

    pub(crate) fn is_github(self) -> bool {
        self == Self::GitHubActions
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Cell<'a> {
    pub(crate) text: &'a str,
    pub(crate) tone: Tone,
}

impl<'a> Cell<'a> {
    pub(crate) fn new(text: &'a str, tone: Tone) -> Self {
        Self { text, tone }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Tone {
    Normal,
    Bold,
    Dim,
    Pass,
    Fail,
    Warn,
    Accent,
}

pub(crate) fn paint(mode: OutputMode, tone: Tone, text: &str) -> String {
    if mode == OutputMode::Plain || tone == Tone::Normal || text.is_empty() {
        return text.to_string();
    }
    let code = match tone {
        Tone::Normal => return text.to_string(),
        Tone::Bold => "\x1b[1m",
        Tone::Dim => "\x1b[2m",
        Tone::Pass => "\x1b[1;32m",
        Tone::Fail => "\x1b[1;31m",
        Tone::Warn => "\x1b[33m",
        Tone::Accent => "\x1b[36m",
    };
    format!("{code}{text}\x1b[0m")
}

pub(crate) fn format_title(mode: OutputMode, title: &str, subtitle: &str) -> String {
    let head = paint(mode, Tone::Bold, title);
    if subtitle.is_empty() {
        head
    } else {
        format!(
            "{head} {}",
            paint(mode, Tone::Dim, &format!("({subtitle})"))
        )
    }
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn char_display_width(ch: char) -> usize {
    let cp = ch as u32;
    if cp < 0x20
        || cp == 0x7f
        || (0x0300..=0x036f).contains(&cp)
        || (0x1ab0..=0x1aff).contains(&cp)
        || (0x1dc0..=0x1dff).contains(&cp)
        || (0x20d0..=0x20ff).contains(&cp)
        || (0xfe20..=0xfe2f).contains(&cp)
    {
        return 0;
    }
    if (0x1100..=0x115f).contains(&cp)
        || cp == 0x2329
        || cp == 0x232a
        || (0x2e80..=0x303e).contains(&cp)
        || (0x3040..=0xa4cf).contains(&cp)
        || (0xac00..=0xd7a3).contains(&cp)
        || (0xf900..=0xfaff).contains(&cp)
        || (0xfe10..=0xfe19).contains(&cp)
        || (0xfe30..=0xfe6f).contains(&cp)
        || (0xff00..=0xff60).contains(&cp)
        || (0xffe0..=0xffe6).contains(&cp)
        || (0x20000..=0x3fffd).contains(&cp)
    {
        return 2;
    }
    1
}

fn display_width(text: &str) -> usize {
    strip_ansi(text).chars().map(char_display_width).sum()
}

fn pad_left(text: &str, width: usize) -> String {
    let visible = display_width(text);
    if visible >= width {
        text.to_string()
    } else {
        format!("{text}{}", " ".repeat(width - visible))
    }
}

pub(crate) enum TableCell<'a> {
    Text(&'a str),
    Styled(Cell<'a>),
}

impl<'a> TableCell<'a> {
    fn raw(&self) -> &'a str {
        match self {
            Self::Text(text) => text,
            Self::Styled(cell) => cell.text,
        }
    }

    fn tone(&self) -> Tone {
        match self {
            Self::Text(_) => Tone::Normal,
            Self::Styled(cell) => cell.tone,
        }
    }
}

pub(crate) struct TableFooter<'a> {
    pub(crate) tag: &'a str,
    pub(crate) tone: Tone,
    pub(crate) detail: &'a str,
}

pub(crate) fn render_table(
    mode: OutputMode,
    headers: &[&str],
    rows: &[Vec<TableCell<'_>>],
    indent: usize,
    footer: Option<TableFooter<'_>>,
) -> String {
    let gap = "  ";
    let prefix = " ".repeat(indent);
    let cols = headers.len();
    let mut widths: Vec<usize> = headers.iter().map(|header| display_width(header)).collect();
    for row in rows {
        for (index, cell) in row.iter().enumerate().take(cols) {
            widths[index] = widths[index].max(display_width(cell.raw()));
        }
    }
    if let Some(footer) = &footer {
        widths[0] = widths[0].max(display_width(footer.tag));
    }
    let rule_char = if mode.is_plain() { "-" } else { "─" };
    let table_width = widths.iter().sum::<usize>() + gap.len() * cols.saturating_sub(1);
    let footer_width = footer.as_ref().map_or(0, |footer| {
        if cols == 1 {
            display_width(footer.tag) + gap.len() + display_width(footer.detail)
        } else {
            widths[0] + gap.len() + display_width(footer.detail)
        }
    });
    let total_width = table_width.max(footer_width);
    let mut lines = Vec::new();
    let header_line = headers
        .iter()
        .enumerate()
        .map(|(index, header)| {
            let styled = paint(mode, Tone::Dim, header);
            if index + 1 == cols {
                styled
            } else {
                let padded = pad_left(header, widths[index]);
                paint(mode, Tone::Dim, &padded)
            }
        })
        .collect::<Vec<_>>()
        .join(gap);
    lines.push(format!("{prefix}{header_line}"));
    let underline = widths
        .iter()
        .map(|width| paint(mode, Tone::Dim, &rule_char.repeat(*width)))
        .collect::<Vec<_>>()
        .join(gap);
    lines.push(format!("{prefix}{underline}"));
    for row in rows {
        let line = (0..cols)
            .map(|index| {
                let cell = &row[index];
                if index + 1 == cols {
                    paint(mode, cell.tone(), cell.raw())
                } else {
                    let padded = pad_left(cell.raw(), widths[index]);
                    paint(mode, cell.tone(), &padded)
                }
            })
            .collect::<Vec<_>>()
            .join(gap);
        lines.push(format!("{prefix}{line}"));
    }
    lines.push(format!(
        "{prefix}{}",
        paint(mode, Tone::Dim, &rule_char.repeat(total_width))
    ));
    if let Some(footer) = footer {
        let styled_tag = paint(mode, footer.tone, footer.tag);
        if cols == 1 {
            lines.push(format!("{prefix}{styled_tag}{gap}{}", footer.detail));
        } else {
            lines.push(format!(
                "{prefix}{}{gap}{}",
                pad_left(&styled_tag, widths[0]),
                footer.detail
            ));
        }
    }
    lines.join("\n")
}

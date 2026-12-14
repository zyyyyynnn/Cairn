// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Lexical Rust source scanner and workspace Rust file collector.

use std::fs;
use std::path::{Path, PathBuf};

pub(crate) struct ScannedSource {
    pub(crate) comments: Vec<(usize, String)>,
    pub(crate) code_lines: Vec<(usize, String)>,
}

pub(crate) fn scan_rust_source(source: &str) -> ScannedSource {
    let chars: Vec<char> = source.chars().collect();
    let mut comments = Vec::new();
    let mut code_lines = Vec::new();
    let mut cur_code = String::new();
    let mut line = 1usize;
    let mut i = 0usize;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\n' {
            code_lines.push((line, std::mem::take(&mut cur_code)));
            line += 1;
            i += 1;
            continue;
        }

        if let Some((after_open, hashes)) = match_raw_string_start(&chars, i) {
            i = skip_raw_string(
                &chars,
                after_open,
                hashes,
                &mut line,
                &mut code_lines,
                &mut cur_code,
            );
            continue;
        }

        if let Some(after_prefix) = match_quoted_string_prefix(&chars, i) {
            i = after_prefix;
            while i < chars.len() {
                if chars[i] == '\n' {
                    code_lines.push((line, std::mem::take(&mut cur_code)));
                    line += 1;
                    i += 1;
                } else if chars[i] == '\\' && i + 1 < chars.len() {
                    if chars[i + 1] == '\n' {
                        code_lines.push((line, std::mem::take(&mut cur_code)));
                        line += 1;
                    }
                    i += 2;
                } else if chars[i] == '"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            cur_code.push('"');
            cur_code.push('"');
            continue;
        }

        if let Some(next) = try_skip_char_literal(&chars, i) {
            i = next;
            continue;
        }

        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            let start_line = line;
            let mut buf = String::new();
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                buf.push(chars[i]);
                i += 1;
            }
            push_comment(&mut comments, start_line, buf);
            continue;
        }

        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            let mut depth = 1usize;
            let mut cur_line = line;
            let mut buf = String::new();
            i += 2;
            while i < chars.len() && depth > 0 {
                if chars[i] == '\n' {
                    push_comment(&mut comments, cur_line, std::mem::take(&mut buf));
                    code_lines.push((line, std::mem::take(&mut cur_code)));
                    line += 1;
                    cur_line = line;
                    i += 1;
                } else if chars[i] == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
                    depth += 1;
                    i += 2;
                } else if chars[i] == '*' && i + 1 < chars.len() && chars[i + 1] == '/' {
                    depth -= 1;
                    i += 2;
                } else {
                    buf.push(chars[i]);
                    i += 1;
                }
            }
            if !buf.is_empty() {
                push_comment(&mut comments, cur_line, buf);
            }
            continue;
        }

        cur_code.push(ch);
        i += 1;
    }

    if !cur_code.is_empty() {
        code_lines.push((line, cur_code));
    }

    ScannedSource {
        comments,
        code_lines,
    }
}

fn push_comment(comments: &mut Vec<(usize, String)>, line: usize, mut text: String) {
    if text.ends_with('\r') {
        text.pop();
    }
    comments.push((line, text));
}

pub(crate) fn prev_is_boundary(chars: &[char], idx: usize) -> bool {
    idx == 0 || !is_ident_char(chars[idx - 1])
}

pub(crate) fn is_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

pub(crate) fn match_raw_string_start(chars: &[char], idx: usize) -> Option<(usize, usize)> {
    if !prev_is_boundary(chars, idx) {
        return None;
    }
    let mut pos = idx;
    if matches!(chars[pos], 'b' | 'c') {
        pos += 1;
    }
    if pos >= chars.len() || chars[pos] != 'r' {
        return None;
    }
    pos += 1;
    let mut hashes = 0usize;
    while pos < chars.len() && chars[pos] == '#' {
        hashes += 1;
        pos += 1;
    }
    (pos < chars.len() && chars[pos] == '"').then_some((pos + 1, hashes))
}

pub(crate) fn scan_raw_string(chars: &[char], mut i: usize, hashes: usize) -> (String, usize) {
    let mut literal = String::new();
    while i < chars.len() {
        if chars[i] == '"' {
            let mut matched = 0usize;
            while matched < hashes && i + 1 + matched < chars.len() && chars[i + 1 + matched] == '#'
            {
                matched += 1;
            }
            if matched == hashes {
                return (literal, i + 1 + hashes);
            }
        }
        literal.push(chars[i]);
        i += 1;
    }
    (literal, i)
}

pub(crate) fn match_quoted_string_prefix(chars: &[char], idx: usize) -> Option<usize> {
    if chars[idx] == '"' {
        return Some(idx + 1);
    }
    if matches!(chars[idx], 'b' | 'c')
        && chars.get(idx + 1) == Some(&'"')
        && prev_is_boundary(chars, idx)
    {
        return Some(idx + 2);
    }
    None
}

pub(crate) fn scan_quoted_string(chars: &[char], mut i: usize) -> (String, usize) {
    let quote = chars[i - 1];
    let mut literal = String::new();
    while i < chars.len() && chars[i] != quote {
        if chars[i] == '\\' && i + 1 < chars.len() {
            literal.push(chars[i + 1]);
            i += 2;
            continue;
        }
        literal.push(chars[i]);
        i += 1;
    }
    if i < chars.len() {
        i += 1;
    }
    (literal, i)
}

pub(crate) fn try_skip_char_literal(chars: &[char], idx: usize) -> Option<usize> {
    let apos = if chars[idx] == '\'' {
        idx
    } else if chars[idx] == 'b' && chars.get(idx + 1) == Some(&'\'') && prev_is_boundary(chars, idx)
    {
        idx + 1
    } else {
        return None;
    };

    let &next = chars.get(apos + 1)?;
    if next == '\\' {
        let mut i = apos + 2;
        if i < chars.len() && chars[i] != '\n' {
            i += 1;
        }
        while i < chars.len() && chars[i] != '\'' && chars[i] != '\n' {
            i += 1;
        }
        if i < chars.len() && chars[i] == '\'' {
            return Some(i + 1);
        }
        return Some(i);
    }
    if next != '\'' && next != '\n' && chars.get(apos + 2) == Some(&'\'') {
        return Some(apos + 3);
    }
    None
}

pub(crate) fn try_skip_comment(chars: &[char], idx: usize) -> Option<usize> {
    if chars[idx] != '/' {
        return None;
    }
    if chars.get(idx + 1) == Some(&'/') {
        let mut i = idx + 2;
        while i < chars.len() && chars[i] != '\n' {
            i += 1;
        }
        return Some(i);
    }
    if chars.get(idx + 1) == Some(&'*') {
        let mut i = idx + 2;
        let mut depth = 1usize;
        while i < chars.len() && depth > 0 {
            if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                depth += 1;
                i += 2;
            } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
        }
        return Some(i);
    }
    None
}

fn skip_raw_string(
    chars: &[char],
    mut i: usize,
    hashes: usize,
    line: &mut usize,
    code_lines: &mut Vec<(usize, String)>,
    cur_code: &mut String,
) -> usize {
    while i < chars.len() {
        if chars[i] == '\n' {
            code_lines.push((*line, std::mem::take(cur_code)));
            *line += 1;
            i += 1;
            continue;
        }
        if chars[i] == '"' {
            let mut matched = 0usize;
            while matched < hashes && i + 1 + matched < chars.len() && chars[i + 1 + matched] == '#'
            {
                matched += 1;
            }
            if matched == hashes {
                cur_code.push('"');
                cur_code.push('"');
                return i + 1 + hashes;
            }
        }
        i += 1;
    }
    i
}
pub(crate) fn collect_source_files(workspace: &Path) -> Result<Vec<PathBuf>, String> {
    if workspace.join("Cargo.toml").is_file() {
        for manifest in xtask::versioning::workspace_members(workspace)? {
            let Some(member) = manifest.parent() else {
                continue;
            };
            fs::read_dir(member).map_err(|err| format!("{}: {err}", member.display()))?;
        }
    }
    let mut files = Vec::new();
    collect_sources_recursive(workspace, &workspace.join("desktop"), &mut files)?;
    Ok(files)
}

fn collect_sources_recursive(
    dir: &Path,
    desktop: &Path,
    files: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("{}: {err}", dir.display()))?;
        let path = entry.path();
        let metadata =
            fs::symlink_metadata(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            if (dir == desktop && entry.file_name() == ".nsh")
                || path
                    .file_name()
                    .is_some_and(|name| name == "target" || name == ".git")
            {
                continue;
            }
            collect_sources_recursive(&path, desktop, files)?;
        } else if path.extension().is_some_and(|ext| ext == "rs")
            || (path.starts_with(desktop)
                && matches!(
                    path.extension().and_then(|s| s.to_str()),
                    Some("ts" | "tsx")
                ))
        {
            files.push(path);
        }
    }
    Ok(())
}

pub(crate) const INCLUDE_SITES: &[(&str, &str)] = &[
    (
        "crates/cairn-app/build.rs",
        "../../crates/cairn-shared/build_winres.rs",
    ),
    (
        "crates/cairn-app/build.rs",
        "../../crates/cairn-shared/identity.rs",
    ),
    (
        "crates/cairn-cli/build.rs",
        "../../crates/cairn-shared/build_winres.rs",
    ),
    (
        "crates/cairn-cli/build.rs",
        "../../crates/cairn-shared/identity.rs",
    ),
    (
        "crates/cairn-core/src/format.rs",
        "../../cairn-shared/format_count.rs",
    ),
    (
        "crates/cairn-host/build.rs",
        "../../crates/cairn-shared/identity.rs",
    ),
    (
        "crates/cairn-install-guard/build.rs",
        "../../crates/cairn-shared/build_winres.rs",
    ),
    (
        "crates/cairn-protocol/src/lib.rs",
        "../../cairn-shared/identity.rs",
    ),
    (
        "crates/cairn-service/build.rs",
        "../../crates/cairn-shared/build_winres.rs",
    ),
    (
        "crates/cairn-service/build.rs",
        "../../crates/cairn-shared/identity.rs",
    ),
    (
        "crates/cairn-service/src/lib.rs",
        "../../cairn-shared/win32_descriptor.rs",
    ),
    (
        "crates/cairn-service/src/lib.rs",
        "../../cairn-shared/win32_wide.rs",
    ),
    (
        "crates/cairn-setup-bin/build.rs",
        "../../crates/cairn-shared/build_winres.rs",
    ),
    (
        "crates/cairn-setup/src/lib.rs",
        "../../cairn-shared/identity.rs",
    ),
    (
        "crates/cairn-setup/src/lib.rs",
        "../../cairn-shared/win32_descriptor.rs",
    ),
    (
        "crates/cairn-setup/src/lib.rs",
        "../../cairn-shared/win32_path.rs",
    ),
    (
        "crates/cairn-setup/src/lib.rs",
        "../../cairn-shared/win32_wide.rs",
    ),
    (
        "crates/cairn-worker/build.rs",
        "../../crates/cairn-shared/build_winres.rs",
    ),
    (
        "crates/cairn-worker/build.rs",
        "../../crates/cairn-shared/identity.rs",
    ),
    (
        "crates/cairn-worker/src/lib.rs",
        "../../cairn-shared/win32_path.rs",
    ),
    (
        "crates/cairn-worker/src/lib.rs",
        "../../cairn-shared/win32_wide.rs",
    ),
    ("xtask/build.rs", "../crates/cairn-shared/build_winres.rs"),
    ("xtask/build.rs", "../crates/cairn-shared/identity.rs"),
    (
        "xtask/src/output/mod.rs",
        "../../../crates/cairn-shared/format_count.rs",
    ),
];

pub(crate) fn include_paths_in(text: &str) -> Vec<String> {
    struct IncludeVisitor {
        found: Vec<String>,
    }

    fn is_include_macro(path: &syn::Path) -> bool {
        let idents: Vec<String> = path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect();
        matches!(idents.as_slice(), [single] if single == "include")
            || matches!(
                idents.as_slice(),
                [prefix, name] if (prefix == "std" || prefix == "core") && name == "include"
            )
    }

    impl<'ast> syn::visit::Visit<'ast> for IncludeVisitor {
        fn visit_macro(&mut self, mac: &'ast syn::Macro) {
            if is_include_macro(&mac.path) {
                if let Ok(lit) = syn::parse2::<syn::LitStr>(mac.tokens.clone()) {
                    let value = lit.value();
                    if value.contains("cairn-shared/") {
                        self.found.push(value);
                    }
                } else {
                    let raw = mac.tokens.to_string();
                    if raw.contains("cairn-shared/") {
                        self.found.push(raw);
                    }
                }
            }
            syn::visit::visit_macro(self, mac);
        }
    }

    let Ok(parsed) = syn::parse_file(text) else {
        return Vec::new();
    };
    let mut visitor = IncludeVisitor { found: Vec::new() };
    syn::visit::visit_file(&mut visitor, &parsed);
    visitor.found
}

pub(crate) fn include_inventory_violations(
    actual: &std::collections::BTreeSet<(String, String)>,
) -> Vec<String> {
    let expected: std::collections::BTreeSet<(String, String)> = INCLUDE_SITES
        .iter()
        .map(|(rel, path)| (rel.to_string(), path.to_string()))
        .collect();
    let mut violations = Vec::new();
    for (rel, path) in actual.difference(&expected) {
        violations.push(format!(
            "{rel}: uninventoried shared include `{path}`; record the boundary decision in INCLUDE_SITES before adding a site"
        ));
    }
    for (rel, path) in expected.difference(actual) {
        violations.push(format!(
            "{rel}: inventoried shared include `{path}` is missing"
        ));
    }
    violations
}

#[cfg(test)]
mod tests {
    use super::scan_rust_source;

    #[test]
    fn byte_char_literals_are_skipped_as_literals() {
        let scanned = scan_rust_source("let x = b'a'; // marker\nlet y = 1;\n");
        assert_eq!(scanned.comments, vec![(1, " marker".to_string())]);
        assert_eq!(
            scanned.code_lines,
            vec![(1, "let x = ; ".to_string()), (2, "let y = 1;".to_string())]
        );
    }

    #[test]
    fn empty_char_literal_quotes_do_not_swallow_following_code_or_comments() {
        let scanned = scan_rust_source("let a = ''; // marker\nlet b = 'x';\n");
        assert_eq!(scanned.comments, vec![(1, " marker".to_string())]);
        assert_eq!(scanned.code_lines[0], (1, "let a = ''; ".to_string()));
        assert_eq!(scanned.code_lines[1], (2, "let b = ;".to_string()));
    }

    #[test]
    fn c_prefixed_strings_hide_comment_markers() {
        let scanned = scan_rust_source("let s = c\"hi // not a comment\";\nlet y = 1; // real\n");
        assert_eq!(scanned.comments, vec![(2, " real".to_string())]);
        assert_eq!(scanned.code_lines[0], (1, "let s = \"\";".to_string()));
    }

    #[test]
    fn raw_strings_and_adjacent_quotes_hide_comment_markers() {
        let scanned = scan_rust_source(
            "let r = br#\"raw \" // x\"#; // tail\nlet s = \"a \"\" b\"; // after\n",
        );
        assert_eq!(
            scanned.comments,
            vec![(1, " tail".to_string()), (2, " after".to_string())]
        );
    }
    #[test]
    fn c_prefixed_raw_strings_hide_comment_markers() {
        let scanned = scan_rust_source("let r = cr#\"raw // x\"#; // tail\n");
        assert_eq!(scanned.comments, vec![(1, " tail".to_string())]);
        assert!(
            scanned.code_lines[0].1.contains("let r ="),
            "code before the raw string stays: {:?}",
            scanned.code_lines[0].1
        );
    }

    #[test]
    fn include_paths_handles_multiline_std_include_and_ignores_comments() {
        let source = concat!(
            "// include!(\"../../cairn-shared/commented.rs\");\n",
            "/* include!(\"../../cairn-shared/block_commented.rs\"); */\n",
            "include!(\n    \"../../cairn-shared/multiline.rs\"\n);\n",
            "std::include!(\"../../cairn-shared/qualified.rs\");\n",
        );
        assert_eq!(
            super::include_paths_in(source),
            vec![
                "../../cairn-shared/multiline.rs".to_string(),
                "../../cairn-shared/qualified.rs".to_string(),
            ]
        );
    }
}

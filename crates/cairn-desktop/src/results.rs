// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

use cairn_core::{
    FileKind,
    syntax::{QueryDefaults, parse_query_with},
};
use std::collections::HashSet;

const MAX_SNIPPETS_DISPLAY: usize = 3;

pub fn row_file_kind(name: &str, resolved_extension: &str) -> FileKind {
    let name_extension = name.rsplit_once('.').map(|(_, extension)| extension);
    let name_names_the_suffix =
        name_extension.is_some_and(|extension| extension.eq_ignore_ascii_case(resolved_extension));
    if resolved_extension.is_empty() || name_names_the_suffix {
        return FileKind::classify_file(name);
    }
    let kind = FileKind::classify_file(&format!("file.{resolved_extension}"));
    if kind == FileKind::Other {
        FileKind::classify_file(name)
    } else {
        kind
    }
}

/// UTF-8 byte ranges for literal matches in Recycle Bin names and original locations.
pub fn filter_highlight_ranges(
    text: &str,
    needle: &str,
    case_sensitive: bool,
) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return Vec::new();
    }
    if case_sensitive {
        return text
            .match_indices(needle)
            .map(|(start, matched)| (start, start + matched.len()))
            .collect();
    }
    let lower = text.to_lowercase();
    if lower.len() != text.len() {
        return Vec::new();
    }
    let needle = needle.to_lowercase();
    lower
        .match_indices(&needle)
        .map(|(start, matched)| (start, start + matched.len()))
        .collect()
}

pub fn prepare_snippets(raw: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(MAX_SNIPPETS_DISPLAY);
    for item in raw {
        let trimmed = item.trim();
        if trimmed.is_empty() || out.iter().any(|item| item == trimmed) {
            continue;
        }
        out.push(trimmed.to_string());
        if out.len() >= MAX_SNIPPETS_DISPLAY {
            break;
        }
    }
    out
}

pub fn query_content_highlight_terms(query: &str, defaults: &QueryDefaults) -> Vec<String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let expr = parse_query_with(trimmed, defaults);
    let mut terms = Vec::new();
    let mut seen_lower = HashSet::new();
    for term in expr.extract_positive_content_queries() {
        let cleaned = term.trim();
        if cleaned.is_empty() {
            continue;
        }
        let lower = cleaned.to_lowercase();
        if seen_lower.insert(lower) {
            terms.push(cleaned.to_string());
        }
    }
    terms
}

pub fn snippet_highlight_ranges(snippet: &str, terms: &[String]) -> Vec<(usize, usize)> {
    if snippet.is_empty() || terms.is_empty() {
        return Vec::new();
    }

    let mut lowered_chars: Vec<(usize, usize, bool, char)> = Vec::with_capacity(snippet.len());
    for (byte_start, ch) in snippet.char_indices() {
        let byte_end = byte_start + ch.len_utf8();
        for (sub_ix, lc) in ch.to_lowercase().enumerate() {
            lowered_chars.push((byte_start, byte_end, sub_ix == 0, lc));
        }
    }

    let mut ranges = Vec::new();
    for term in terms {
        let term_chars: Vec<char> = term.trim().chars().flat_map(char::to_lowercase).collect();
        if term_chars.is_empty() || term_chars.len() > lowered_chars.len() {
            continue;
        }
        let len = term_chars.len();
        for i in 0..=(lowered_chars.len() - len) {
            if !lowered_chars[i].2 {
                continue;
            }
            if lowered_chars[i..i + len]
                .iter()
                .zip(term_chars.iter())
                .all(|(hay, needle)| hay.3 == *needle)
            {
                let end_byte = lowered_chars[i + len - 1].1;
                if snippet.is_char_boundary(lowered_chars[i].0)
                    && snippet.is_char_boundary(end_byte)
                {
                    ranges.push((lowered_chars[i].0, end_byte));
                }
            }
        }
    }

    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in ranges {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged
}

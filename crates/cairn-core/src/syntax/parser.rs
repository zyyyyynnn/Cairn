// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Recursive-descent parsing of search text into the syntax AST.

use super::{
    MACRO_EXTENSIONS, MAX_CONTENT_TERM_BYTES, QUICK_FILTER_MACRO_NAMES, QueryDefaults, QueryExpr,
    SearchTerm,
};
use crate::filter::{
    AttribFilter, DateFilter, DimensionsFilter, DupeMode, SizeFilter, parse_duration_filter,
    parse_framerate_filter, parse_u64_filter,
};
use crate::sort::SortSpec;
use std::collections::BTreeMap;
/// Parses an Everything search query into an AST `QueryExpr`, with no query-wide defaults.
///
/// Equivalent to [`parse_query_with`] and an all-false [`QueryDefaults`]: every item means
/// exactly what its own token says.
pub fn parse_query(input: &str) -> QueryExpr {
    parse_query_with(input, &QueryDefaults::default())
}

/// Parses an Everything search query into an AST `QueryExpr`, applying `defaults` to every
/// search item that does not state the corresponding modifier itself.
///
/// A completely empty input yields an empty expression, which the engine resolves to
/// "every record". A non-empty input never degrades to that: an item that carries no
/// parsable constraint becomes [`SearchTerm::match_nothing`], so the query matches nothing.
/// An `exclude_hidden` / `exclude_system` default adds a constraint item to the top-level
/// AND, so even a textless query becomes a narrowing one.
///
/// Parses with the built-in quick-filter macro extension lists.
pub fn parse_query_with(input: &str, defaults: &QueryDefaults) -> QueryExpr {
    parse_query_with_extensions(input, defaults, &BTreeMap::new())
}

/// Parses with per-macro extension overrides replacing the built-in list of the named macros.
/// Names absent from the map keep their built-in list; a prefix the map does not know either
/// still expands to nothing, exactly like any other unknown function prefix.
pub fn parse_query_with_extensions(
    input: &str,
    defaults: &QueryDefaults,
    quick_filter_extensions: &BTreeMap<String, String>,
) -> QueryExpr {
    let trimmed = input.trim();
    let expr = if trimmed.is_empty() {
        QueryExpr::And(Vec::new())
    } else {
        let mut parser = QueryParser::new(trimmed, defaults, quick_filter_extensions);
        parser.parse_expression()
    };

    match defaults.attribute_filter() {
        None => expr,
        Some(filter) => match expr {
            QueryExpr::And(subs) if subs.is_empty() => {
                QueryExpr::And(vec![QueryExpr::term(filter)])
            }
            QueryExpr::And(mut subs) => {
                subs.insert(0, QueryExpr::term(filter));
                QueryExpr::And(subs)
            }
            other => QueryExpr::And(vec![QueryExpr::term(filter), other]),
        },
    }
}

const MAX_GROUP_DEPTH: usize = 64;

struct QueryParser<'a> {
    chars: Vec<char>,
    pos: usize,
    group_depth: usize,
    defaults: &'a QueryDefaults,
    quick_filter_extensions: &'a BTreeMap<String, String>,
}

impl<'a> QueryParser<'a> {
    fn new(
        input: &str,
        defaults: &'a QueryDefaults,
        quick_filter_extensions: &'a BTreeMap<String, String>,
    ) -> Self {
        Self {
            chars: input.chars().collect(),
            pos: 0,
            group_depth: 0,
            defaults,
            quick_filter_extensions,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let ch = self.peek();
        if ch.is_some() {
            self.pos += 1;
        }
        ch
    }

    fn skip_whitespace(&mut self) {
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn at_group_end(&self) -> bool {
        self.group_depth > 0 && self.peek() == Some('>')
    }

    fn parse_expression(&mut self) -> QueryExpr {
        let mut and_terms = Vec::new();

        self.skip_whitespace();
        while self.pos < self.chars.len() {
            let or_seq = self.parse_or_sequence();
            if !or_seq.is_empty() {
                and_terms.push(or_seq);
            }

            self.skip_whitespace();
            if self.at_group_end() {
                break;
            }
        }

        if and_terms.len() == 1 {
            and_terms.pop().unwrap()
        } else {
            QueryExpr::And(and_terms)
        }
    }

    fn parse_or_sequence(&mut self) -> QueryExpr {
        let mut or_terms = Vec::new();

        let first = self.parse_unary();
        or_terms.push(first);

        loop {
            let mut temp_pos = self.pos;
            while temp_pos < self.chars.len() && self.chars[temp_pos].is_whitespace() {
                temp_pos += 1;
            }

            if temp_pos < self.chars.len() && self.chars[temp_pos] == '|' {
                self.pos = temp_pos + 1;
                self.skip_whitespace();
                let next_term = self.parse_unary();
                or_terms.push(next_term);
            } else {
                break;
            }
        }

        if or_terms.len() == 1 {
            or_terms.pop().unwrap()
        } else {
            QueryExpr::Or(or_terms)
        }
    }

    fn parse_unary(&mut self) -> QueryExpr {
        self.skip_whitespace();
        if self.peek() == Some('!') {
            self.next();
            self.skip_whitespace();
            let inner = self.parse_primary();
            QueryExpr::Not(Box::new(inner))
        } else {
            self.parse_primary()
        }
    }

    fn parse_primary(&mut self) -> QueryExpr {
        self.skip_whitespace();
        if self.peek() == Some('<') {
            self.next();
            if self.group_depth >= MAX_GROUP_DEPTH {
                let mut depth = 1usize;
                while let Some(ch) = self.next() {
                    if ch == '<' {
                        depth += 1;
                    } else if ch == '>' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                }
                return QueryExpr::term(SearchTerm::match_nothing());
            }
            self.group_depth += 1;
            let expr = self.parse_expression();
            if self.peek() == Some('>') {
                self.next();
            }
            self.group_depth -= 1;
            expr
        } else {
            let token = self.read_token();
            if token.is_empty() {
                QueryExpr::term(SearchTerm::match_nothing())
            } else {
                QueryExpr::term(parse_search_term(
                    &token,
                    self.defaults,
                    self.quick_filter_extensions,
                ))
            }
        }
    }

    fn read_token(&mut self) -> String {
        let mut token = String::new();
        let mut in_quotes = false;
        let mut angle_depth = 0;

        while let Some(ch) = self.peek() {
            if ch == '"' {
                in_quotes = !in_quotes;
                token.push(ch);
                self.pos += 1;
            } else if !in_quotes && ch == '<' {
                angle_depth += 1;
                token.push(ch);
                self.pos += 1;
            } else if !in_quotes && ch == '>' && angle_depth > 0 {
                angle_depth -= 1;
                token.push(ch);
                self.pos += 1;
            } else if !in_quotes
                && angle_depth == 0
                && (ch.is_whitespace() || ch == '|' || self.at_group_end())
            {
                break;
            } else {
                token.push(ch);
                self.pos += 1;
            }
        }

        token
    }
}

#[derive(Default)]
struct StatedModifiers {
    case: bool,
    whole_words: bool,
    path: bool,
    regex: bool,
    pinyin: bool,
    ignore_punctuation: bool,
    ignore_whitespace: bool,
    ignore_diacritics: bool,
}

pub(super) fn parse_search_term(
    raw_token: &str,
    defaults: &QueryDefaults,
    quick_filter_extensions: &BTreeMap<String, String>,
) -> SearchTerm {
    let mut term = SearchTerm {
        ..Default::default()
    };
    let mut stated = StatedModifiers::default();
    let mut remaining = raw_token;

    if remaining.len() == 2
        && remaining
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
        && remaining.ends_with(':')
    {
        term.drive = Some(remaining.chars().next().unwrap().to_ascii_uppercase());
        return term;
    }

    while let Some((prefix, rest)) = remaining.split_once(':') {
        match prefix {
            "case" => {
                term.case_sensitive = true;
                stated.case = true;
            }
            "no-case" => {
                term.case_sensitive = false;
                stated.case = true;
            }
            "ww" | "whole-words" => {
                term.whole_words = true;
                stated.whole_words = true;
            }
            "no-whole-words" => {
                term.whole_words = false;
                stated.whole_words = true;
            }
            "wfn" | "whole" | "entire" => {
                term.whole_filename = true;
            }
            "\\" | "path" => {
                term.match_path = true;
                stated.path = true;
            }
            "no-path" => {
                term.match_path = false;
                stated.path = true;
            }
            "regex" => {
                term.is_regex = true;
                stated.regex = true;
            }
            "file" => term.file_only = true,
            "folder" => term.folder_only = true,
            "empty" => term.hierarchy.empty_folder_only = true,
            "prefix" => term.prefix = true,
            "suffix" => term.suffix = true,
            "^" | "start-with" => term.start_with = true,
            "$" | "end-with" => term.end_with = true,
            "pinyin" | "py" => {
                term.pinyin = true;
                stated.pinyin = true;
            }
            "no-pinyin" | "no-py" => {
                term.pinyin = false;
                stated.pinyin = true;
            }
            "diacritics" | "diac" => {
                term.ignore_diacritics = false;
                stated.ignore_diacritics = true;
            }
            "no-diacritics" | "no-diac" => {
                term.ignore_diacritics = true;
                stated.ignore_diacritics = true;
            }
            "ignore-punctuation" | "nopunc" | "no-punc" => {
                term.ignore_punctuation = true;
                stated.ignore_punctuation = true;
            }
            "no-ignore-punctuation" | "punc" => {
                term.ignore_punctuation = false;
                stated.ignore_punctuation = true;
            }
            "ignore-whitespace" | "nows" | "no-ws" => {
                term.ignore_whitespace = true;
                stated.ignore_whitespace = true;
            }
            "no-ignore-whitespace" | "ws" => {
                term.ignore_whitespace = false;
                stated.ignore_whitespace = true;
            }
            "ext" => {
                let val = unquote(rest);
                term.ext_filter = val
                    .split(';')
                    .map(|s| {
                        s.trim_start_matches("*.")
                            .trim_start_matches('.')
                            .to_ascii_lowercase()
                    })
                    .filter(|s| !s.is_empty())
                    .collect();
                term.match_nothing = term.ext_filter.is_empty();
                return term;
            }
            "size" => {
                term.size_filter = SizeFilter::parse(unquote(rest));
                term.match_nothing = term.size_filter.is_none();
                return term;
            }
            "dm" | "date-modified" => {
                term.dm_filter = DateFilter::parse(unquote(rest));
                term.match_nothing = term.dm_filter.is_none();
                return term;
            }
            "dc" | "date-created" => {
                term.dc_filter = DateFilter::parse(unquote(rest));
                term.match_nothing = term.dc_filter.is_none();
                return term;
            }
            "parent" => {
                let normalized = unquote(rest)
                    .replace('/', "\\")
                    .trim_end_matches('\\')
                    .to_string();
                term.hierarchy.parent_filter = Some(normalized);
                return term;
            }
            "content" => {
                apply_content_query(&mut term, unquote(rest));
                return term;
            }
            "len" | "name-len" => {
                term.len_filter = parse_u64_filter(unquote(rest));
                term.match_nothing = term.len_filter.is_none();
                return term;
            }
            "attrib" | "attributes" => {
                term.attrib_filter = AttribFilter::parse(unquote(rest));
                term.match_nothing = term.attrib_filter.is_none();
                return term;
            }
            "depth" | "parents" => {
                term.hierarchy.depth_filter = parse_u64_filter(unquote(rest));
                term.match_nothing = term.hierarchy.depth_filter.is_none();
                return term;
            }
            "child" => {
                let val = unquote(rest).trim();
                if val.is_empty() {
                    term.match_nothing = true;
                } else {
                    term.hierarchy.child_filter = Some(val.to_string());
                }
                return term;
            }
            "childcount" => {
                term.hierarchy.child_count_filter = parse_u64_filter(unquote(rest));
                term.match_nothing = term.hierarchy.child_count_filter.is_none();
                return term;
            }
            "childfilecount" => {
                term.hierarchy.child_file_count_filter = parse_u64_filter(unquote(rest));
                term.match_nothing = term.hierarchy.child_file_count_filter.is_none();
                return term;
            }
            "childfoldercount" => {
                term.hierarchy.child_folder_count_filter = parse_u64_filter(unquote(rest));
                term.match_nothing = term.hierarchy.child_folder_count_filter.is_none();
                return term;
            }
            "dupe" => {
                let val = unquote(rest).trim().to_ascii_lowercase();
                match val.as_str() {
                    "" | "name" => term.dupe_mode = Some(DupeMode::Name),
                    "size" => term.dupe_mode = Some(DupeMode::Size),
                    "namepart" | "stem" => term.dupe_mode = Some(DupeMode::NamePart),
                    "name;size" | "size;name" | "all" => {
                        term.dupe_mode = Some(DupeMode::NameAndSize);
                    }
                    _ => term.match_nothing = true,
                }
                return term;
            }
            "namedupe" => {
                if unquote(rest).trim().is_empty() {
                    term.dupe_mode = Some(DupeMode::Name);
                } else {
                    term.match_nothing = true;
                }
                return term;
            }
            "sizedupe" => {
                if unquote(rest).trim().is_empty() {
                    term.dupe_mode = Some(DupeMode::Size);
                } else {
                    term.match_nothing = true;
                }
                return term;
            }
            "namepartdupe" => {
                if unquote(rest).trim().is_empty() {
                    term.dupe_mode = Some(DupeMode::NamePart);
                } else {
                    term.match_nothing = true;
                }
                return term;
            }
            "unique" => {
                let val = unquote(rest).trim().to_ascii_lowercase();
                if val.is_empty() || val == "name" {
                    term.dupe_mode = Some(DupeMode::UniqueName);
                } else {
                    term.match_nothing = true;
                }
                return term;
            }
            "length" | "duration" => {
                term.properties.length_filter = parse_duration_filter(unquote(rest));
                term.match_nothing = term.properties.length_filter.is_none();
                return term;
            }
            "author" | "artist" => {
                let val = unquote(rest).trim();
                if val.is_empty() {
                    term.match_nothing = true;
                } else {
                    term.properties.author_filter = Some(val.to_string());
                }
                return term;
            }
            "tags" | "tag" => {
                let val = unquote(rest).trim();
                if val.is_empty() {
                    term.match_nothing = true;
                } else {
                    term.properties.tags_filter = Some(val.to_string());
                }
                return term;
            }
            "dimensions" | "dim" => {
                term.properties.dimensions_filter = DimensionsFilter::parse(unquote(rest));
                term.match_nothing = term.properties.dimensions_filter.is_none();
                return term;
            }
            "width" => {
                match parse_u64_filter(unquote(rest)) {
                    Some(w) => {
                        term.properties.dimensions_filter = Some(DimensionsFilter {
                            width: Some(w),
                            height: None,
                        });
                    }
                    None => term.match_nothing = true,
                }
                return term;
            }
            "height" => {
                match parse_u64_filter(unquote(rest)) {
                    Some(h) => {
                        term.properties.dimensions_filter = Some(DimensionsFilter {
                            width: None,
                            height: Some(h),
                        });
                    }
                    None => term.match_nothing = true,
                }
                return term;
            }
            "framerate" | "fps" => {
                term.properties.framerate_filter = parse_framerate_filter(unquote(rest));
                term.match_nothing = term.properties.framerate_filter.is_none();
                return term;
            }
            "sort" => {
                match SortSpec::parse_clause(unquote(rest)) {
                    Ok(spec) => term.sort_override = Some(spec),
                    Err(_) => term.match_nothing = true,
                }
                return term;
            }
            _ => {
                let exts = quick_filter_extensions
                    .get(prefix)
                    .filter(|_| QUICK_FILTER_MACRO_NAMES.contains(&prefix))
                    .map(String::as_str)
                    .or_else(|| {
                        MACRO_EXTENSIONS
                            .iter()
                            .find(|&&(k, _)| k == prefix)
                            .map(|&(_, exts)| exts)
                    });
                if let Some(exts) = exts {
                    term.ext_filter = exts.split(';').map(String::from).collect();
                } else {
                    break;
                }
            }
        }
        remaining = rest;
    }

    let text = unquote(remaining).to_string();

    if text.len() >= 3 && text.as_bytes()[1] == b':' && text.as_bytes()[2] == b'\\' {
        term.drive = Some(text.chars().next().unwrap().to_ascii_uppercase());
        term.match_path = true;
    }
    if text.contains('*') || text.contains('?') {
        term.whole_filename = true;
    }
    if text.contains('\\') {
        term.match_path = true;
    }
    if text.ends_with('\\') && !text.ends_with(":\\") {
        term.folder_only = true;
    }

    term.text = text;

    if defaults.case_sensitive && !stated.case {
        term.case_sensitive = true;
    }
    if defaults.whole_words && !stated.whole_words {
        term.whole_words = true;
    }
    if defaults.match_path && !stated.path {
        term.match_path = true;
    }
    if defaults.is_regex && !stated.regex {
        term.is_regex = true;
    }
    if defaults.pinyin && !stated.pinyin {
        term.pinyin = true;
    }
    if defaults.ignore_punctuation && !stated.ignore_punctuation {
        term.ignore_punctuation = true;
    }
    if defaults.ignore_whitespace && !stated.ignore_whitespace {
        term.ignore_whitespace = true;
    }
    if defaults.ignore_diacritics && !stated.ignore_diacritics {
        term.ignore_diacritics = true;
    }
    if defaults.content && !term.text.is_empty() {
        let text = std::mem::take(&mut term.text);
        apply_content_query(&mut term, &text);
    }

    term
}

fn apply_content_query(term: &mut SearchTerm, raw: &str) {
    let content = raw.trim();
    if content.is_empty() || content.len() > MAX_CONTENT_TERM_BYTES {
        term.match_nothing = true;
    } else {
        term.content_query = Some(content.to_string());
    }
}

fn unquote(s: &str) -> &str {
    let s = s.trim();
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('<') && s.ends_with('>')))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

#[cfg(test)]
mod quick_filter_extensions {
    use super::*;

    #[test]
    fn an_override_replaces_the_built_in_list_for_that_macro_only() {
        let mut overrides = BTreeMap::new();
        overrides.insert("audio".to_string(), "cstm".to_string());
        let term = parse_search_term("audio:", &QueryDefaults::default(), &overrides);
        assert_eq!(term.ext_filter, vec!["cstm".to_string()]);

        let untouched = parse_search_term("video:", &QueryDefaults::default(), &overrides);
        assert!(
            untouched.ext_filter.iter().any(|ext| ext == "mp4"),
            "macros outside the map keep their built-in list"
        );
    }

    #[test]
    fn an_empty_map_answers_the_built_in_lists() {
        let term = parse_search_term("zip:", &QueryDefaults::default(), &BTreeMap::new());
        assert!(term.ext_filter.iter().any(|ext| ext == "7z"));
    }

    #[test]
    fn an_unknown_macro_stays_ordinary_text_even_when_a_map_is_present() {
        let mut overrides = BTreeMap::new();
        overrides.insert("audio".to_string(), "cstm".to_string());
        let expr = parse_query_with_extensions("foo:bar", &QueryDefaults::default(), &overrides);
        assert_eq!(
            expr.collect_highlight_terms(),
            ["foo:bar"],
            "the unknown prefix survives as ordinary search text"
        );
    }
}

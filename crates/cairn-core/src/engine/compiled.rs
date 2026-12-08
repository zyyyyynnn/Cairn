// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::{CompiledGlob, path_match::PathTermPlan};
use crate::syntax::{QueryExpr, SearchTerm};
use crate::text_match::{TextMatchOptions, fold_query_bytes, normalize_for_match};
use memchr::memmem::Finder;
use regex::{Regex, RegexBuilder};
use std::collections::HashMap;

const REGEX_SIZE_LIMIT: usize = 1 << 20;

#[derive(Clone, Debug)]
pub(super) struct CompiledTermPlan {
    pub(super) term: SearchTerm,
    pub(super) ext_has_glob: bool,
    pub(super) ascii_lower_bytes: Option<Vec<u8>>,
    pub(super) lower: String,
    pub(super) finder: Finder<'static>,
    pub(super) regex: Option<Regex>,
    pub(super) glob: Option<CompiledGlob>,
    pub(super) text_opts: TextMatchOptions,
    pub(super) normalized_query: String,
    pub(super) normalized_glob: Option<CompiledGlob>,
    pub(super) path_term_index: Option<usize>,
}

impl CompiledTermPlan {
    pub(super) fn compile(term: &SearchTerm) -> Self {
        let ext_has_glob = term
            .ext_filter
            .iter()
            .any(|pattern| pattern.contains('*') || pattern.contains('?'));
        let mut owned_term = term.clone();
        let regex = if term.is_regex && !term.pinyin && !term.match_nothing && !term.text.is_empty()
        {
            match RegexBuilder::new(&term.text)
                .case_insensitive(!term.case_sensitive)
                .size_limit(REGEX_SIZE_LIMIT)
                .build()
            {
                Ok(compiled) => Some(compiled),
                Err(_) => {
                    owned_term.match_nothing = true;
                    None
                }
            }
        } else {
            None
        };
        let glob = (term.whole_filename && !term.is_regex)
            .then(|| CompiledGlob::compile(&term.text, term.case_sensitive));
        let text_opts = TextMatchOptions {
            case_sensitive: term.case_sensitive,
            ignore_punctuation: term.ignore_punctuation,
            ignore_whitespace: term.ignore_whitespace,
            ignore_diacritics: term.ignore_diacritics,
        };
        let normalized_query = if text_opts.needs_custom_normalization() {
            normalize_for_match(&term.text, text_opts)
        } else {
            String::new()
        };
        let normalized_glob =
            (term.whole_filename && !term.is_regex && text_opts.needs_custom_normalization())
                .then(|| CompiledGlob::compile(&normalized_query, true));
        let ascii_lower_bytes = term.text.is_ascii().then(|| {
            term.text
                .as_bytes()
                .iter()
                .map(u8::to_ascii_lowercase)
                .collect()
        });
        let lower = term.text.to_lowercase();
        let folded = fold_query_bytes(&term.text);
        let finder = Finder::new(&folded).into_owned();
        Self {
            term: owned_term,
            ext_has_glob,
            ascii_lower_bytes,
            lower,
            finder,
            regex,
            glob,
            text_opts,
            normalized_query,
            normalized_glob,
            path_term_index: None,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum CompiledExpr {
    Term(Box<CompiledTermPlan>),
    And(Vec<CompiledExpr>),
    Or(Vec<CompiledExpr>),
    Not(Box<CompiledExpr>),
}

pub(super) struct CompiledQuery {
    pub(super) expr: CompiledExpr,
    pub(super) path_terms: Vec<PathTermPlan>,
}

impl CompiledExpr {
    pub(super) fn compile(query: &QueryExpr) -> CompiledQuery {
        let mut collector = PathTermCollector::default();
        let expr = Self::compile_with(query, &mut collector);
        CompiledQuery {
            expr,
            path_terms: collector.terms,
        }
    }

    fn compile_with(query: &QueryExpr, collector: &mut PathTermCollector) -> Self {
        match query {
            QueryExpr::Term(term) => {
                let mut plan = CompiledTermPlan::compile(term);
                if let Some(path_plan) = PathTermPlan::classify(&plan) {
                    plan.path_term_index = Some(collector.index_for(path_plan));
                }
                Self::Term(Box::new(plan))
            }
            QueryExpr::And(terms) => Self::And(
                terms
                    .iter()
                    .map(|sub| Self::compile_with(sub, collector))
                    .collect(),
            ),
            QueryExpr::Or(terms) => Self::Or(
                terms
                    .iter()
                    .map(|sub| Self::compile_with(sub, collector))
                    .collect(),
            ),
            QueryExpr::Not(inner) => Self::Not(Box::new(Self::compile_with(inner, collector))),
        }
    }
}

#[derive(Default)]
struct PathTermCollector {
    terms: Vec<PathTermPlan>,
    indices: HashMap<PathTermPlan, usize>,
}

impl PathTermCollector {
    fn index_for(&mut self, plan: PathTermPlan) -> usize {
        if let Some(index) = self.indices.get(&plan) {
            return *index;
        }
        let index = self.terms.len();
        self.indices.insert(plan.clone(), index);
        self.terms.push(plan);
        index
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::parse_query;

    #[test]
    fn duplicate_path_terms_share_one_precomputation() {
        let query = parse_query("path:foo path:foo");
        let compiled = CompiledExpr::compile(&query);
        assert_eq!(compiled.path_terms.len(), 1);

        let CompiledExpr::And(terms) = compiled.expr else {
            panic!("expected two path terms");
        };
        for term in terms {
            let CompiledExpr::Term(plan) = term else {
                panic!("expected a compiled term");
            };
            assert_eq!(plan.path_term_index, Some(0));
        }
    }

    #[test]
    fn path_term_identity_includes_case_sensitivity() {
        let query = QueryExpr::And(vec![
            QueryExpr::term(SearchTerm {
                text: "Foo".to_string(),
                match_path: true,
                case_sensitive: false,
                ..SearchTerm::default()
            }),
            QueryExpr::term(SearchTerm {
                text: "Foo".to_string(),
                match_path: true,
                case_sensitive: true,
                ..SearchTerm::default()
            }),
        ]);
        let compiled = CompiledExpr::compile(&query);
        assert_eq!(compiled.path_terms.len(), 2);
    }

    #[test]
    fn invalid_regex_marks_only_non_pinyin_terms_match_nothing() {
        use crate::syntax::SearchTerm;

        let plain = CompiledTermPlan::compile(&SearchTerm {
            text: "[".to_string(),
            is_regex: true,
            ..Default::default()
        });
        assert!(plain.term.match_nothing, "invalid regex matches nothing");

        let pinyin = CompiledTermPlan::compile(&SearchTerm {
            text: "[".to_string(),
            is_regex: true,
            pinyin: true,
            ..Default::default()
        });
        assert!(
            !pinyin.term.match_nothing,
            "pinyin terms keep matching when the regex is invalid"
        );
        assert!(
            pinyin.regex.is_none(),
            "pinyin terms skip regex compilation"
        );
    }

    #[test]
    fn regex_compilation_is_skipped_for_empty_and_always_false_terms() {
        let empty = CompiledTermPlan::compile(&SearchTerm {
            is_regex: true,
            ..Default::default()
        });
        assert!(empty.regex.is_none());

        let always_false = CompiledTermPlan::compile(&SearchTerm {
            text: "abc".to_string(),
            is_regex: true,
            match_nothing: true,
            ..Default::default()
        });
        assert!(always_false.regex.is_none());
        assert!(always_false.term.match_nothing);
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::{CancellationToken, CompiledTermPlan, EvalContext};
use crate::model::FileRecord;
use crate::path_cache::drive_letter_prefix;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

thread_local! {
    static PATH_BUFFER: RefCell<String> = const { RefCell::new(String::new()) };
}

const MAX_PATH_DEPTH: usize = 256;

#[derive(Clone)]
pub(super) struct PathTermPlan {
    query: String,
    case_sensitive: bool,
    has_separator: bool,
    prefix_scope: bool,
}

impl PathTermPlan {
    pub(super) fn classify(plan: &CompiledTermPlan) -> Option<Self> {
        let term = &plan.term;
        if !term.match_path
            || term.text.is_empty()
            || !term.text.is_ascii()
            || term.is_regex
            || term.whole_filename
            || term.whole_words
            || term.prefix
            || term.suffix
            || term.start_with
            || term.end_with
            || term.pinyin
            || plan.text_opts.needs_custom_normalization()
        {
            return None;
        }
        let has_separator = term.text.contains('\\');
        let prefix_scope = has_separator
            && (drive_letter_prefix(&term.text).is_some() || term.text.starts_with("\\\\"));
        if has_separator && !prefix_scope && term.text.len() > 128 {
            return None;
        }
        Some(Self {
            query: term.text.clone(),
            case_sensitive: term.case_sensitive,
            has_separator,
            prefix_scope,
        })
    }
}

pub(super) struct PathPrecomputation {
    terms: Vec<Option<PathMatches>>,
}

impl PathPrecomputation {
    pub(super) fn prepare(
        path_terms: &[PathTermPlan],
        ctx: &EvalContext<'_>,
        cancel: &CancellationToken,
    ) -> Self {
        let terms = if path_terms.is_empty() || !ctx.root.is_ascii() {
            (0..path_terms.len()).map(|_| None).collect()
        } else {
            path_terms
                .iter()
                .map(|plan| prepare_term(plan, ctx, cancel))
                .collect()
        };
        Self { terms }
    }
}

struct PathMatches {
    container: Vec<u64>,
    self_path: Option<Vec<u64>>,
    non_ascii: Vec<u64>,
    root_match: bool,
    prefix_scope: bool,
    boundary_tails: HashMap<u32, Box<str>>,
    root_tail: Option<Box<str>>,
}

impl PathMatches {
    fn evaluate(
        &self,
        rec: &FileRecord,
        idx: u32,
        ctx: &EvalContext<'_>,
        plan: &CompiledTermPlan,
        cache: &mut PathMatchCache,
    ) -> Option<bool> {
        if rec.is_dir() {
            if bit_get(&self.non_ascii, idx) {
                return None;
            }
            return Some(match &self.self_path {
                Some(bits) => bit_get(bits, idx),
                None => bit_get(&self.container, idx),
            });
        }

        let parent = rec.parent_idx;
        let parent_match = if parent == FileRecord::ROOT_PARENT
            || parent as usize >= ctx.records.len()
        {
            self.root_match
        } else {
            let parent_rec = &ctx.records[parent as usize];
            if !parent_rec.is_dir() || parent_rec.is_tombstone() || bit_get(&self.non_ascii, parent)
            {
                return None;
            }
            bit_get(&self.container, parent)
        };
        if parent_match {
            return Some(true);
        }

        let name = ctx.arena.get_name(rec.name_offset, rec.name_len);
        if !name.is_ascii() {
            return None;
        }
        let query = plan.term.text.as_str();
        if self.prefix_scope {
            let tail = if parent == FileRecord::ROOT_PARENT || parent as usize >= ctx.records.len()
            {
                self.root_tail.as_deref()
            } else {
                self.boundary_tails
                    .get(&parent)
                    .map(std::convert::AsRef::as_ref)
            };
            return Some(
                tail.is_some_and(|tail| starts_with_ascii(name, tail, plan.term.case_sensitive)),
            );
        }
        if ascii_contains(name, query, plan.term.case_sensitive) {
            return Some(true);
        }
        if self.self_path.is_none() {
            return Some(false);
        }

        let parent_path = if parent == FileRecord::ROOT_PARENT
            || parent as usize >= ctx.records.len()
        {
            ctx.root.clone()
        } else {
            cache
                .parents
                .entry(parent)
                .or_insert_with(|| {
                    ctx.path_cache
                        .get_parent_path_with_root(ctx.records, ctx.arena, ctx.root, idx)
                })
                .clone()
        };
        Some(boundary_contains_ascii(
            &parent_path,
            name,
            query,
            plan.term.case_sensitive,
        ))
    }
}

#[derive(Default)]
pub(super) struct PathMatchCache {
    parents: HashMap<u32, Arc<str>>,
}

pub(super) fn match_path(
    rec: &FileRecord,
    idx: u32,
    ctx: &EvalContext<'_>,
    plan: &CompiledTermPlan,
    precomputed: &PathPrecomputation,
    cache: &mut PathMatchCache,
) -> bool {
    if let Some(term_index) = plan.path_term_index
        && let Some(matches) = &precomputed.terms[term_index]
        && let Some(matched) = matches.evaluate(rec, idx, ctx, plan, cache)
    {
        return matched;
    }
    PATH_BUFFER.with(|buffer| {
        let mut path = buffer.borrow_mut();
        ctx.path_cache
            .write_full_path_with_root(ctx.records, ctx.arena, ctx.root, idx, &mut path);
        super::match_compiled_text(&path, None, plan)
    })
}

fn prepare_term(
    plan: &PathTermPlan,
    ctx: &EvalContext<'_>,
    cancel: &CancellationToken,
) -> Option<PathMatches> {
    let record_count = ctx.records.len();
    if record_count == 0 {
        return None;
    }
    let words = record_count.div_ceil(64);
    let mut container = vec![0u64; words];
    let mut non_ascii = vec![0u64; words];
    let root_match = if plan.prefix_scope {
        starts_with_ascii(ctx.root.as_ref(), &plan.query, plan.case_sensitive)
    } else {
        ascii_contains(ctx.root.as_ref(), &plan.query, plan.case_sensitive)
    };
    let root_tail = if plan.prefix_scope {
        prefix_tail(ctx.root.as_ref(), &plan.query, plan.case_sensitive)
    } else {
        None
    };

    if plan.has_separator {
        let mut self_path = vec![0u64; words];
        let mut boundary_tails = HashMap::new();
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut roots = Vec::new();
        for (idx, rec) in ctx.records.iter().enumerate() {
            if idx & 0x3FFF == 0 && cancel.is_cancelled() {
                return None;
            }
            if rec.is_tombstone() || !rec.is_dir() {
                continue;
            }
            let idx = idx as u32;
            bit_set(&mut non_ascii, idx);
            let parent = rec.parent_idx;
            if parent == FileRecord::ROOT_PARENT || parent == idx || parent as usize >= record_count
            {
                roots.push(idx);
            } else {
                children.entry(parent).or_default().push(idx);
            }
        }

        let mut path = String::new();
        {
            let mut scan = SeparatorPathScan {
                plan,
                children: &children,
                ctx,
                container: &mut container,
                self_path: &mut self_path,
                non_ascii: &mut non_ascii,
                tails: &mut boundary_tails,
            };
            for root_idx in roots {
                path.clear();
                path.push_str(ctx.root);
                if !path.ends_with('\\') {
                    path.push('\\');
                }
                let rec = &ctx.records[root_idx as usize];
                path.push_str(ctx.arena.get_name(rec.name_offset, rec.name_len));
                scan.visit(root_idx, &mut path, 0);
            }
        }

        return Some(PathMatches {
            container,
            self_path: Some(self_path),
            non_ascii,
            root_match,
            prefix_scope: plan.prefix_scope,
            boundary_tails,
            root_tail,
        });
    }

    let mut match_state = vec![0u8; record_count];
    let mut ascii_state = vec![0u8; record_count];
    for (idx, rec) in ctx.records.iter().enumerate() {
        if idx & 0x3FFF == 0 && cancel.is_cancelled() {
            return None;
        }
        if rec.is_tombstone() || !rec.is_dir() {
            continue;
        }
        let (matched, ascii) = directory_path_state(
            idx as u32,
            ctx,
            plan,
            root_match,
            &mut match_state,
            &mut ascii_state,
            0,
        );
        if matched {
            bit_set(&mut container, idx as u32);
        }
        if !ascii {
            bit_set(&mut non_ascii, idx as u32);
        }
    }
    Some(PathMatches {
        container,
        self_path: None,
        non_ascii,
        root_match,
        prefix_scope: false,
        boundary_tails: HashMap::new(),
        root_tail: None,
    })
}

struct SeparatorPathScan<'a, 'eval> {
    plan: &'a PathTermPlan,
    children: &'a HashMap<u32, Vec<u32>>,
    ctx: &'a EvalContext<'eval>,
    container: &'a mut [u64],
    self_path: &'a mut [u64],
    non_ascii: &'a mut [u64],
    tails: &'a mut HashMap<u32, Box<str>>,
}

impl SeparatorPathScan<'_, '_> {
    fn visit(&mut self, idx: u32, path: &mut String, depth: usize) {
        if depth >= MAX_PATH_DEPTH || !path.is_ascii() {
            return;
        }
        bit_clear(self.non_ascii, idx);
        let (self_match, container_match) = if self.plan.prefix_scope {
            let self_match = starts_with_ascii(path, &self.plan.query, self.plan.case_sensitive);
            let saved = path.len();
            if !path.ends_with('\\') {
                path.push('\\');
            }
            let container_match =
                starts_with_ascii(path, &self.plan.query, self.plan.case_sensitive);
            if let Some(tail) = prefix_tail(path, &self.plan.query, self.plan.case_sensitive) {
                self.tails.insert(idx, tail);
            }
            path.truncate(saved);
            (self_match, container_match)
        } else {
            let self_match = ascii_contains(path, &self.plan.query, self.plan.case_sensitive);
            let container_match = self_match
                || (self.plan.query.ends_with('\\')
                    && ends_with_ascii(
                        path,
                        &self.plan.query[..self.plan.query.len() - 1],
                        self.plan.case_sensitive,
                    ));
            (self_match, container_match)
        };
        if self_match {
            bit_set(self.self_path, idx);
        }
        if container_match {
            bit_set(self.container, idx);
        }

        let Some(kids) = self.children.get(&idx) else {
            return;
        };
        for &child in kids {
            let saved = path.len();
            if !path.ends_with('\\') {
                path.push('\\');
            }
            let rec = &self.ctx.records[child as usize];
            path.push_str(self.ctx.arena.get_name(rec.name_offset, rec.name_len));
            self.visit(child, path, depth + 1);
            path.truncate(saved);
        }
    }
}

fn directory_path_state(
    idx: u32,
    ctx: &EvalContext<'_>,
    plan: &PathTermPlan,
    root_match: bool,
    match_state: &mut [u8],
    ascii_state: &mut [u8],
    depth: usize,
) -> (bool, bool) {
    match match_state[idx as usize] {
        2 => return (false, ascii_state[idx as usize] == 2),
        3 => return (true, ascii_state[idx as usize] == 2),
        1 => return (false, false),
        _ => {}
    }
    if depth >= MAX_PATH_DEPTH {
        match_state[idx as usize] = 2;
        ascii_state[idx as usize] = 1;
        return (false, false);
    }
    match_state[idx as usize] = 1;
    let rec = &ctx.records[idx as usize];
    let parent = rec.parent_idx;
    let (ancestor_match, ancestor_ascii) = if parent == FileRecord::ROOT_PARENT
        || parent == idx
        || parent as usize >= ctx.records.len()
    {
        (root_match, true)
    } else {
        directory_path_state(
            parent,
            ctx,
            plan,
            root_match,
            match_state,
            ascii_state,
            depth + 1,
        )
    };
    let name = ctx.arena.get_name(rec.name_offset, rec.name_len);
    let name_ascii = name.is_ascii();
    let own_ascii = ancestor_ascii && name_ascii;
    let own_match =
        ancestor_match || (name_ascii && ascii_contains(name, &plan.query, plan.case_sensitive));
    match_state[idx as usize] = if own_match { 3 } else { 2 };
    ascii_state[idx as usize] = if own_ascii { 2 } else { 1 };
    (own_match, own_ascii)
}

#[inline]
fn bit_get(bits: &[u64], idx: u32) -> bool {
    let idx = idx as usize;
    bits.get(idx / 64)
        .is_some_and(|word| (word >> (idx % 64)) & 1 == 1)
}

#[inline]
fn bit_set(bits: &mut [u64], idx: u32) {
    let idx = idx as usize;
    if let Some(word) = bits.get_mut(idx / 64) {
        *word |= 1u64 << (idx % 64);
    }
}

#[inline]
fn bit_clear(bits: &mut [u64], idx: u32) {
    let idx = idx as usize;
    if let Some(word) = bits.get_mut(idx / 64) {
        *word &= !(1u64 << (idx % 64));
    }
}

fn starts_with_ascii(haystack: &str, prefix: &str, case_sensitive: bool) -> bool {
    if haystack.len() < prefix.len() {
        return false;
    }
    let head = &haystack.as_bytes()[..prefix.len()];
    if case_sensitive {
        head == prefix.as_bytes()
    } else {
        head.eq_ignore_ascii_case(prefix.as_bytes())
    }
}

fn prefix_tail(container: &str, query: &str, case_sensitive: bool) -> Option<Box<str>> {
    if query.len() <= container.len() || !starts_with_ascii(query, container, case_sensitive) {
        return None;
    }
    let rest = &query[container.len()..];
    (!rest.contains('\\')).then(|| Box::from(rest))
}

fn ascii_contains(haystack: &str, needle: &str, case_sensitive: bool) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.len() < needle.len() {
        return false;
    }
    let haystack = haystack.as_bytes();
    let needle = needle.as_bytes();
    if case_sensitive {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    } else {
        haystack
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
    }
}

fn ends_with_ascii(haystack: &str, needle: &str, case_sensitive: bool) -> bool {
    if haystack.len() < needle.len() {
        return false;
    }
    let tail = &haystack[haystack.len() - needle.len()..];
    if case_sensitive {
        tail == needle
    } else {
        tail.eq_ignore_ascii_case(needle)
    }
}

fn boundary_contains_ascii(parent: &str, name: &str, needle: &str, case_sensitive: bool) -> bool {
    let width = needle.len().saturating_sub(1);
    if width == 0 {
        return false;
    }
    let parent_start = parent.len().saturating_sub(width);
    let name_end = name.len().min(width);
    let mut bytes = [0u8; 256];
    let mut len = 0;
    let parent_slice = &parent.as_bytes()[parent_start..];
    bytes[..parent_slice.len()].copy_from_slice(parent_slice);
    len += parent_slice.len();
    if !parent.ends_with('\\') {
        bytes[len] = b'\\';
        len += 1;
    }
    let name_slice = &name.as_bytes()[..name_end];
    bytes[len..len + name_slice.len()].copy_from_slice(name_slice);
    len += name_slice.len();
    let haystack = &bytes[..len];
    if case_sensitive {
        haystack
            .windows(needle.len())
            .any(|window| window == needle.as_bytes())
    } else {
        haystack
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
    }
}

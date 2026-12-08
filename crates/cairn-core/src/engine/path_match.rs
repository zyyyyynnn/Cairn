// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::{CancellationToken, CompiledTermPlan, EvalContext};
use crate::model::FileRecord;
use crate::path_cache::{MAX_PATH_DEPTH, drive_letter_prefix, is_device_path};
use crate::text_match::ascii_contains;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

thread_local! {
    static PATH_BUFFER: RefCell<String> = const { RefCell::new(String::new()) };
}

const MAX_PATH_PRECOMPUTE_BYTES: usize = 64 * 1024 * 1024;
const MAX_BOUNDARY_QUERY_BYTES: usize = 128;
const BOUNDARY_BUFFER_BYTES: usize = MAX_BOUNDARY_QUERY_BYTES * 2;
const DIR_UNKNOWN: u8 = 0;
const DIR_VISITING: u8 = 1;
const DIR_FALSE: u8 = 2;
const DIR_TRUE: u8 = 3;
const ASCII_UNKNOWN: u8 = 0;
const ASCII_FALSE: u8 = 1;
const ASCII_TRUE: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum PathShape {
    NoSeparator,
    Relative,
    AbsolutePrefix,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct PathTermPlan {
    query: String,
    case_sensitive: bool,
    shape: PathShape,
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
        let shape = if !term.text.contains('\\') {
            PathShape::NoSeparator
        } else if is_strict_drive_absolute(&term.text) || is_standard_unc(&term.text) {
            PathShape::AbsolutePrefix
        } else if is_device_path(&term.text) || term.text.len() > MAX_BOUNDARY_QUERY_BYTES {
            return None;
        } else {
            PathShape::Relative
        };
        Some(Self {
            query: term.text.clone(),
            case_sensitive: term.case_sensitive,
            shape,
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
        Self::prepare_with_budget(path_terms, ctx, cancel, MAX_PATH_PRECOMPUTE_BYTES)
    }

    fn prepare_with_budget(
        path_terms: &[PathTermPlan],
        ctx: &EvalContext<'_>,
        cancel: &CancellationToken,
        budget: usize,
    ) -> Self {
        let mut remaining = budget;
        let directory_count = ctx.records.iter().filter(|record| record.is_dir()).count();
        let terms = if path_terms.is_empty() || !ctx.root.is_ascii() {
            (0..path_terms.len()).map(|_| None).collect()
        } else {
            path_terms
                .iter()
                .map(|plan| {
                    let estimated = estimate_term_bytes(plan, ctx.records.len(), directory_count);
                    if estimated > remaining {
                        return None;
                    }
                    let prepared = prepare_term(plan, ctx, cancel);
                    if prepared.is_some() {
                        remaining = remaining.saturating_sub(estimated);
                    }
                    prepared
                })
                .collect()
        };
        Self { terms }
    }
}

fn estimate_term_bytes(plan: &PathTermPlan, record_count: usize, directory_count: usize) -> usize {
    let words = record_count.div_ceil(64);
    let bitsets = words.saturating_mul(8).saturating_mul(3);
    let scratch = match plan.shape {
        PathShape::NoSeparator => record_count.saturating_mul(2),
        _ => directory_count.saturating_mul(16),
    };
    let mut estimate = bitsets.saturating_add(scratch).saturating_add(4096);
    if plan.shape == PathShape::AbsolutePrefix {
        estimate = estimate.saturating_add(
            directory_count.saturating_mul(MAX_BOUNDARY_QUERY_BYTES.saturating_add(16)),
        );
    }
    estimate
}

struct PathMatches {
    container: Vec<u64>,
    self_path: Option<Vec<u64>>,
    non_ascii: Vec<u64>,
    root_match: bool,
    shape: PathShape,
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
        if self.shape == PathShape::AbsolutePrefix {
            let tail = if parent == FileRecord::ROOT_PARENT || parent as usize >= ctx.records.len()
            {
                self.root_tail.as_deref()
            } else {
                self.boundary_tails.get(&parent).map(AsRef::as_ref)
            };
            return Some(
                tail.is_some_and(|tail| starts_with_ascii(name, tail, plan.term.case_sensitive)),
            );
        }
        if ascii_contains(name, query, plan.term.case_sensitive) {
            return Some(true);
        }
        if self.shape == PathShape::NoSeparator {
            return Some(false);
        }

        let parent_path =
            if parent == FileRecord::ROOT_PARENT || parent as usize >= ctx.records.len() {
                ctx.root.clone()
            } else {
                cache.parent_path(idx, ctx)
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
    parent_paths: HashMap<u32, Arc<str>>,
}

impl PathMatchCache {
    fn parent_path(&mut self, idx: u32, ctx: &EvalContext<'_>) -> Arc<str> {
        let parent = ctx.records[idx as usize].parent_idx;
        self.parent_paths
            .entry(parent)
            .or_insert_with(|| {
                ctx.path_cache
                    .get_parent_path_with_root(ctx.records, ctx.arena, ctx.root, idx)
            })
            .clone()
    }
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

fn normalized_root(root: &str) -> Cow<'_, str> {
    if root.ends_with('\\') {
        return Cow::Borrowed(root);
    }
    let mut normalized = root.to_string();
    if !normalized.is_empty() {
        normalized.push('\\');
    }
    Cow::Owned(normalized)
}

fn is_strict_drive_absolute(path: &str) -> bool {
    drive_letter_prefix(path).is_some() && path.as_bytes().get(2).is_some_and(|b| *b == b'\\')
}

fn is_standard_unc(path: &str) -> bool {
    path.len() > 2 && path.starts_with(r"\\") && !is_device_path(path)
}

fn absolute_prefix_compatible(root: &str, query: &str) -> bool {
    (is_strict_drive_absolute(query) && is_strict_drive_absolute(root) && !is_device_path(root))
        || (is_standard_unc(query) && is_standard_unc(root))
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
    let root = normalized_root(ctx.root.as_ref());
    if plan.shape == PathShape::AbsolutePrefix
        && !absolute_prefix_compatible(root.as_ref(), &plan.query)
    {
        return None;
    }
    let words = record_count.div_ceil(64);
    let mut container = vec![0u64; words];
    let mut non_ascii = vec![0u64; words];
    let absolute_prefix = plan.shape == PathShape::AbsolutePrefix;
    let root_match = if absolute_prefix {
        starts_with_ascii(root.as_ref(), &plan.query, plan.case_sensitive)
    } else {
        ascii_contains(root.as_ref(), &plan.query, plan.case_sensitive)
    };
    let root_tail = if absolute_prefix {
        prefix_tail(root.as_ref(), &plan.query, plan.case_sensitive)
    } else {
        None
    };

    if plan.shape != PathShape::NoSeparator {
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

        let completed = {
            let mut visited = 0usize;
            let mut scan = SeparatorPathScan {
                plan,
                children: &children,
                ctx,
                container: &mut container,
                self_path: &mut self_path,
                non_ascii: &mut non_ascii,
                tails: &mut boundary_tails,
                cancel,
                visited: &mut visited,
                cancelled: false,
            };
            scan.run(&roots, root.as_ref())
        };
        if !completed {
            return None;
        }

        return Some(PathMatches {
            container,
            self_path: Some(self_path),
            non_ascii,
            root_match,
            shape: plan.shape,
            boundary_tails,
            root_tail,
        });
    }

    let mut match_state = vec![DIR_UNKNOWN; record_count];
    let mut ascii_state = vec![ASCII_UNKNOWN; record_count];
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
        shape: PathShape::NoSeparator,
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
    cancel: &'a CancellationToken,
    visited: &'a mut usize,
    cancelled: bool,
}

impl SeparatorPathScan<'_, '_> {
    fn run(&mut self, roots: &[u32], root: &str) -> bool {
        let mut path = String::new();
        path.push_str(root);
        if !path.ends_with('\\') {
            path.push('\\');
        }
        let root_len = path.len();
        for &root_idx in roots {
            if self.cancelled {
                break;
            }
            path.truncate(root_len);
            let rec = &self.ctx.records[root_idx as usize];
            path.push_str(self.ctx.arena.get_name(rec.name_offset, rec.name_len));
            self.visit(root_idx, &mut path, 0);
        }
        !self.cancelled
    }

    fn visit(&mut self, idx: u32, path: &mut String, depth: usize) {
        if self.cancelled {
            return;
        }
        *self.visited = self.visited.wrapping_add(1);
        if *self.visited & 0xFFF == 0 && self.cancel.is_cancelled() {
            self.cancelled = true;
            return;
        }
        if depth >= MAX_PATH_DEPTH || !path.is_ascii() {
            return;
        }
        bit_clear(self.non_ascii, idx);
        let (self_match, container_match) = if self.plan.shape == PathShape::AbsolutePrefix {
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
                || (!path.ends_with('\\')
                    && self.plan.query.ends_with('\\')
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
            if self.cancelled {
                break;
            }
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
        DIR_FALSE => return (false, ascii_state[idx as usize] == ASCII_TRUE),
        DIR_TRUE => return (true, ascii_state[idx as usize] == ASCII_TRUE),
        DIR_VISITING => return (false, false),
        _ => {}
    }
    if depth >= MAX_PATH_DEPTH {
        match_state[idx as usize] = DIR_FALSE;
        ascii_state[idx as usize] = ASCII_FALSE;
        return (false, false);
    }
    match_state[idx as usize] = DIR_VISITING;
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
    match_state[idx as usize] = if own_match { DIR_TRUE } else { DIR_FALSE };
    ascii_state[idx as usize] = if own_ascii { ASCII_TRUE } else { ASCII_FALSE };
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
    debug_assert!(width <= MAX_BOUNDARY_QUERY_BYTES);
    let parent_start = parent.len().saturating_sub(width);
    let name_end = name.len().min(width);
    let mut bytes = [0u8; BOUNDARY_BUFFER_BYTES];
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::NamePool;
    use crate::model::FileRecord;
    use crate::path_cache::DirectoryPathCache;
    use crate::property_store::SourceId;

    #[test]
    fn a_million_record_volume_stays_within_the_path_budget() {
        for shape in [PathShape::Relative, PathShape::AbsolutePrefix] {
            let plan = PathTermPlan {
                query: r"C:\workspace\".to_string(),
                case_sensitive: false,
                shape,
            };
            assert!(
                estimate_term_bytes(&plan, 1_000_000, 100_000) < MAX_PATH_PRECOMPUTE_BYTES,
                "{shape:?} must still precompute on a typical million-record volume"
            );
        }
    }

    #[test]
    fn precomputation_budget_falls_back_without_allocating_term_matches() {
        let mut arena = NamePool::default();
        let (foo_off, foo_len, foo_ext) = arena.insert("foo");
        let (file_off, file_len, file_ext) = arena.insert("report.txt");
        let record =
            |frn: u64, parent_idx: u32, offset: u32, len: u16, ext: u16, flags: u16| FileRecord {
                frn,
                parent_idx,
                name_offset: offset,
                name_len: len,
                ext_offset: ext,
                volume_id: 0,
                flags,
                size: 0,
                modified_ts: 0,
                created_ts: 0,
            };
        let records = vec![
            record(
                1,
                FileRecord::ROOT_PARENT,
                foo_off,
                foo_len,
                foo_ext,
                crate::model::FLAG_DIRECTORY,
            ),
            record(2, 0, file_off, file_len, file_ext, 0),
        ];
        let cache = DirectoryPathCache::new();
        let root = Arc::from("C:\\");
        let ctx = EvalContext {
            source_id: SourceId(0),
            records: &records,
            arena: &arena,
            path_cache: &cache,
            root: &root,
            drive_letter: Some('C'),
            content_hit: None,
            properties: None,
            hierarchy: None,
            dupes: None,
        };
        let query = crate::syntax::parse_query("path:foo");
        let compiled = super::super::compiled::CompiledExpr::compile(&query);
        let rows_for = |budget: usize| {
            let prepared = PathPrecomputation::prepare_with_budget(
                &compiled.path_terms,
                &ctx,
                &CancellationToken::new(),
                budget,
            );
            let mut match_cache = PathMatchCache::default();
            records
                .iter()
                .enumerate()
                .filter(|(idx, rec)| {
                    super::super::evaluate_compiled_expr(
                        rec,
                        *idx as u32,
                        &ctx,
                        &compiled.expr,
                        &prepared,
                        &mut match_cache,
                    )
                })
                .map(|(idx, _)| idx as u32)
                .collect::<Vec<_>>()
        };
        let disabled = PathPrecomputation::prepare_with_budget(
            &compiled.path_terms,
            &ctx,
            &CancellationToken::new(),
            0,
        );
        assert!(
            disabled.terms[0].is_none(),
            "zero budget must not precompute term matches"
        );
        let enabled = PathPrecomputation::prepare_with_budget(
            &compiled.path_terms,
            &ctx,
            &CancellationToken::new(),
            MAX_PATH_PRECOMPUTE_BYTES,
        );
        assert!(
            enabled.terms[0].is_some(),
            "a sufficient budget must precompute term matches"
        );
        let fallback = rows_for(0);
        let precomputed = rows_for(MAX_PATH_PRECOMPUTE_BYTES);
        assert_eq!(
            fallback, precomputed,
            "budget fallback must agree with precomputation"
        );
        assert_eq!(fallback, vec![0, 1]);
        let public_rows =
            super::super::execute_query_with_context(&ctx, &query, &CancellationToken::new());
        assert_eq!(fallback, public_rows);
    }

    #[test]
    fn cancellation_inside_the_last_root_visit_fails_the_scan() {
        const DIRS: u32 = 4_096;
        let mut arena = NamePool::with_capacity(64 * 1024);
        let (root_off, root_name_len, root_ext) = arena.insert("root");
        let (child_off, child_name_len, child_ext) = arena.insert("child");
        let dir = |frn: u64, parent_idx: u32, offset: u32, len: u16, ext: u16| FileRecord {
            frn,
            parent_idx,
            name_offset: offset,
            name_len: len,
            ext_offset: ext,
            volume_id: 0,
            flags: crate::model::FLAG_DIRECTORY,
            size: 0,
            modified_ts: 0,
            created_ts: 0,
        };
        let mut records = Vec::with_capacity(DIRS as usize + 1);
        records.push(dir(
            1,
            FileRecord::ROOT_PARENT,
            root_off,
            root_name_len,
            root_ext,
        ));
        for i in 0..DIRS {
            records.push(dir(
                u64::from(i) + 2,
                0,
                child_off,
                child_name_len,
                child_ext,
            ));
        }
        let children = HashMap::from([(0u32, (1..=DIRS).collect::<Vec<_>>())]);
        let plan = PathTermPlan {
            query: "child".to_string(),
            case_sensitive: false,
            shape: PathShape::Relative,
        };
        let cache = DirectoryPathCache::new();
        let root = Arc::from("C:\\");
        let ctx = EvalContext {
            source_id: SourceId(0),
            records: &records,
            arena: &arena,
            path_cache: &cache,
            root: &root,
            drive_letter: Some('C'),
            content_hit: None,
            properties: None,
            hierarchy: None,
            dupes: None,
        };
        let words = records.len().div_ceil(64);
        let mut container = vec![0u64; words];
        let mut self_path = vec![0u64; words];
        let mut non_ascii = vec![0u64; words];
        let mut tails = HashMap::new();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let mut visited = 0usize;
        let mut scan = SeparatorPathScan {
            plan: &plan,
            children: &children,
            ctx: &ctx,
            container: &mut container,
            self_path: &mut self_path,
            non_ascii: &mut non_ascii,
            tails: &mut tails,
            cancel: &cancel,
            visited: &mut visited,
            cancelled: false,
        };
        assert!(
            !scan.run(&[0], root.as_ref()),
            "a cancellation observed inside the last root visit must fail the whole scan"
        );
        assert_eq!(visited, DIRS as usize);
    }

    #[test]
    fn cancellation_token_stops_execute_query_without_rows() {
        let mut arena = NamePool::default();
        let (root_off, root_len, root_ext) = arena.insert("root");
        let (child_off, child_len, child_ext) = arena.insert("child");
        let dir = |frn: u64, parent_idx: u32, offset: u32, len: u16, ext: u16| FileRecord {
            frn,
            parent_idx,
            name_offset: offset,
            name_len: len,
            ext_offset: ext,
            volume_id: 0,
            flags: crate::model::FLAG_DIRECTORY,
            size: 0,
            modified_ts: 0,
            created_ts: 0,
        };
        let mut records = vec![dir(
            1,
            FileRecord::ROOT_PARENT,
            root_off,
            root_len,
            root_ext,
        )];
        for i in 0..128u64 {
            records.push(dir(i + 2, 0, child_off, child_len, child_ext));
        }
        let cache = DirectoryPathCache::new();
        let root = Arc::from("C:\\");
        let ctx = EvalContext {
            source_id: SourceId(0),
            records: &records,
            arena: &arena,
            path_cache: &cache,
            root: &root,
            drive_letter: Some('C'),
            content_hit: None,
            properties: None,
            hierarchy: None,
            dupes: None,
        };
        let query = crate::syntax::parse_query("path:child");
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(
            super::super::execute_query_with_context(&ctx, &query, &cancelled).is_empty(),
            "a cancelled query must return no rows"
        );
        assert_eq!(
            super::super::execute_query_with_context(&ctx, &query, &CancellationToken::new()).len(),
            128,
            "the same query without cancellation returns every child directory"
        );
    }
}

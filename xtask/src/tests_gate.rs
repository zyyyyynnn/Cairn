// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Test-quality gate: AST-driven checks for silent skips, bare `is_err` assertions,
//! real sleeps, conditional assertions and raw GPUI color literals.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{
    Attribute, Expr, ExprCall, ExprIf, ExprLit, ExprStruct, Field, File, ForeignItem, ImplItem,
    Item, Lit, Meta, StmtMacro, Token, TraitItem, Variant,
};

use crate::gate_common::{
    check_exemptions, is_standalone_test_file, item_attrs, normalize_rel, zero_baseline_ratchet,
};
use crate::hygiene_check::collect_rust_files;
use crate::visibility::has_cfg_test;

const THEME_REL: &str = "crates/cairn-ui/src/theme.rs";

const SILENT_SKIP_EXEMPTIONS: &[(&str, &str)] = &[(
    "crates/cairn-service/src/security.rs",
    "an_existing_but_unlistable_tree_is_enforced_rather_than_failed_to_create",
)];

const BARE_IS_ERR_BASELINE: &[(&str, usize)] = &[
    ("crates/cairn-app/src/shell/bin_commands.rs", 1),
    ("crates/cairn-app/src/shell/os.rs", 8),
    ("crates/cairn-app/src/shell/settings.rs", 1),
    ("crates/cairn-cli/src/tests.rs", 3),
    ("crates/cairn-ntfs/src/boot_sector.rs", 5),
    ("crates/cairn-ntfs/src/mft_reader.rs", 2),
    ("crates/cairn-ntfs/src/runlist.rs", 4),
    ("crates/cairn-protocol/src/codec.rs", 1),
    ("crates/cairn-service/src/caller_auth.rs", 3),
    ("crates/cairn-service/src/config.rs", 4),
    ("crates/cairn-service/src/persistence.rs", 2),
    ("crates/cairn-service/src/sync_engine/tests/engine.rs", 1),
    ("crates/cairn-service/tests/platform_seam.rs", 1),
    ("crates/cairn-setup/src/platform.rs", 2),
];

const TEST_SLEEP_BASELINE: &[(&str, usize)] = &[
    ("crates/cairn-service/src/pipe_server/tests.rs", 3),
    ("crates/cairn-service/src/sync_engine/worker_runner.rs", 1),
];

const CONDITIONAL_ASSERT_BASELINE: &[(&str, usize)] = &[
    ("crates/cairn-app/src/shell/accessibility.rs", 6),
    ("crates/cairn-core/src/property_store.rs", 1),
    ("crates/cairn-service/src/security.rs", 3),
    ("crates/cairn-ui/src/theme.rs", 1),
];

#[derive(Default)]
struct FileScan {
    is_err: usize,
    sleep: usize,
    cond: usize,
    doctest_lines: Vec<usize>,
    failures: Vec<String>,
    exemptions: BTreeSet<(String, String)>,
}

#[derive(Default)]
struct ScanReport {
    scanned: usize,
    is_err: BTreeMap<String, usize>,
    sleep: BTreeMap<String, usize>,
    cond: BTreeMap<String, usize>,
    doctest_lines: BTreeMap<String, Vec<usize>>,
    failures: Vec<String>,
    exemptions: BTreeSet<(String, String)>,
}

fn is_test_fn(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path()
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "test" || segment.ident == "test_case")
    })
}

fn attr_start_paused(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        let is_test_attr = attr
            .path()
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "test");
        if !is_test_attr {
            return false;
        }
        let syn::Meta::List(list) = &attr.meta else {
            return false;
        };
        let Ok(args) =
            Punctuated::<syn::Meta, Token![,]>::parse_terminated.parse2(list.tokens.clone())
        else {
            return false;
        };
        args.iter().any(|arg| {
            matches!(arg, syn::Meta::NameValue(pair)
                if pair.path.is_ident("start_paused")
                    && matches!(&pair.value, Expr::Lit(lit) if is_bool_literal(lit, true)))
        })
    })
}

fn is_bool_literal(lit: &syn::ExprLit, value: bool) -> bool {
    matches!(&lit.lit, syn::Lit::Bool(b) if b.value == value)
}

fn macro_name(mac: &syn::Macro) -> Option<String> {
    mac.path
        .segments
        .last()
        .map(|segment| segment.ident.to_string())
}

fn macro_args(mac: &syn::Macro) -> Option<Punctuated<Expr, Token![,]>> {
    Punctuated::<Expr, Token![,]>::parse_terminated
        .parse2(mac.tokens.clone())
        .ok()
}

fn call_path(call: &ExprCall) -> Option<Vec<String>> {
    match call.func.as_ref() {
        Expr::Path(path) => Some(
            path.path
                .segments
                .iter()
                .map(|segment| segment.ident.to_string())
                .collect(),
        ),
        _ => None,
    }
}

fn path_ends_with(path: &[String], suffix: &[&str]) -> bool {
    path.len() >= suffix.len()
        && path[path.len() - suffix.len()..]
            .iter()
            .zip(suffix)
            .all(|(actual, expected)| actual == expected)
}

fn is_err_polarity(expr: &Expr) -> Option<bool> {
    match expr {
        Expr::Paren(paren) => is_err_polarity(paren.expr.as_ref()),
        Expr::MethodCall(call) if call.method == "is_err" && call.args.is_empty() => Some(true),
        Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Not(_)) => {
            is_err_polarity(unary.expr.as_ref()).map(|polarity| !polarity)
        }
        _ => None,
    }
}

fn is_err_assertion(name: &str, left: &Expr, right: &Expr) -> bool {
    [(left, right), (right, left)]
        .iter()
        .any(|&(candidate, other)| {
            let Some(polarity) = is_err_polarity(candidate) else {
                return false;
            };
            let Expr::Lit(lit) = other else {
                return false;
            };
            let syn::Lit::Bool(value) = &lit.lit else {
                return false;
            };
            if name == "assert_eq" {
                polarity == value.value
            } else {
                polarity != value.value
            }
        })
}

fn first_ci_literal_arg(call: &ExprCall) -> bool {
    call.args.first().is_some_and(|arg| {
        matches!(arg, Expr::Lit(lit) if matches!(&lit.lit, syn::Lit::Str(s) if s.value() == "CI"))
    })
}

fn is_ci_guard_call(call: &ExprCall) -> bool {
    let Some(path) = call_path(call) else {
        return false;
    };
    match path.last().map(String::as_str) {
        Some("is_ci") => true,
        Some("var" | "var_os") => first_ci_literal_arg(call),
        _ => false,
    }
}

fn if_chain_has_final_else(if_expr: &ExprIf) -> bool {
    match &if_expr.else_branch {
        None => false,
        Some((_, else_expr)) => match else_expr.as_ref() {
            Expr::If(nested) => if_chain_has_final_else(nested),
            _ => true,
        },
    }
}

struct FnVisitor<'a> {
    in_test: bool,
    rel: &'a str,
    is_err_lines: Vec<usize>,
    sleep_lines: Vec<usize>,
    cond_lines: Vec<usize>,
    color_lines: Vec<usize>,
    skip_lines: Vec<usize>,
    has_return: bool,
    cond_depth: usize,
    tokio_paused: bool,
    fn_has_ci_guard: bool,
}

impl FnVisitor<'_> {
    fn new(in_test: bool, start_paused: bool, rel: &str) -> FnVisitor<'_> {
        FnVisitor {
            in_test,
            rel,
            is_err_lines: Vec::new(),
            sleep_lines: Vec::new(),
            cond_lines: Vec::new(),
            color_lines: Vec::new(),
            skip_lines: Vec::new(),
            has_return: false,
            cond_depth: 0,
            tokio_paused: start_paused,
            fn_has_ci_guard: false,
        }
    }

    fn record_macro(&mut self, mac: &syn::Macro) {
        let Some(name) = macro_name(mac) else {
            return;
        };
        let line = mac.span().start().line;
        match name.as_str() {
            "assert" => {
                if let Some(args) = macro_args(mac)
                    && self.in_test
                    && args
                        .first()
                        .is_some_and(|expr| is_err_polarity(expr) == Some(true))
                {
                    self.is_err_lines.push(line);
                }
                if self.in_test && self.cond_depth > 0 {
                    self.cond_lines.push(line);
                }
            }
            "assert_eq" | "assert_ne" => {
                if let Some(args) = macro_args(mac)
                    && let (Some(left), Some(right)) = (args.first(), args.iter().nth(1))
                    && self.in_test
                    && is_err_assertion(&name, left, right)
                {
                    self.is_err_lines.push(line);
                }
                if self.in_test && self.cond_depth > 0 {
                    self.cond_lines.push(line);
                }
            }
            "eprintln" | "println" if self.in_test => {
                let lower = mac.tokens.to_string().to_lowercase();
                if lower.contains("skip") || lower.contains("not exercised") {
                    self.skip_lines.push(line);
                }
            }
            _ => {}
        }
    }

    fn record_call(&mut self, call: &ExprCall) {
        let Some(path) = call_path(call) else {
            return;
        };
        if is_ci_guard_call(call) {
            self.fn_has_ci_guard = true;
        }
        if path_ends_with(&path, &["time", "pause"]) {
            self.tokio_paused = true;
        } else if path_ends_with(&path, &["time", "resume"]) {
            self.tokio_paused = false;
        }
        if !self.in_test {
            return;
        }
        let thread_sleep = path_ends_with(&path, &["thread", "sleep"]);
        let tokio_sleep = path_ends_with(&path, &["time", "sleep"])
            || path_ends_with(&path, &["time", "sleep_until"]);
        if thread_sleep || (tokio_sleep && !self.tokio_paused) {
            self.sleep_lines.push(call.span().start().line);
        }
    }

    fn record_struct(&mut self, expr: &ExprStruct) {
        if self.in_test || self.rel == THEME_REL {
            return;
        }
        if expr
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "Hsla" || segment.ident == "Rgba")
        {
            self.color_lines.push(expr.span().start().line);
        }
    }

    fn isolated<F: FnOnce(&mut Self)>(&mut self, visit: F) {
        let saved = (
            self.has_return,
            self.cond_depth,
            self.tokio_paused,
            self.fn_has_ci_guard,
            std::mem::take(&mut self.skip_lines),
        );
        self.has_return = false;
        self.cond_depth = 0;
        self.tokio_paused = false;
        self.fn_has_ci_guard = false;
        visit(self);
        self.has_return = saved.0;
        self.cond_depth = saved.1;
        self.tokio_paused = saved.2;
        self.fn_has_ci_guard = saved.3;
        self.skip_lines = saved.4;
    }
}

impl<'ast> Visit<'ast> for FnVisitor<'_> {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        match expr {
            Expr::If(if_expr) => {
                let guarded = if_chain_has_final_else(if_expr);
                self.visit_expr(if_expr.cond.as_ref());
                if !guarded {
                    self.cond_depth += 1;
                }
                let saved_paused = self.tokio_paused;
                self.visit_block(&if_expr.then_branch);
                let then_paused = self.tokio_paused;
                let exit_paused = if let Some((_, else_expr)) = &if_expr.else_branch {
                    self.tokio_paused = saved_paused;
                    self.visit_expr(else_expr.as_ref());
                    then_paused && self.tokio_paused
                } else {
                    saved_paused && then_paused
                };
                self.tokio_paused = exit_paused;
                if !guarded {
                    self.cond_depth -= 1;
                }
                return;
            }
            Expr::Match(match_expr) => {
                self.visit_expr(match_expr.expr.as_ref());
                let saved_paused = self.tokio_paused;
                let mut arms_paused = !match_expr.arms.is_empty();
                for arm in &match_expr.arms {
                    self.tokio_paused = saved_paused;
                    if let syn::Pat::Guard(guard) = &arm.pat {
                        self.visit_expr(guard.guard.as_ref());
                    }
                    self.visit_expr(arm.body.as_ref());
                    arms_paused &= self.tokio_paused;
                }
                self.tokio_paused = arms_paused;
                return;
            }
            Expr::Loop(loop_expr) => {
                let saved_paused = self.tokio_paused;
                self.visit_block(&loop_expr.body);
                let body_paused = self.tokio_paused;
                self.tokio_paused = saved_paused && body_paused;
                return;
            }
            Expr::While(while_expr) => {
                self.visit_expr(while_expr.cond.as_ref());
                let saved_paused = self.tokio_paused;
                self.visit_block(&while_expr.body);
                let body_paused = self.tokio_paused;
                self.tokio_paused = saved_paused && body_paused;
                return;
            }
            Expr::ForLoop(for_expr) => {
                self.visit_expr(for_expr.expr.as_ref());
                let saved_paused = self.tokio_paused;
                self.visit_block(&for_expr.body);
                let body_paused = self.tokio_paused;
                self.tokio_paused = saved_paused && body_paused;
                return;
            }
            Expr::Macro(mac) => {
                self.record_macro(&mac.mac);
                visit::visit_expr_macro(self, mac);
                return;
            }
            Expr::Call(call) => {
                self.record_call(call);
                visit::visit_expr_call(self, call);
                return;
            }
            Expr::Struct(expr_struct) => {
                self.record_struct(expr_struct);
                visit::visit_expr_struct(self, expr_struct);
                return;
            }
            Expr::Closure(closure) => {
                self.isolated(|visitor| visit::visit_expr_closure(visitor, closure));
                return;
            }
            Expr::Return(_) => self.has_return = true,
            _ => {}
        }
        visit::visit_expr(self, expr);
    }

    fn visit_stmt_macro(&mut self, node: &'ast StmtMacro) {
        self.record_macro(&node.mac);
        visit::visit_stmt_macro(self, node);
    }

    fn visit_item(&mut self, node: &'ast Item) {
        match node {
            Item::Fn(f) => self.isolated(|visitor| visit::visit_item_fn(visitor, f)),
            Item::Impl(item) => self.isolated(|visitor| visit::visit_item_impl(visitor, item)),
            Item::Trait(item) => self.isolated(|visitor| visit::visit_item_trait(visitor, item)),
            Item::Mod(item) => self.isolated(|visitor| visit::visit_item_mod(visitor, item)),
            _ => visit::visit_item(self, node),
        }
    }
}

fn run_fn(
    name: &str,
    attrs: &[Attribute],
    block: &syn::Block,
    is_test: bool,
    rel: &str,
    out: &mut FileScan,
) {
    let mut visitor = FnVisitor::new(is_test, attr_start_paused(attrs), rel);
    visitor.visit_block(block);
    out.is_err += visitor.is_err_lines.len();
    out.sleep += visitor.sleep_lines.len();
    out.cond += visitor.cond_lines.len();
    out.failures.extend(visitor.color_lines.iter().map(|line| {
        format!("{rel}:{line}: raw GPUI color literal; use cairn_ui::theme semantic tokens")
    }));
    if is_test && !visitor.skip_lines.is_empty() && visitor.has_return && !visitor.fn_has_ci_guard {
        if SILENT_SKIP_EXEMPTIONS
            .iter()
            .any(|&(exempt_rel, exempt_name)| exempt_rel == rel && exempt_name == name)
        {
            out.exemptions.insert((rel.to_string(), name.to_string()));
        } else {
            out.failures.push(format!(
                "{rel}:{}: silent skip in `{name}` without a CI guard; panic in CI instead of returning",
                visitor.skip_lines[0]
            ));
        }
    }
}

fn run_production_expr(expr: &Expr, rel: &str, out: &mut FileScan) {
    let mut visitor = FnVisitor::new(false, true, rel);
    visitor.visit_expr(expr);
    out.failures.extend(visitor.color_lines.iter().map(|line| {
        format!("{rel}:{line}: raw GPUI color literal; use cairn_ui::theme semantic tokens")
    }));
}

fn walk_items(items: &[Item], parent_test: bool, rel: &str, out: &mut FileScan) {
    for item in items {
        walk_item(item, parent_test, rel, out);
    }
}

fn walk_item(item: &Item, parent_test: bool, rel: &str, out: &mut FileScan) {
    let test_item = parent_test || has_cfg_test(item_attrs(item));
    match item {
        Item::Fn(f) => run_fn(
            &f.sig.ident.to_string(),
            &f.attrs,
            &f.block,
            test_item || is_test_fn(&f.attrs),
            rel,
            out,
        ),
        Item::Mod(m) => {
            if let Some((_, items)) = &m.content {
                walk_items(items, test_item, rel, out);
            }
        }
        Item::Impl(i) => {
            for impl_item in &i.items {
                match impl_item {
                    ImplItem::Fn(f) => run_fn(
                        &f.sig.ident.to_string(),
                        &f.attrs,
                        &f.block,
                        test_item || has_cfg_test(&f.attrs) || is_test_fn(&f.attrs),
                        rel,
                        out,
                    ),
                    ImplItem::Const(c) if !(test_item || has_cfg_test(&c.attrs)) => {
                        run_production_expr(&c.expr, rel, out);
                    }
                    _ => {}
                }
            }
        }
        Item::Trait(t) => {
            for trait_item in &t.items {
                match trait_item {
                    TraitItem::Fn(f) => {
                        if let Some(block) = &f.default {
                            run_fn(
                                &f.sig.ident.to_string(),
                                &f.attrs,
                                block,
                                test_item || has_cfg_test(&f.attrs) || is_test_fn(&f.attrs),
                                rel,
                                out,
                            );
                        }
                    }
                    TraitItem::Const(c)
                        if !(test_item || has_cfg_test(&c.attrs))
                            && let Some((_, expr)) = &c.default =>
                    {
                        run_production_expr(expr, rel, out);
                    }
                    _ => {}
                }
            }
        }
        Item::Const(c) if !test_item => {
            run_production_expr(&c.expr, rel, out);
        }
        Item::Static(s) if !test_item => {
            run_production_expr(&s.expr, rel, out);
        }
        _ => {}
    }
}

fn scan_source(rel: &str, source: &str) -> Result<FileScan, String> {
    let parsed =
        syn::parse_file(source).map_err(|err| format!("{rel}: unable to parse Rust: {err}"))?;
    let mut out = FileScan::default();
    walk_items(&parsed.items, is_standalone_test_file(rel), rel, &mut out);
    let mut doc_visitor = DocFenceVisitor { lines: Vec::new() };
    doc_visitor.visit_file(&parsed);
    out.doctest_lines = doc_visitor.lines;
    Ok(out)
}

fn is_runnable_doctest_info(info: &str) -> bool {
    let tokens: Vec<String> = info
        .split(|ch: char| ch == ',' || ch.is_whitespace())
        .filter(|part| !part.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    if tokens.is_empty() {
        return true;
    }
    if tokens.iter().any(|token| token == "ignore") {
        return false;
    }
    tokens.iter().all(|token| {
        matches!(
            token.as_str(),
            "rust"
                | "no_run"
                | "should_panic"
                | "compile_fail"
                | "standalone_crate"
                | "test_harness"
                | "edition2015"
                | "edition2018"
                | "edition2021"
                | "edition2024"
        )
    })
}

fn find_runnable_doctest_lines(attrs: &[Attribute], out: &mut Vec<usize>) {
    let mut open_ticks: Option<usize> = None;
    for attr in attrs {
        if !attr.path().is_ident("doc") {
            continue;
        }
        let Meta::NameValue(nv) = &attr.meta else {
            continue;
        };
        let Expr::Lit(ExprLit {
            lit: Lit::Str(lit), ..
        }) = &nv.value
        else {
            continue;
        };
        let start_line = nv.value.span().start().line;
        for (offset, line) in lit.value().lines().enumerate() {
            let trimmed = line.trim_start();
            let tick_count = trimmed.bytes().take_while(|byte| *byte == b'`').count();
            if tick_count < 3 {
                continue;
            }
            let rest = &trimmed[tick_count..];
            if let Some(open) = open_ticks {
                if tick_count >= open && rest.trim().is_empty() {
                    open_ticks = None;
                }
                continue;
            }
            if rest.contains('`') {
                continue;
            }
            open_ticks = Some(tick_count);
            if is_runnable_doctest_info(rest) {
                out.push(start_line + offset);
            }
        }
    }
}

struct DocFenceVisitor {
    lines: Vec<usize>,
}

impl<'ast> Visit<'ast> for DocFenceVisitor {
    fn visit_file(&mut self, node: &'ast File) {
        find_runnable_doctest_lines(&node.attrs, &mut self.lines);
        visit::visit_file(self, node);
    }

    fn visit_item(&mut self, node: &'ast Item) {
        find_runnable_doctest_lines(item_attrs(node), &mut self.lines);
        visit::visit_item(self, node);
    }

    fn visit_impl_item(&mut self, node: &'ast ImplItem) {
        let attrs = match node {
            ImplItem::Const(item) => &item.attrs,
            ImplItem::Fn(item) => &item.attrs,
            ImplItem::Type(item) => &item.attrs,
            ImplItem::Macro(item) => &item.attrs,
            _ => &[][..],
        };
        find_runnable_doctest_lines(attrs, &mut self.lines);
        visit::visit_impl_item(self, node);
    }

    fn visit_trait_item(&mut self, node: &'ast TraitItem) {
        let attrs = match node {
            TraitItem::Const(item) => &item.attrs,
            TraitItem::Fn(item) => &item.attrs,
            TraitItem::Type(item) => &item.attrs,
            TraitItem::Macro(item) => &item.attrs,
            _ => &[][..],
        };
        find_runnable_doctest_lines(attrs, &mut self.lines);
        visit::visit_trait_item(self, node);
    }

    fn visit_foreign_item(&mut self, node: &'ast ForeignItem) {
        let attrs = match node {
            ForeignItem::Fn(item) => &item.attrs,
            ForeignItem::Static(item) => &item.attrs,
            ForeignItem::Type(item) => &item.attrs,
            ForeignItem::Macro(item) => &item.attrs,
            _ => &[][..],
        };
        find_runnable_doctest_lines(attrs, &mut self.lines);
        visit::visit_foreign_item(self, node);
    }

    fn visit_field(&mut self, node: &'ast Field) {
        find_runnable_doctest_lines(&node.attrs, &mut self.lines);
        visit::visit_field(self, node);
    }

    fn visit_variant(&mut self, node: &'ast Variant) {
        find_runnable_doctest_lines(&node.attrs, &mut self.lines);
        visit::visit_variant(self, node);
    }
}

fn collect_crate_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("{}: {err}", dir.display()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|err| format!("{}: {err}", path.display()))?;
        if file_type.is_dir() {
            collect_crate_rs_files(&path, out)?;
        } else if file_type.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("rs")
        {
            out.push(path);
        }
    }
    Ok(())
}

fn check_crate_doctests_and_entrypoints(
    workspace: &Path,
    prescanned_doctests: &BTreeMap<String, Vec<usize>>,
    failures: &mut Vec<String>,
) -> Result<(), String> {
    let manifests = xtask::versioning::workspace_members(workspace)?;
    for manifest_path in manifests {
        let rel_manifest = normalize_rel(workspace, &manifest_path);
        let content =
            fs::read_to_string(&manifest_path).map_err(|err| format!("{rel_manifest}: {err}"))?;
        let parsed: toml::Table = content
            .parse()
            .map_err(|err| format!("{rel_manifest}: invalid TOML: {err}"))?;
        let Some(crate_dir) = manifest_path.parent() else {
            continue;
        };
        let crate_rel = normalize_rel(workspace, crate_dir);

        let doctest_disabled = parsed
            .get("lib")
            .and_then(toml::Value::as_table)
            .and_then(|lib| lib.get("doctest"))
            .and_then(toml::Value::as_bool)
            == Some(false);
        if doctest_disabled {
            let src_dir = crate_dir.join("src");
            if src_dir.is_dir() {
                let mut rs_files = Vec::new();
                collect_crate_rs_files(&src_dir, &mut rs_files)?;
                rs_files.sort();
                let bin_dir = src_dir.join("bin");
                let main_rs = src_dir.join("main.rs");
                for rs_file in rs_files {
                    if rs_file == main_rs || rs_file.starts_with(&bin_dir) {
                        continue;
                    }
                    let rel_file = normalize_rel(workspace, &rs_file);
                    let lines = if let Some(cached) = prescanned_doctests.get(&rel_file) {
                        cached.clone()
                    } else {
                        let source = fs::read_to_string(&rs_file)
                            .map_err(|err| format!("{rel_file}: {err}"))?;
                        let syntax = syn::parse_file(&source)
                            .map_err(|err| format!("{rel_file}: unable to parse Rust: {err}"))?;
                        let mut visitor = DocFenceVisitor { lines: Vec::new() };
                        visitor.visit_file(&syntax);
                        visitor.lines
                    };
                    for line in lines {
                        failures.push(format!(
                            "{rel_file}:{line}: runnable doctest code block in `[lib]` with `doctest = false` (tag as `text`/`ignore` or remove fence)"
                        ));
                    }
                }
            }
        }

        let tests_dir = crate_dir.join("tests");
        if tests_dir.is_dir() {
            let mut entrypoints = Vec::new();
            let entries =
                fs::read_dir(&tests_dir).map_err(|err| format!("{crate_rel}/tests: {err}"))?;
            for entry in entries {
                let entry = entry.map_err(|err| format!("{crate_rel}/tests: {err}"))?;
                let path = entry.path();
                let file_type = entry
                    .file_type()
                    .map_err(|err| format!("{}: {err}", path.display()))?;
                if file_type.is_file()
                    && path.extension().and_then(|ext| ext.to_str()) == Some("rs")
                {
                    entrypoints.push(entry.file_name().to_string_lossy().into_owned());
                } else if file_type.is_dir() && path.join("main.rs").is_file() {
                    entrypoints.push(format!("{}/main.rs", entry.file_name().to_string_lossy()));
                }
            }
            entrypoints.sort();
            if entrypoints.len() > 1 {
                failures.push(format!(
                    "{crate_rel}/tests has {} integration test targets ({}); consolidate into a single entrypoint",
                    entrypoints.len(),
                    entrypoints.join(", ")
                ));
            }
        }
    }
    Ok(())
}

pub fn check_tests(workspace: &Path) -> Result<(), String> {
    let summary = check_tests_summary(workspace)?;
    xtask::output::print_gate_pass(xtask::output::OutputMode::from_env(), "tests", &summary);
    Ok(())
}

pub(crate) fn check_tests_summary(workspace: &Path) -> Result<String, String> {
    let mut files = collect_rust_files(workspace)?;
    files.sort();
    files.dedup();
    let crate_files: Vec<(std::path::PathBuf, String)> = files
        .into_iter()
        .filter_map(|file| {
            let rel = normalize_rel(workspace, &file);
            rel.starts_with("crates/").then_some((file, rel))
        })
        .collect();
    let scanned_files = crate::gate_common::parallel_try_map(&crate_files, |(file, rel)| {
        let source = fs::read_to_string(file).map_err(|err| format!("{rel}: {err}"))?;
        let scan = scan_source(rel, &source)?;
        Ok((rel.clone(), scan))
    })?;
    let mut report = ScanReport::default();
    for (rel, scan) in scanned_files {
        report.scanned += 1;
        merge_count(&mut report.is_err, &rel, scan.is_err);
        merge_count(&mut report.sleep, &rel, scan.sleep);
        merge_count(&mut report.cond, &rel, scan.cond);
        report.exemptions.extend(scan.exemptions);
        report.failures.extend(scan.failures);
        report.doctest_lines.insert(rel, scan.doctest_lines);
    }
    check_crate_doctests_and_entrypoints(workspace, &report.doctest_lines, &mut report.failures)?;
    report.failures.extend(zero_baseline_ratchet(
        "bare is_err assertion",
        "rewrite as `let err = ...expect_err(...); assert!(matches!(err, ...));`",
        &report.is_err,
        BARE_IS_ERR_BASELINE,
    ));
    report.failures.extend(zero_baseline_ratchet(
        "real test sleep",
        "replace it with tokio::sync::Notify/oneshot or enable the virtual clock",
        &report.sleep,
        TEST_SLEEP_BASELINE,
    ));
    report.failures.extend(zero_baseline_ratchet(
        "isolated conditional assertion",
        "replace it with `let ... else { panic!(...) }` or `expect(...)`",
        &report.cond,
        CONDITIONAL_ASSERT_BASELINE,
    ));
    report.failures.extend(check_exemptions(
        "silent-skip exemption",
        SILENT_SKIP_EXEMPTIONS,
        &report.exemptions,
    ));
    if report.failures.is_empty() {
        return Ok(format!(
            "{} files scanned (is_err={}, sleep={}, cond={})",
            xtask::output::format_count(report.scanned),
            report.is_err.values().sum::<usize>(),
            report.sleep.values().sum::<usize>(),
            report.cond.values().sum::<usize>(),
        ));
    }
    Err(format!(
        "{} tests gate violation(s):\n  {}",
        report.failures.len(),
        report.failures.join("\n  ")
    ))
}

fn merge_count(map: &mut BTreeMap<String, usize>, rel: &str, count: usize) {
    if count > 0 {
        map.insert(rel.to_string(), count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(rel: &str, source: &str) -> FileScan {
        scan_source(rel, source).expect("scan source")
    }

    #[test]
    fn ci_guards_are_recognized_in_ast_form() {
        for guard in [
            "std::env::var(\"CI\").is_ok()",
            "std::env::var_os(\"CI\").is_some()",
        ] {
            let source = format!(
                "#[cfg(test)]\nmod tests {{\n    #[test]\n    fn t() {{\n        if {guard} {{ panic!(\"missing fixture\"); }}\n        eprintln!(\"skipping locally\");\n        return;\n    }}\n}}\n"
            );
            assert!(
                scan("crates/demo/src/lib.rs", &source).failures.is_empty(),
                "{guard}"
            );
        }
        let helper = "#[cfg(test)]\nmod tests {\n    fn is_ci() -> bool { true }\n    #[test]\n    fn t() { if is_ci() { panic!(\"x\"); } eprintln!(\"not exercised\"); return; }\n}\n";
        assert!(scan("crates/demo/src/lib.rs", helper).failures.is_empty());
        let unrelated = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() { let _ = std::env::var(\"HOME\"); eprintln!(\"skipping\"); return; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", unrelated).failures.len(), 1);
    }

    #[test]
    fn thread_sleep_is_never_exempted_by_the_virtual_clock() {
        let thread = "#[cfg(test)]\nmod tests {\n    #[tokio::test(start_paused = true)]\n    async fn t() { std::thread::sleep(std::time::Duration::from_millis(1)); }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", thread).sleep, 1);

        let paused = "#[cfg(test)]\nmod tests {\n    #[tokio::test(start_paused = true)]\n    async fn t() { tokio::time::sleep(std::time::Duration::from_millis(1)).await; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", paused).sleep, 0);

        let unpaused = "#[cfg(test)]\nmod tests {\n    #[tokio::test(start_paused = false)]\n    async fn t() { tokio::time::sleep(std::time::Duration::from_millis(1)).await; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", unpaused).sleep, 1);
    }

    #[test]
    fn pause_only_exempts_later_tokio_sleeps() {
        let before_pause = "#[cfg(test)]\nmod tests {\n    #[tokio::test]\n    async fn t() { tokio::time::sleep(std::time::Duration::from_millis(1)).await; tokio::time::pause(); }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", before_pause).sleep, 1);

        let after_pause = "#[cfg(test)]\nmod tests {\n    #[tokio::test]\n    async fn t() { tokio::time::pause(); tokio::time::sleep(std::time::Duration::from_millis(1)).await; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", after_pause).sleep, 0);

        let resumed = "#[cfg(test)]\nmod tests {\n    #[tokio::test]\n    async fn t() { tokio::time::pause(); tokio::time::resume(); tokio::time::sleep(std::time::Duration::from_millis(1)).await; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", resumed).sleep, 1);

        let short_path = "#[cfg(test)]\nmod tests {\n    #[tokio::test]\n    async fn t() { time::pause(); time::sleep(std::time::Duration::from_millis(1)).await; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", short_path).sleep, 0);
    }

    #[test]
    fn else_if_chains_without_a_final_else_count_every_branch() {
        let unguarded = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t(v: Option<u8>) {\n        if v.is_some() {\n            assert!(true);\n        } else if v.is_none() {\n            assert!(false);\n        }\n    }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", unguarded).cond, 2);

        let guarded = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t(v: Option<u8>) {\n        if v.is_some() {\n            assert!(true);\n        } else if v.is_none() {\n            assert!(false);\n        } else {\n            assert!(true);\n        }\n    }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", guarded).cond, 0);
    }

    #[test]
    fn returns_inside_closures_and_local_fns_do_not_poison_the_outer_skip() {
        let closure = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        let f = || { return 1; };\n        eprintln!(\"skipping the fixture\");\n        assert_eq!(f(), 1);\n    }\n}\n";
        assert!(scan("crates/demo/src/lib.rs", closure).failures.is_empty());

        let local_fn = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        fn helper() -> u8 { return 1; }\n        eprintln!(\"skipping the fixture\");\n        assert_eq!(helper(), 1);\n    }\n}\n";
        assert!(scan("crates/demo/src/lib.rs", local_fn).failures.is_empty());
    }

    #[test]
    fn assert_polarity_follows_the_ast() {
        let source = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t(res: Result<u8, u8>, flag: bool) {\n        assert!(res.is_ok(), \"expected .is_err() here\");\n        assert!(!res.is_err());\n        assert_eq!(res.is_err(), false);\n        assert_ne!(res.is_err(), true);\n        assert_eq!(!res.is_err(), true);\n        assert_ne!(!res.is_err(), false);\n        assert_eq!(res.is_err(), flag);\n        assert_eq!(res.is_err(), true);\n        assert_eq!(true, res.is_err());\n        assert_ne!(res.is_err(), false);\n        assert!(res.is_err());\n    }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", source).is_err, 4);
    }

    #[test]
    fn start_paused_resume_reenables_sleep_detection() {
        let source = "#[cfg(test)]\nmod tests {\n    #[tokio::test(start_paused = true)]\n    async fn t() { tokio::time::resume(); tokio::time::sleep(std::time::Duration::from_millis(1)).await; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", source).sleep, 1);
    }

    #[test]
    fn branch_and_loop_pause_state_stays_conservative() {
        let if_without_else = "#[cfg(test)]\nmod tests {\n    #[tokio::test]\n    async fn t(cond: bool) { if cond { tokio::time::pause(); } tokio::time::sleep(std::time::Duration::from_millis(1)).await; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", if_without_else).sleep, 1);

        let else_branch = "#[cfg(test)]\nmod tests {\n    #[tokio::test]\n    async fn t(cond: bool) { if cond { tokio::time::pause(); } else { tokio::time::sleep(std::time::Duration::from_millis(1)).await; } }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", else_branch).sleep, 1);

        let both_branches = "#[cfg(test)]\nmod tests {\n    #[tokio::test]\n    async fn t(cond: bool) { if cond { tokio::time::pause(); } else { tokio::time::pause(); } tokio::time::sleep(std::time::Duration::from_millis(1)).await; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", both_branches).sleep, 0);

        let partial_match = "#[cfg(test)]\nmod tests {\n    #[tokio::test]\n    async fn t(cond: bool) { match cond { true => { tokio::time::pause(); } false => {} } tokio::time::sleep(std::time::Duration::from_millis(1)).await; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", partial_match).sleep, 1);

        let full_match = "#[cfg(test)]\nmod tests {\n    #[tokio::test]\n    async fn t(cond: bool) { match cond { true => { tokio::time::pause(); } false => { tokio::time::pause(); } } tokio::time::sleep(std::time::Duration::from_millis(1)).await; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", full_match).sleep, 0);

        let loop_body = "#[cfg(test)]\nmod tests {\n    #[tokio::test]\n    async fn t(cond: bool) { while cond { tokio::time::pause(); } tokio::time::sleep(std::time::Duration::from_millis(1)).await; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", loop_body).sleep, 1);
    }

    #[test]
    fn match_guard_pause_state_is_conservative() {
        let partial_guard = "#[cfg(test)]\nmod tests {\n    #[tokio::test]\n    async fn t(cond: bool) { match cond { true if { tokio::time::pause(); true } => {} false => {} } tokio::time::sleep(std::time::Duration::from_millis(1)).await; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", partial_guard).sleep, 1);

        let full_guard = "#[cfg(test)]\nmod tests {\n    #[tokio::test]\n    async fn t(cond: bool) { match cond { true if { tokio::time::pause(); true } => {} false if { tokio::time::pause(); true } => {} } tokio::time::sleep(std::time::Duration::from_millis(1)).await; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", full_guard).sleep, 0);
    }

    #[test]
    fn assertions_inside_if_conditions_are_not_conditional() {
        let source = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t(v: u8) {\n        if { assert!(v > 0); v > 0 } { }\n    }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", source).cond, 0);
    }

    #[test]
    fn closure_ci_guards_do_not_cover_the_outer_silent_skip() {
        let source = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        let _guard = || std::env::var(\"CI\").is_ok();\n        eprintln!(\"skipping the fixture\");\n        return;\n    }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", source).failures.len(), 1);
    }

    #[test]
    fn impl_and_trait_members_respect_cfg_test_and_production_constants() {
        let helper = "struct S;\nimpl S {\n    #[cfg(test)]\n    fn helper(res: Result<u8, u8>) { assert!(res.is_err()); }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", helper).is_err, 1);

        let inherent = "struct S;\nimpl S {\n    const C: usize = { let _ = Hsla { h: 0.0, s: 0.0, l: 0.0, a: 1.0 }; 0 };\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", inherent).failures.len(), 1);

        let trait_const =
            "trait T {\n    const C: usize = { let _ = Rgba { r: 0, g: 0, b: 0, a: 0 }; 0 };\n}\n";
        assert_eq!(
            scan("crates/demo/src/lib.rs", trait_const).failures.len(),
            1
        );
    }

    #[test]
    fn silent_skips_need_a_ci_guard_or_an_exemption_and_record_usage() {
        let bare = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        eprintln!(\"skipping in the sandbox\");\n        return;\n    }\n}\n";
        let scanned = scan("crates/demo/src/lib.rs", bare);
        assert_eq!(scanned.failures.len(), 1);
        assert!(scanned.failures[0].contains("silent skip"));

        let (exempt_rel, exempt_name) = SILENT_SKIP_EXEMPTIONS[0];
        let exempt = format!(
            "#[cfg(test)]\nmod tests {{\n    #[test]\n    fn {exempt_name}() {{\n        eprintln!(\"check not exercised\");\n        return;\n    }}\n}}\n"
        );
        let scanned = scan(exempt_rel, &exempt);
        assert!(scanned.failures.is_empty());
        assert!(
            scanned
                .exemptions
                .contains(&(exempt_rel.to_string(), exempt_name.to_string()))
        );
    }

    #[test]
    fn stale_or_duplicate_exemptions_are_rejected() {
        let errors = check_exemptions(
            "silent-skip exemption",
            SILENT_SKIP_EXEMPTIONS,
            &BTreeSet::new(),
        );
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("stale"));

        let (exempt_rel, exempt_name) = SILENT_SKIP_EXEMPTIONS[0];
        let guarded = format!(
            "#[cfg(test)]\nmod tests {{\n    fn is_ci() -> bool {{ true }}\n    #[test]\n    fn {exempt_name}() {{\n        if is_ci() {{ panic!(\"missing fixture\"); }}\n        eprintln!(\"not exercised\");\n        return;\n    }}\n}}\n"
        );
        let scanned = scan(exempt_rel, &guarded);
        assert!(scanned.failures.is_empty());
        assert!(
            scanned.exemptions.is_empty(),
            "an exemption guarded by CI must no longer count as used"
        );

        let duplicate: &[(&str, &str)] = &[("a", "b"), ("a", "b")];
        let used = BTreeSet::from([("a".to_string(), "b".to_string())]);
        let errors = check_exemptions("k", duplicate, &used);
        assert!(errors.iter().any(|error| error.contains("duplicate")));
    }

    #[test]
    fn cfg_test_regions_follow_the_visibility_predicate() {
        let counted = "#[cfg(all(test, windows))]\nmod tests {\n    #[test]\n    fn t() {\n        assert!(Err::<u8, u8>(1).is_err());\n    }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", counted).is_err, 1);
        let production = "#[cfg(not(test))]\nmod live {\n    fn t() {\n        assert!(Err::<u8, u8>(1).is_err());\n    }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", production).is_err, 0);
        let leading_use = "#[cfg(test)]\nuse std::fmt;\nfn live() {\n    assert!(Err::<u8, u8>(1).is_err());\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", leading_use).is_err, 0);
    }

    #[test]
    fn raw_color_literals_are_rejected_only_in_production() {
        let literal = "fn f() -> Hsla { Hsla { h: 0.0, s: 0.0, l: 0.0, a: 1.0 } }";
        let source = format!(
            "{literal}\n#[cfg(test)]\nmod tests {{\n    fn t() -> Rgba {{ Rgba {{ r: 0, g: 0, b: 0, a: 0 }} }}\n}}\n"
        );
        let production = scan("crates/demo/src/lib.rs", &source);
        assert_eq!(production.failures.len(), 1);
        assert!(production.failures[0].contains("cairn_ui::theme"));
        assert!(scan(THEME_REL, literal).failures.is_empty());
        let signature_only = scan(
            "crates/demo/src/lib.rs",
            "fn g() -> Hsla { crate::tokens::surface() }\n",
        );
        assert!(signature_only.failures.is_empty());
    }

    #[test]
    fn disabled_doctest_libs_reject_runnable_fences_and_multiple_integration_targets() {
        let temp = tempfile::tempdir().expect("tempdir");
        fs::write(
            temp.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/demo\"]\n",
        )
        .expect("root cargo");
        let demo = temp.path().join("crates/demo");
        fs::create_dir_all(demo.join("src")).expect("src dir");
        fs::create_dir_all(demo.join("tests/common")).expect("helper dir");
        fs::create_dir_all(demo.join("tests/suite")).expect("suite dir");

        fs::write(
            demo.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[lib]\ndoctest = false\n",
        )
        .expect("demo cargo");
        fs::write(
            demo.join("src/lib.rs"),
            "/// Safe text fence:\n/// ```text\n/// foo\n/// ```\npub fn ok() {}\n",
        )
        .expect("ok lib");
        fs::write(demo.join("tests/common/mod.rs"), "pub fn helper() {}\n").expect("helper");
        fs::write(demo.join("tests/alpha.rs"), "#[test]\nfn a() {}\n").expect("alpha");

        let empty_cache = BTreeMap::new();
        let mut ok_failures = Vec::new();
        check_crate_doctests_and_entrypoints(temp.path(), &empty_cache, &mut ok_failures)
            .expect("run check");
        assert!(
            ok_failures.is_empty(),
            "unexpected failures: {ok_failures:?}"
        );

        fs::write(
            demo.join("src/lib.rs"),
            "/// Runnable block:\n/// ```\n/// let x = 1;\n/// ```\npub fn bad() {}\n",
        )
        .expect("bad lib");
        fs::write(demo.join("tests/suite/main.rs"), "#[test]\nfn b() {}\n").expect("suite main");

        let mut failures = Vec::new();
        check_crate_doctests_and_entrypoints(temp.path(), &empty_cache, &mut failures)
            .expect("run check");
        assert!(
            failures.iter().any(|msg| msg.contains("doctest = false")),
            "expected doctest gate failure: {failures:?}"
        );
        assert!(
            failures
                .iter()
                .any(|msg| msg.contains("integration test targets")),
            "expected integration entrypoint failure: {failures:?}"
        );
    }
}

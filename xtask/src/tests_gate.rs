// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Test-quality gate: silent skips, bare `is_err` assertions, real sleeps, conditional
//! assertions and raw GPUI color literals.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Attribute, Expr, ExprCall, ExprStruct, ImplItem, Item, StmtMacro, TraitItem};

use crate::hygiene_check::{ScannedSource, collect_rust_files, scan_rust_source};
use crate::visibility::has_cfg_test;

const THEME_REL: &str = "crates/cairn-ui/src/theme.rs";

const SILENT_SKIP_EXEMPTIONS: &[(&str, &str)] = &[(
    "crates/cairn-service/src/security.rs",
    "an_existing_but_unlistable_tree_is_enforced_rather_than_failed_to_create",
)];

const BARE_IS_ERR_BASELINE: &[(&str, usize)] = &[
    ("crates/cairn-app/src/service/elevation.rs", 1),
    ("crates/cairn-app/src/shell/assets.rs", 1),
    ("crates/cairn-app/src/shell/bin_commands.rs", 1),
    ("crates/cairn-app/src/shell/os.rs", 8),
    ("crates/cairn-app/src/shell/settings.rs", 1),
    ("crates/cairn-cli/src/tests.rs", 3),
    ("crates/cairn-content/src/indexer.rs", 2),
    ("crates/cairn-ntfs/src/boot_sector.rs", 5),
    ("crates/cairn-ntfs/src/mft_reader.rs", 3),
    ("crates/cairn-ntfs/src/runlist.rs", 4),
    ("crates/cairn-ntfs/src/usn.rs", 1),
    ("crates/cairn-protocol/src/codec.rs", 1),
    ("crates/cairn-service/src/caller_auth.rs", 3),
    ("crates/cairn-service/src/config.rs", 4),
    ("crates/cairn-service/src/persistence.rs", 2),
    ("crates/cairn-service/src/sync_engine/folder_source.rs", 2),
    ("crates/cairn-service/src/sync_engine/tests/engine.rs", 1),
    ("crates/cairn-service/tests/platform_seam.rs", 1),
    ("crates/cairn-setup/src/platform.rs", 2),
    ("crates/cairn-worker/src/main.rs", 2),
];

const TEST_SLEEP_BASELINE: &[(&str, usize)] = &[
    ("crates/cairn-client/tests/session_seam.rs", 1),
    ("crates/cairn-service/src/pipe_server/tests.rs", 3),
    ("crates/cairn-service/src/sync_engine/worker_runner.rs", 1),
];

const CONDITIONAL_ASSERT_BASELINE: &[(&str, usize)] = &[
    ("crates/cairn-app/src/shell/accessibility.rs", 3),
    ("crates/cairn-core/src/property_store.rs", 1),
    ("crates/cairn-service/src/security.rs", 3),
    ("crates/cairn-ui/src/theme.rs", 1),
];

#[derive(Default)]
struct FileScan {
    is_err: usize,
    sleep: usize,
    cond: usize,
    failures: Vec<String>,
}

#[derive(Default)]
struct ScanReport {
    scanned: usize,
    is_err: BTreeMap<String, usize>,
    sleep: BTreeMap<String, usize>,
    cond: BTreeMap<String, usize>,
    failures: Vec<String>,
}

fn normalize_rel(workspace: &Path, file: &Path) -> String {
    file.strip_prefix(workspace)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/")
}

fn is_standalone_test_file(rel: &str) -> bool {
    if rel.split('/').any(|segment| segment == "tests") {
        return true;
    }
    rel.rsplit('/')
        .next()
        .is_some_and(|file| file.ends_with("tests.rs"))
}

fn item_attrs(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(i) => &i.attrs,
        Item::Enum(i) => &i.attrs,
        Item::ExternCrate(i) => &i.attrs,
        Item::Fn(i) => &i.attrs,
        Item::ForeignMod(i) => &i.attrs,
        Item::Impl(i) => &i.attrs,
        Item::Macro(i) => &i.attrs,
        Item::Mod(i) => &i.attrs,
        Item::Static(i) => &i.attrs,
        Item::Struct(i) => &i.attrs,
        Item::Trait(i) => &i.attrs,
        Item::TraitAlias(i) => &i.attrs,
        Item::Type(i) => &i.attrs,
        Item::Union(i) => &i.attrs,
        Item::Use(i) => &i.attrs,
        _ => &[],
    }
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
        match &attr.meta {
            syn::Meta::List(list) => {
                let text = list.tokens.to_string();
                text.contains("start_paused") && text.contains("true")
            }
            _ => false,
        }
    })
}

fn macro_name(mac: &syn::Macro) -> Option<String> {
    mac.path
        .segments
        .last()
        .map(|segment| segment.ident.to_string())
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

struct FnVisitor<'a> {
    in_test: bool,
    virtual_time: bool,
    rel: &'a str,
    is_err_lines: Vec<usize>,
    sleep_lines: Vec<usize>,
    cond_lines: Vec<usize>,
    color_lines: Vec<usize>,
    skip_lines: Vec<usize>,
    has_return: bool,
    cond_depth: usize,
}

impl FnVisitor<'_> {
    fn record_macro(&mut self, mac: &syn::Macro) {
        let Some(name) = macro_name(mac) else {
            return;
        };
        let text = mac.tokens.to_string();
        let lower = text.to_lowercase();
        let line = mac.span().start().line;
        match name.as_str() {
            "assert" => {
                let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                if self.in_test && compact.contains(".is_err()") {
                    self.is_err_lines.push(line);
                }
                if self.in_test && self.cond_depth > 0 {
                    self.cond_lines.push(line);
                }
            }
            "assert_eq" | "assert_ne" => {
                if self.in_test && self.cond_depth > 0 {
                    self.cond_lines.push(line);
                }
            }
            "eprintln" | "println"
                if self.in_test && (lower.contains("skip") || lower.contains("not exercised")) =>
            {
                self.skip_lines.push(line);
            }
            _ => {}
        }
    }

    fn record_call(&mut self, call: &ExprCall) {
        if !self.in_test || self.virtual_time {
            return;
        }
        if let Some(path) = call_path(call)
            && (path_ends_with(&path, &["thread", "sleep"])
                || path_ends_with(&path, &["tokio", "time", "sleep"]))
        {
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
}

impl<'ast> Visit<'ast> for FnVisitor<'_> {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        match expr {
            Expr::If(if_expr) => {
                self.visit_expr(if_expr.cond.as_ref());
                let scoped = if_expr.else_branch.is_none();
                if scoped {
                    self.cond_depth += 1;
                }
                self.visit_block(&if_expr.then_branch);
                if scoped {
                    self.cond_depth -= 1;
                }
                if let Some((_, else_expr)) = &if_expr.else_branch {
                    self.visit_expr(else_expr.as_ref());
                }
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
            Expr::Return(_) => self.has_return = true,
            _ => {}
        }
        visit::visit_expr(self, expr);
    }

    fn visit_stmt_macro(&mut self, node: &'ast StmtMacro) {
        self.record_macro(&node.mac);
        visit::visit_stmt_macro(self, node);
    }
}

struct BlockProbe {
    found: bool,
}

impl<'ast> Visit<'ast> for BlockProbe {
    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if call_path(call)
            .map(|path| path_ends_with(&path, &["tokio", "time", "pause"]))
            .unwrap_or(false)
        {
            self.found = true;
        }
        visit::visit_expr_call(self, call);
    }
}

fn block_has_pause(block: &syn::Block) -> bool {
    let mut probe = BlockProbe { found: false };
    probe.visit_block(block);
    probe.found
}

struct ScanCtx<'a> {
    rel: &'a str,
    scanned: &'a ScannedSource,
}

fn run_fn(
    name: &str,
    span: proc_macro2::Span,
    attrs: &[Attribute],
    block: &syn::Block,
    is_test: bool,
    ctx: &ScanCtx<'_>,
    out: &mut FileScan,
) {
    let mut visitor = FnVisitor {
        in_test: is_test,
        virtual_time: attr_start_paused(attrs) || block_has_pause(block),
        rel: ctx.rel,
        is_err_lines: Vec::new(),
        sleep_lines: Vec::new(),
        cond_lines: Vec::new(),
        color_lines: Vec::new(),
        skip_lines: Vec::new(),
        has_return: false,
        cond_depth: 0,
    };
    visitor.visit_block(block);
    out.is_err += visitor.is_err_lines.len();
    out.sleep += visitor.sleep_lines.len();
    out.cond += visitor.cond_lines.len();
    out.failures.extend(visitor.color_lines.iter().map(|line| {
        let rel = ctx.rel;
        format!("{rel}:{line}: raw GPUI color literal; use cairn_ui::theme semantic tokens")
    }));
    if is_test
        && !visitor.skip_lines.is_empty()
        && visitor.has_return
        && !silent_exempt(ctx.rel, name)
        && !fn_code_has_ci(ctx.scanned, span)
    {
        let rel = ctx.rel;
        out.failures.push(format!(
            "{rel}:{}: silent skip in `{name}` without a CI guard; panic in CI instead of returning",
            visitor.skip_lines[0]
        ));
    }
}

fn silent_exempt(rel: &str, name: &str) -> bool {
    SILENT_SKIP_EXEMPTIONS
        .iter()
        .any(|&(exempt_rel, exempt_name)| exempt_rel == rel && exempt_name == name)
}

fn fn_code_has_ci(scanned: &ScannedSource, span: proc_macro2::Span) -> bool {
    let start = span.start().line;
    let end = span.end().line.max(start);
    scanned
        .code_lines
        .iter()
        .filter(|(line, _)| *line >= start && *line <= end)
        .any(|(_, code)| {
            code.contains("var_os(\"CI\")")
                || code.contains("var(\"CI\")")
                || code.contains("is_ci()")
        })
}

fn walk_items(items: &[Item], parent_test: bool, ctx: &ScanCtx<'_>, out: &mut FileScan) {
    for item in items {
        walk_item(item, parent_test, ctx, out);
    }
}

fn walk_item(item: &Item, parent_test: bool, ctx: &ScanCtx<'_>, out: &mut FileScan) {
    let test_item = parent_test || has_cfg_test(item_attrs(item));
    match item {
        Item::Fn(f) => run_fn(
            &f.sig.ident.to_string(),
            item.span(),
            &f.attrs,
            &f.block,
            test_item || is_test_fn(&f.attrs),
            ctx,
            out,
        ),
        Item::Mod(m) => {
            if let Some((_, items)) = &m.content {
                walk_items(items, test_item, ctx, out);
            }
        }
        Item::Impl(i) => {
            for impl_item in &i.items {
                if let ImplItem::Fn(f) = impl_item {
                    run_fn(
                        &f.sig.ident.to_string(),
                        impl_item.span(),
                        &f.attrs,
                        &f.block,
                        test_item || is_test_fn(&f.attrs),
                        ctx,
                        out,
                    );
                }
            }
        }
        Item::Trait(t) => {
            for trait_item in &t.items {
                if let TraitItem::Fn(f) = trait_item
                    && let Some(block) = &f.default
                {
                    run_fn(
                        &f.sig.ident.to_string(),
                        trait_item.span(),
                        &f.attrs,
                        block,
                        test_item || is_test_fn(&f.attrs),
                        ctx,
                        out,
                    );
                }
            }
        }
        Item::Const(c) => {
            run_production_expr(&c.expr, test_item, ctx.rel, out);
        }
        Item::Static(s) => {
            run_production_expr(&s.expr, test_item, ctx.rel, out);
        }
        _ => {}
    }
}

fn run_production_expr(expr: &Expr, in_test: bool, rel: &str, out: &mut FileScan) {
    let mut visitor = FnVisitor {
        in_test,
        virtual_time: true,
        rel,
        is_err_lines: Vec::new(),
        sleep_lines: Vec::new(),
        cond_lines: Vec::new(),
        color_lines: Vec::new(),
        skip_lines: Vec::new(),
        has_return: false,
        cond_depth: 0,
    };
    visitor.visit_expr(expr);
    out.failures.extend(visitor.color_lines.iter().map(|line| {
        format!("{rel}:{line}: raw GPUI color literal; use cairn_ui::theme semantic tokens")
    }));
}

fn scan_source(rel: &str, source: &str) -> Result<FileScan, String> {
    let parsed =
        syn::parse_file(source).map_err(|err| format!("{rel}: unable to parse Rust: {err}"))?;
    let scanned = scan_rust_source(source);
    let ctx = ScanCtx {
        rel,
        scanned: &scanned,
    };
    let mut out = FileScan::default();
    walk_items(&parsed.items, is_standalone_test_file(rel), &ctx, &mut out);
    Ok(out)
}

pub fn check_tests(workspace: &Path) -> Result<(), String> {
    let mut files = collect_rust_files(workspace)?;
    files.sort();
    files.dedup();
    let mut report = ScanReport::default();
    for file in files {
        let rel = normalize_rel(workspace, &file);
        if !rel.starts_with("crates/") {
            continue;
        }
        let source = fs::read_to_string(&file).map_err(|err| format!("{rel}: {err}"))?;
        let scan = scan_source(&rel, &source)?;
        report.scanned += 1;
        merge_count(&mut report.is_err, &rel, scan.is_err);
        merge_count(&mut report.sleep, &rel, scan.sleep);
        merge_count(&mut report.cond, &rel, scan.cond);
        report.failures.extend(scan.failures);
    }
    report.failures.extend(ratchet_errors(
        "bare is_err assertion",
        "rewrite as `let err = ...expect_err(...); assert!(matches!(err, ...));`",
        &report.is_err,
        BARE_IS_ERR_BASELINE,
    ));
    report.failures.extend(ratchet_errors(
        "real test sleep",
        "replace it with tokio::sync::Notify/oneshot or enable the virtual clock",
        &report.sleep,
        TEST_SLEEP_BASELINE,
    ));
    report.failures.extend(ratchet_errors(
        "isolated conditional assertion",
        "replace it with `let ... else { panic!(...) }` or `expect(...)`",
        &report.cond,
        CONDITIONAL_ASSERT_BASELINE,
    ));
    if report.failures.is_empty() {
        println!(
            "[tests_gate] ok: scanned {} files, is_err={}, sleep={}, cond_assert={}",
            report.scanned,
            report.is_err.values().sum::<usize>(),
            report.sleep.values().sum::<usize>(),
            report.cond.values().sum::<usize>(),
        );
        return Ok(());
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

fn ratchet_errors(
    kind: &str,
    guidance: &str,
    actual: &BTreeMap<String, usize>,
    baseline: &[(&str, usize)],
) -> Vec<String> {
    let declared: BTreeMap<&str, usize> = baseline.iter().copied().collect();
    let mut errors = Vec::new();
    for (rel, &count) in actual {
        match declared.get(rel.as_str()) {
            None => errors.push(format!(
                "{rel}: unregistered {kind} ({count} occurrence(s)); {guidance}"
            )),
            Some(&base) if count > base => errors.push(format!(
                "{rel}: {kind} grew from baseline {base} to {count}; {guidance}"
            )),
            Some(&base) if count < base => errors.push(format!(
                "{rel}: {kind} dropped from baseline {base} to {count}; refresh the ratchet baseline"
            )),
            Some(_) => {}
        }
    }
    for (rel, &base) in &declared {
        if !actual.contains_key(*rel) {
            errors.push(format!(
                "{rel}: stale ratchet entry of {base} {kind} but the file has none"
            ));
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(rel: &str, source: &str) -> FileScan {
        scan_source(rel, source).expect("scan source")
    }

    #[test]
    fn bare_is_err_counts_single_and_multiline_asserts() {
        let source = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        let x: Result<u8, u8> = Err(1);\n        assert!(x.is_err());\n        assert!(\n            x.is_err()\n        );\n    }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", source).is_err, 2);
    }

    #[test]
    fn production_is_err_asserts_are_ignored() {
        let source = "fn helper() -> bool { Err::<u8, u8>(1).is_err() }\nfn f() { assert!(Err::<u8, u8>(1).is_err()); }\n";
        assert_eq!(scan("crates/demo/src/lib.rs", source).is_err, 0);
    }

    #[test]
    fn real_sleeps_count_unless_the_clock_is_virtual() {
        let source = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn plain() { std::thread::sleep(std::time::Duration::from_millis(1)); }\n    #[tokio::test(start_paused = true)]\n    async fn paused() { tokio::time::sleep(std::time::Duration::from_millis(1)).await; }\n    #[tokio::test]\n    async fn pausing() { tokio::time::pause(); tokio::time::sleep(std::time::Duration::from_millis(1)).await; }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", source).sleep, 1);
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
    fn isolated_conditional_assertions_are_counted() {
        let source = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t(v: Option<u8>) {\n        if v.is_some() {\n            assert_eq!(v, Some(1));\n        }\n        if v.is_none() {\n            assert!(true);\n        } else {\n            assert!(false);\n        }\n        if let Some(x) = v {\n            assert!(x > 0);\n        }\n    }\n}\n";
        assert_eq!(scan("crates/demo/src/lib.rs", source).cond, 2);
    }

    #[test]
    fn silent_skips_need_a_ci_guard_or_an_exemption() {
        let bare = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {\n        eprintln!(\"skipping in the sandbox\");\n        return;\n    }\n}\n";
        let scanned = scan("crates/demo/src/lib.rs", bare);
        assert_eq!(scanned.failures.len(), 1);
        assert!(scanned.failures[0].contains("silent skip"));
        let guarded = "#[cfg(test)]\nmod tests {\n    fn is_ci() -> bool { std::env::var(\"CI\").is_ok() }\n    #[test]\n    fn t() {\n        if is_ci() { panic!(\"missing fixture\"); }\n        eprintln!(\"not exercised locally\");\n        return;\n    }\n}\n";
        assert!(scan("crates/demo/src/lib.rs", guarded).failures.is_empty());
        let exempt = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn an_existing_but_unlistable_tree_is_enforced_rather_than_failed_to_create() {\n        eprintln!(\"check not exercised\");\n        return;\n    }\n}\n";
        assert!(
            scan(SILENT_SKIP_EXEMPTIONS[0].0, exempt)
                .failures
                .is_empty()
        );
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

    #[cfg(windows)]
    #[test]
    fn windows_paths_normalize_to_posix() {
        let rel = normalize_rel(
            Path::new("C:/repo"),
            Path::new(r"C:\repo\crates\demo\src\lib.rs"),
        );
        assert_eq!(rel, "crates/demo/src/lib.rs");
    }

    #[test]
    fn ratchet_reports_unregistered_growth_and_stale_entries() {
        let baseline: &[(&str, usize)] = &[("crates/a/src/lib.rs", 2)];
        let mut actual = BTreeMap::new();
        actual.insert("crates/a/src/lib.rs".to_string(), 3);
        actual.insert("crates/b/src/lib.rs".to_string(), 1);
        let errors = ratchet_errors("thing", "fix it", &actual, baseline);
        assert_eq!(errors.len(), 2);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("grew from baseline"))
        );
        assert!(errors.iter().any(|error| error.contains("unregistered")));
        actual.remove("crates/b/src/lib.rs");
        actual.insert("crates/a/src/lib.rs".to_string(), 1);
        let errors = ratchet_errors("thing", "fix it", &actual, baseline);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("dropped from baseline"))
        );
        let empty = BTreeMap::new();
        let errors = ratchet_errors("thing", "fix it", &empty, baseline);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("stale ratchet entry"))
        );
    }
}

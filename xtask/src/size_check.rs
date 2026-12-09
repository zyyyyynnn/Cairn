// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Source-size gate: the whole file stays under 2000 lines and production code (test modules
//! stripped) stays under 1000 lines, with an exact ratchet for historical overruns.

use std::collections::BTreeMap;
#[cfg(test)]
use std::fs;
use std::path::Path;

use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Fields, ImplItem, Item, TraitItem};

use crate::gate_common::{capped_ratchet, is_standalone_test_file, item_attrs, normalize_rel};
use crate::visibility::has_cfg_test;

const MAX_LINES: usize = 2000;
const MAX_PROD_LINES: usize = 1000;

const PROD_BASELINE: &[(&str, usize)] = &[
    ("crates/cairn-app/src/shell/os.rs", 1117),
    ("crates/cairn-setup/src/view.rs", 1123),
];

pub(crate) fn check_size_with_inventory(
    workspace: &Path,
    inventory: &crate::gate_common::WorkspaceInventory,
) -> Result<String, String> {
    check_with_baseline_inventory(workspace, inventory, PROD_BASELINE)
}

#[cfg(test)]
fn check_with_baseline(workspace: &Path, baseline: &[(&str, usize)]) -> Result<(), String> {
    check_with_baseline_summary(workspace, baseline).map(|_| ())
}

#[cfg(test)]
fn check_with_baseline_summary(
    workspace: &Path,
    baseline: &[(&str, usize)],
) -> Result<String, String> {
    let inventory = crate::gate_common::WorkspaceInventory::collect(workspace)?;
    check_with_baseline_inventory(workspace, &inventory, baseline)
}

fn check_with_baseline_inventory(
    workspace: &Path,
    inventory: &crate::gate_common::WorkspaceInventory,
    baseline: &[(&str, usize)],
) -> Result<String, String> {
    let files = inventory.rust_files().to_vec();

    let stats = crate::gate_common::parallel_try_map(&files, |file| {
        let text = inventory.text(file)?;
        let count = text.lines().count();
        let parsed = syn::parse_file(&text)
            .map_err(|error| format!("{}: unable to parse Rust: {error}", file.display()))?;
        let rel = normalize_rel(workspace, file);
        let standalone = is_standalone_test_file(&rel);
        let prod = (!standalone).then(|| production_lines(&parsed, count));
        let standalone_public = if standalone && rel.split('/').any(|segment| segment == "src") {
            find_production_exposure(&parsed.items)
        } else if !standalone && rel.split('/').any(|segment| segment == "src") {
            find_ungated_test_module(&parsed.items)
        } else {
            None
        };
        Ok((rel, count, prod, standalone_public))
    })?;

    let mut errors = Vec::new();
    let mut largest: (usize, String) = (0, String::new());
    let mut production: BTreeMap<String, usize> = BTreeMap::new();
    for (rel, count, prod, standalone_public) in stats {
        if count > MAX_LINES {
            errors.push(format!("{rel}: {count} lines (max {MAX_LINES})"));
        }
        if count > largest.0 {
            largest = (count, rel.clone());
        }
        if let Some(public_item) = standalone_public {
            errors.push(format!(
                "{rel}: standalone test file exposes production item {public_item}"
            ));
        }
        if let Some(prod_lines) = prod {
            production.insert(rel, prod_lines);
        }
    }
    errors.extend(capped_ratchet(
        "production code",
        "split the module or reduce production lines",
        MAX_PROD_LINES,
        &production,
        baseline,
    ));

    if !errors.is_empty() {
        return Err(format!(
            "{} size violation(s):\n  {}",
            errors.len(),
            errors.join("\n  ")
        ));
    }
    Ok(format!(
        "{} files, max {} lines ({})",
        xtask::output::format_count(files.len()),
        xtask::output::format_count(largest.0),
        largest.1
    ))
}

fn production_lines(parsed: &syn::File, total: usize) -> usize {
    let mut ranges = Vec::new();
    collect_test_ranges(&parsed.items, &mut ranges);
    total.saturating_sub(covered_lines(&mut ranges))
}

fn collect_test_ranges(items: &[Item], ranges: &mut Vec<(usize, usize)>) {
    for item in items {
        if has_cfg_test(item_attrs(item)) {
            push_span(item.span(), ranges);
            continue;
        }
        match item {
            Item::Mod(module) => {
                if let Some((_, items)) = &module.content {
                    collect_test_ranges(items, ranges);
                }
            }
            Item::Struct(item) => match &item.fields {
                Fields::Named(fields) => collect_field_ranges(&fields.named, ranges),
                Fields::Unnamed(fields) => collect_field_ranges(&fields.unnamed, ranges),
                Fields::Unit => {}
            },
            Item::Union(item) => {
                collect_field_ranges(&item.fields.named, ranges);
            }
            Item::Enum(item) => {
                for variant in &item.variants {
                    if has_cfg_test(&variant.attrs) {
                        push_span(variant.span(), ranges);
                        continue;
                    }
                    for field in &variant.fields {
                        if has_cfg_test(&field.attrs) {
                            push_field_span(field, ranges);
                        }
                    }
                }
            }
            Item::Impl(item) => {
                for impl_item in &item.items {
                    let Some(attrs) = impl_item_attrs(impl_item) else {
                        continue;
                    };
                    if has_cfg_test(attrs) {
                        push_span(impl_item.span(), ranges);
                    }
                }
            }
            Item::Trait(item) => {
                for trait_item in &item.items {
                    let attrs = match trait_item {
                        TraitItem::Const(i) => &i.attrs,
                        TraitItem::Fn(f) => &f.attrs,
                        TraitItem::Type(t) => &t.attrs,
                        TraitItem::Macro(m) => &m.attrs,
                        _ => continue,
                    };
                    if has_cfg_test(attrs) {
                        push_span(trait_item.span(), ranges);
                    }
                }
            }
            _ => {}
        }
    }
}

fn impl_item_attrs(item: &ImplItem) -> Option<&[syn::Attribute]> {
    match item {
        ImplItem::Const(i) => Some(&i.attrs),
        ImplItem::Fn(f) => Some(&f.attrs),
        ImplItem::Type(t) => Some(&t.attrs),
        ImplItem::Macro(m) => Some(&m.attrs),
        _ => None,
    }
}

fn vis_label(vis: &syn::Visibility) -> Option<&'static str> {
    match vis {
        syn::Visibility::Public(_) => Some("pub"),
        syn::Visibility::Restricted(_) => Some("pub(...)"),
        syn::Visibility::Inherited => None,
    }
}

fn has_macro_export(attrs: &[syn::Attribute]) -> bool {
    attrs
        .iter()
        .any(|attr| attr.path().is_ident("macro_export"))
}

fn self_type_ident(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Path(path) if path.qself.is_none() => {
            path.path.segments.last().map(|seg| seg.ident.to_string())
        }
        syn::Type::Reference(reference) => self_type_ident(&reference.elem),
        syn::Type::Group(group) => self_type_ident(&group.elem),
        syn::Type::Paren(paren) => self_type_ident(&paren.elem),
        _ => None,
    }
}

fn find_ungated_test_module(items: &[Item]) -> Option<String> {
    items.iter().find_map(|item| {
        if has_cfg_test(item_attrs(item)) {
            return None;
        }
        let Item::Mod(module) = item else {
            return None;
        };
        match &module.content {
            Some((_, inner)) => find_ungated_test_module(inner),
            None => {
                let name = module.ident.to_string();
                let is_test_mod =
                    name == "tests" || name.ends_with("_tests") || name.ends_with("_test");
                is_test_mod.then(|| format!("ungated standalone test module `mod {name};`"))
            }
        }
    })
}

fn find_production_exposure(items: &[Item]) -> Option<String> {
    let local_types: std::collections::BTreeSet<String> = items
        .iter()
        .filter_map(|item| match item {
            Item::Struct(i) => Some(i.ident.to_string()),
            Item::Enum(i) => Some(i.ident.to_string()),
            Item::Union(i) => Some(i.ident.to_string()),
            Item::Type(i) => Some(i.ident.to_string()),
            _ => None,
        })
        .collect();
    items.iter().find_map(|item| {
        if has_cfg_test(item_attrs(item)) {
            return None;
        }
        match item {
            Item::Const(i) => vis_label(&i.vis).map(|v| format!("{v} const {}", i.ident)),
            Item::Enum(i) => vis_label(&i.vis).map(|v| format!("{v} enum {}", i.ident)),
            Item::Fn(i) => vis_label(&i.vis).map(|v| format!("{v} fn {}", i.sig.ident)),
            Item::Macro(i) if has_macro_export(&i.attrs) => {
                let name = i
                    .ident
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "<macro>".to_string());
                Some(format!("#[macro_export] {name}"))
            }
            Item::Impl(i) => {
                if let Some((trait_path, _)) = &i.trait_ {
                    let target_is_local =
                        self_type_ident(&i.self_ty).is_some_and(|name| local_types.contains(&name));
                    if !target_is_local {
                        let trait_name = trait_path
                            .segments
                            .last()
                            .map(|seg| seg.ident.to_string())
                            .unwrap_or_else(|| "<trait>".to_string());
                        return Some(format!("impl {trait_name}"));
                    }
                }
                i.items.iter().find_map(|it| {
                    if impl_item_attrs(it).is_some_and(has_cfg_test) {
                        return None;
                    }
                    match it {
                        ImplItem::Fn(f) => {
                            vis_label(&f.vis).map(|v| format!("{v} fn {}", f.sig.ident))
                        }
                        ImplItem::Const(c) => {
                            vis_label(&c.vis).map(|v| format!("{v} const {}", c.ident))
                        }
                        ImplItem::Type(t) => {
                            vis_label(&t.vis).map(|v| format!("{v} type {}", t.ident))
                        }
                        _ => None,
                    }
                })
            }
            Item::Mod(i) => {
                if let Some(v) = vis_label(&i.vis) {
                    return Some(format!("{v} mod {}", i.ident));
                }
                i.content
                    .as_ref()
                    .and_then(|(_, inner)| find_production_exposure(inner))
            }
            Item::Static(i) => vis_label(&i.vis).map(|v| format!("{v} static {}", i.ident)),
            Item::Struct(i) => vis_label(&i.vis).map(|v| format!("{v} struct {}", i.ident)),
            Item::Trait(i) => vis_label(&i.vis).map(|v| format!("{v} trait {}", i.ident)),
            Item::TraitAlias(i) => vis_label(&i.vis).map(|v| format!("{v} trait {}", i.ident)),
            Item::Type(i) => vis_label(&i.vis).map(|v| format!("{v} type {}", i.ident)),
            Item::Union(i) => vis_label(&i.vis).map(|v| format!("{v} union {}", i.ident)),
            Item::Use(i) => vis_label(&i.vis).map(|v| format!("{v} use")),
            _ => None,
        }
    })
}

fn collect_field_ranges(
    fields: &Punctuated<syn::Field, syn::token::Comma>,
    ranges: &mut Vec<(usize, usize)>,
) {
    for field in fields {
        if has_cfg_test(&field.attrs) {
            push_field_span(field, ranges);
        }
    }
}

fn push_field_span(field: &syn::Field, ranges: &mut Vec<(usize, usize)>) {
    let start = field
        .attrs
        .iter()
        .map(|attr| attr.span().start().line)
        .min()
        .unwrap_or_else(|| field.span().start().line);
    let end = field.span().end().line.max(start);
    ranges.push((start, end));
}

fn push_span(span: proc_macro2::Span, ranges: &mut Vec<(usize, usize)>) {
    let start = span.start().line;
    let end = span.end().line.max(start);
    ranges.push((start, end));
}

fn covered_lines(ranges: &mut [(usize, usize)]) -> usize {
    if ranges.is_empty() {
        return 0;
    }
    ranges.sort_unstable();
    let mut covered = 0;
    let (mut current_start, mut current_end) = ranges[0];
    for &(start, end) in &ranges[1..] {
        if start <= current_end.saturating_add(1) {
            current_end = current_end.max(end);
        } else {
            covered += current_end - current_start + 1;
            current_start = start;
            current_end = end;
        }
    }
    covered + current_end - current_start + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> tempfile::TempDir {
        let temp = tempfile::tempdir().expect("tempdir");
        fs::write(
            temp.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/demo\", \"xtask\"]\n",
        )
        .expect("root manifest");
        fs::create_dir_all(temp.path().join("crates/demo/src")).expect("create src");
        fs::write(
            temp.path().join("crates/demo/Cargo.toml"),
            "[package]\nname = \"demo\"\n",
        )
        .expect("demo manifest");
        fs::create_dir_all(temp.path().join("xtask")).expect("create xtask root");
        fs::write(
            temp.path().join("xtask/Cargo.toml"),
            "[package]\nname = \"xtask\"\n",
        )
        .expect("xtask manifest");
        temp
    }

    fn items(prefix: &str, count: usize) -> String {
        let mut source = String::new();
        for index in 0..count {
            source.push_str(&format!("const {prefix}{index}: u8 = 0;\n"));
        }
        source
    }

    fn file_with_prod_and_test(prod: usize, test: usize) -> String {
        let mut source = items("P", prod);
        source.push_str("#[cfg(test)]\nmod tests {\n");
        source.push_str(&items("T", test));
        source.push_str("}\n");
        source
    }

    fn production_of(source: &str) -> usize {
        let parsed = syn::parse_file(source).expect("parse fixture");
        production_lines(&parsed, source.lines().count())
    }

    #[test]
    fn a_file_at_the_limit_passes_and_one_above_it_fails() {
        let temp = workspace();
        let src = temp.path().join("crates").join("demo").join("src");
        fs::write(src.join("ok.rs"), file_with_prod_and_test(900, 1097)).expect("write at limit");
        check_with_baseline(temp.path(), &[]).expect("a file at the limit passes");

        fs::write(src.join("big.rs"), file_with_prod_and_test(900, 1098))
            .expect("write over limit");
        let err = check_with_baseline(temp.path(), &[]).expect_err("an oversized file must fail");
        assert!(
            err.contains("big.rs"),
            "the error must name the file: {err}"
        );
    }

    #[test]
    fn non_rust_files_do_not_count() {
        let temp = workspace();
        let src = temp.path().join("crates").join("demo").join("src");
        fs::write(src.join("notes.md"), "x\n".repeat(MAX_LINES + 1)).expect("write markdown");
        check_with_baseline(temp.path(), &[]).expect("only Rust sources are gated");
    }

    #[test]
    fn a_missing_member_source_root_is_an_error_not_a_silent_pass() {
        let temp = tempfile::tempdir().expect("tempdir");
        fs::write(
            temp.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/demo\", \"xtask\"]\n",
        )
        .expect("root manifest");
        let err = check_with_baseline(temp.path(), &[])
            .expect_err("a missing member source root must fail");
        assert!(
            err.contains("crates") && err.contains("demo"),
            "the error must name the missing member: {err}"
        );
    }

    #[test]
    fn standalone_test_file_exposing_public_items_fails() {
        let temp = workspace();
        std::fs::write(
            temp.path().join("crates/demo/src/exposed_tests.rs"),
            "pub fn exposed() {}\n",
        )
        .expect("write exposed tests");
        let err = check_with_baseline(temp.path(), &[]).expect_err("public items must fail");
        assert!(
            err.contains("exposes production item pub fn exposed"),
            "{err}"
        );

        std::fs::write(
            temp.path().join("crates/demo/src/exposed_tests.rs"),
            "pub(crate) fn hidden_prod() {}\n",
        )
        .expect("write pub(crate) tests");
        let err = check_with_baseline(temp.path(), &[]).expect_err("pub(crate) must fail");
        assert!(
            err.contains("exposes production item pub(...) fn hidden_prod"),
            "{err}"
        );

        std::fs::write(
            temp.path().join("crates/demo/src/exposed_tests.rs"),
            "#[macro_export]\nmacro_rules! exported { () => {}; }\n",
        )
        .expect("write macro_export tests");
        let err = check_with_baseline(temp.path(), &[]).expect_err("macro_export must fail");
        assert!(err.contains("#[macro_export] exported"), "{err}");

        std::fs::write(
            temp.path().join("crates/demo/src/exposed_tests.rs"),
            "impl std::fmt::Display for super::ProdType { fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) } }\n",
        )
        .expect("write foreign trait impl");
        let err = check_with_baseline(temp.path(), &[]).expect_err("foreign trait impl must fail");
        assert!(err.contains("impl Display"), "{err}");

        std::fs::write(
            temp.path().join("crates/demo/src/exposed_tests.rs"),
            "struct LocalDouble;\nimpl std::fmt::Display for LocalDouble { fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) } }\nimpl super::ProdType { #[cfg(test)] pub fn helper() {} }\n",
        )
        .expect("write cfg(test) impl method and local double");
        check_with_baseline(temp.path(), &[])
            .expect("cfg(test) impl items and local test-double trait impls must pass");
    }

    #[test]
    fn production_lines_over_the_limit_fail() {
        let temp = workspace();
        let src = temp.path().join("crates").join("demo").join("src");
        fs::write(src.join("prod.rs"), file_with_prod_and_test(1001, 3)).expect("write");
        let err =
            check_with_baseline(temp.path(), &[]).expect_err("oversized production must fail");
        assert!(err.contains("is 1001 lines"), "{err}");
    }

    #[test]
    fn registered_baselines_ratchet_growth_and_drops() {
        let temp = workspace();
        let src = temp.path().join("crates").join("demo").join("src");
        fs::write(src.join("prod.rs"), file_with_prod_and_test(1002, 3)).expect("write");
        let baseline: &[(&str, usize)] = &[("crates/demo/src/prod.rs", 1001)];
        let err = check_with_baseline(temp.path(), baseline).expect_err("growth must fail");
        assert!(err.contains("grew from baseline 1001 to 1002"), "{err}");

        let drop_baseline: &[(&str, usize)] = &[("crates/demo/src/prod.rs", 1003)];
        let err = check_with_baseline(temp.path(), drop_baseline).expect_err("drops must fail");
        assert!(err.contains("dropped from baseline 1003 to 1002"), "{err}");

        let stale: &[(&str, usize)] = &[("crates/demo/src/absent.rs", 1100)];
        let err = check_with_baseline(temp.path(), stale).expect_err("stale entries must fail");
        assert!(err.contains("stale production code"), "{err}");
    }

    #[test]
    fn struct_field_cfg_test_is_not_production() {
        let named = "struct S {\n    a: u8,\n    #[cfg(test)]\n    b: u8,\n}\n";
        assert_eq!(production_of(named), 3);
        let tuple = "struct S(\n    u8,\n    #[cfg(test)]\n    u8,\n);\n";
        assert_eq!(production_of(tuple), 3);
    }

    #[test]
    fn cfg_test_modules_are_stripped_but_negations_are_kept() {
        let stripped = "#[cfg(all(test, windows))]\nmod tests {\n    const T: u8 = 0;\n}\n";
        assert_eq!(production_of(stripped), 0);
        let kept = "#[cfg(not(test))]\nmod live {\n    const L: u8 = 0;\n}\n";
        assert_eq!(production_of(kept), 4);
    }
}

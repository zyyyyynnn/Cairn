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
    ("crates/cairn-app/src/service/ipc_tasks.rs", 1088),
    ("crates/cairn-app/src/shell/os.rs", 1117),
    ("crates/cairn-core/src/syntax.rs", 1100),
    ("crates/cairn-setup/src/view.rs", 1129),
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
        let standalone_public = (standalone && rel.split('/').any(|segment| segment == "src"))
            .then(|| {
                fn find_public(items: &[Item]) -> Option<String> {
                    items.iter().find_map(|item| {
                        if has_cfg_test(item_attrs(item)) {
                            return None;
                        }
                        match item {
                            Item::Const(i) if matches!(i.vis, syn::Visibility::Public(_)) => {
                                Some(format!("pub const {}", i.ident))
                            }
                            Item::Enum(i) if matches!(i.vis, syn::Visibility::Public(_)) => {
                                Some(format!("pub enum {}", i.ident))
                            }
                            Item::Fn(i) if matches!(i.vis, syn::Visibility::Public(_)) => {
                                Some(format!("pub fn {}", i.sig.ident))
                            }
                            Item::Impl(i) => i.items.iter().find_map(|it| match it {
                                ImplItem::Fn(f) if matches!(f.vis, syn::Visibility::Public(_)) => {
                                    Some(format!("pub fn {}", f.sig.ident))
                                }
                                _ => None,
                            }),
                            Item::Mod(i) => match &i.content {
                                Some((_, items)) => find_public(items),
                                None if matches!(i.vis, syn::Visibility::Public(_)) => {
                                    Some(format!("pub mod {}", i.ident))
                                }
                                None => None,
                            },
                            Item::Static(i) if matches!(i.vis, syn::Visibility::Public(_)) => {
                                Some(format!("pub static {}", i.ident))
                            }
                            Item::Struct(i) if matches!(i.vis, syn::Visibility::Public(_)) => {
                                Some(format!("pub struct {}", i.ident))
                            }
                            Item::Trait(i) if matches!(i.vis, syn::Visibility::Public(_)) => {
                                Some(format!("pub trait {}", i.ident))
                            }
                            Item::TraitAlias(i) if matches!(i.vis, syn::Visibility::Public(_)) => {
                                Some(format!("pub trait {}", i.ident))
                            }
                            Item::Type(i) if matches!(i.vis, syn::Visibility::Public(_)) => {
                                Some(format!("pub type {}", i.ident))
                            }
                            Item::Union(i) if matches!(i.vis, syn::Visibility::Public(_)) => {
                                Some(format!("pub union {}", i.ident))
                            }
                            Item::Use(i) if matches!(i.vis, syn::Visibility::Public(_)) => {
                                Some("pub use".to_string())
                            }
                            _ => None,
                        }
                    })
                }
                find_public(&parsed.items)
            })
            .flatten();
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
                    let attrs = match impl_item {
                        ImplItem::Const(i) => &i.attrs,
                        ImplItem::Fn(f) => &f.attrs,
                        ImplItem::Type(t) => &t.attrs,
                        ImplItem::Macro(m) => &m.attrs,
                        _ => continue,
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

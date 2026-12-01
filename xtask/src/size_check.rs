// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Source-size gate: the whole file stays under 2000 lines and production code (test modules
//! stripped) stays under 1000 lines, with an exact ratchet for historical overruns.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Attribute, Fields, ImplItem, Item, TraitItem};

use crate::hygiene_check::collect_rust_files;
use crate::visibility::has_cfg_test;

const MAX_LINES: usize = 2000;
const MAX_PROD_LINES: usize = 1000;

const PROD_BASELINE: &[(&str, usize)] = &[
    ("crates/cairn-app/src/service/ipc_tasks.rs", 1283),
    ("crates/cairn-app/src/shell/os.rs", 1265),
    ("crates/cairn-app/src/view.rs", 1017),
    ("crates/cairn-core/src/engine.rs", 1044),
    ("crates/cairn-core/src/sort.rs", 1046),
    ("crates/cairn-core/src/syntax.rs", 1130),
    (
        "crates/cairn-service/src/sync_engine/folder_source.rs",
        1415,
    ),
    ("crates/cairn-service/src/sync_engine/mod.rs", 1188),
    (
        "crates/cairn-service/src/sync_engine/property_pipeline.rs",
        1003,
    ),
    ("crates/cairn-service/src/sync_engine/search.rs", 1258),
    ("crates/cairn-setup/src/app.rs", 1096),
    ("crates/cairn-setup/src/platform.rs", 1313),
    ("crates/cairn-setup/src/view.rs", 1273),
];

pub fn check_size(workspace: &Path) -> Result<(), String> {
    check_with_baseline(workspace, PROD_BASELINE)
}

fn check_with_baseline(workspace: &Path, baseline: &[(&str, usize)]) -> Result<(), String> {
    let mut files = collect_rust_files(workspace)?;
    files.sort();
    files.dedup();

    let mut errors = Vec::new();
    let mut largest: (usize, PathBuf) = (0, PathBuf::new());
    let mut production: BTreeMap<String, usize> = BTreeMap::new();
    for file in &files {
        let text =
            fs::read_to_string(file).map_err(|error| format!("{}: {error}", file.display()))?;
        let count = text.lines().count();
        let parsed = syn::parse_file(&text)
            .map_err(|error| format!("{}: unable to parse Rust: {error}", file.display()))?;
        if count > MAX_LINES {
            errors.push(format!(
                "{}: {count} lines (max {MAX_LINES})",
                relative(workspace, file)
            ));
        }
        if count > largest.0 {
            largest = (count, relative_path(workspace, file));
        }
        let rel = relative(workspace, file);
        if !is_standalone_test_file(&rel) {
            production.insert(rel, production_lines(&parsed, count));
        }
    }
    errors.extend(compare_prod(&production, baseline, MAX_PROD_LINES));

    if !errors.is_empty() {
        return Err(format!(
            "{} size violation(s):\n  {}",
            errors.len(),
            errors.join("\n  ")
        ));
    }
    println!(
        "size check passed: {} source files, max {} lines ({})",
        files.len(),
        largest.0,
        largest.1.display()
    );
    Ok(())
}

fn relative(workspace: &Path, file: &Path) -> String {
    file.strip_prefix(workspace)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/")
}

fn relative_path(workspace: &Path, file: &Path) -> PathBuf {
    file.strip_prefix(workspace).unwrap_or(file).to_path_buf()
}

fn is_standalone_test_file(rel: &str) -> bool {
    if rel.split('/').any(|segment| segment == "tests") {
        return true;
    }
    rel.rsplit('/')
        .next()
        .is_some_and(|file| file.ends_with("tests.rs"))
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
            Item::Struct(item) => {
                if let Fields::Named(fields) = &item.fields {
                    collect_field_ranges(&fields.named, ranges);
                }
            }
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

fn compare_prod(
    actual: &BTreeMap<String, usize>,
    baseline: &[(&str, usize)],
    max: usize,
) -> Vec<String> {
    let declared: BTreeMap<&str, usize> = baseline.iter().copied().collect();
    let mut errors = Vec::new();
    for (rel, &lines) in actual {
        match declared.get(rel.as_str()) {
            None if lines > max => errors.push(format!(
                "{rel}: production code is {lines} lines (max {max})"
            )),
            None => {}
            Some(&base) if lines > base => errors.push(format!(
                "{rel}: production code grew from baseline {base} to {lines} lines"
            )),
            Some(&base) if lines < base => errors.push(format!(
                "{rel}: production code dropped from baseline {base} to {lines} lines; refresh the ratchet baseline"
            )),
            Some(_) => {}
        }
    }
    for (rel, &base) in &declared {
        if !actual.contains_key(*rel) {
            errors.push(format!(
                "{rel}: stale production baseline of {base} lines but the file is absent"
            ));
        }
    }
    errors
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
    fn production_lines_over_the_limit_fail() {
        let temp = workspace();
        let src = temp.path().join("crates").join("demo").join("src");
        fs::write(src.join("prod.rs"), file_with_prod_and_test(1001, 3)).expect("write");
        let err =
            check_with_baseline(temp.path(), &[]).expect_err("oversized production must fail");
        assert!(err.contains("production code is 1001 lines"), "{err}");
    }

    #[test]
    fn struct_field_cfg_test_is_not_production() {
        let source = "struct S {\n    a: u8,\n    #[cfg(test)]\n    b: u8,\n}\n";
        assert_eq!(production_of(source), 3);
    }

    #[test]
    fn cfg_test_modules_are_stripped_but_negations_are_kept() {
        let stripped = "#[cfg(all(test, windows))]\nmod tests {\n    const T: u8 = 0;\n}\n";
        assert_eq!(production_of(stripped), 0);
        let kept = "#[cfg(not(test))]\nmod live {\n    const L: u8 = 0;\n}\n";
        assert_eq!(production_of(kept), 4);
    }

    #[test]
    fn prod_ratchet_reports_growth_shrink_and_stale_entries() {
        let baseline: &[(&str, usize)] = &[("crates/a/src/lib.rs", 1200)];
        let mut actual = BTreeMap::new();
        actual.insert("crates/a/src/lib.rs".to_string(), 1201);
        actual.insert("crates/b/src/lib.rs".to_string(), 1001);
        let errors = compare_prod(&actual, baseline, MAX_PROD_LINES);
        assert_eq!(errors.len(), 2);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("grew from baseline"))
        );
        assert!(
            errors
                .iter()
                .any(|error| error.contains("production code is 1001"))
        );

        actual.insert("crates/a/src/lib.rs".to_string(), 1199);
        actual.remove("crates/b/src/lib.rs");
        let errors = compare_prod(&actual, baseline, MAX_PROD_LINES);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("dropped from baseline"))
        );

        let empty = BTreeMap::new();
        let errors = compare_prod(&empty, baseline, MAX_PROD_LINES);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("stale production baseline"))
        );
    }
}

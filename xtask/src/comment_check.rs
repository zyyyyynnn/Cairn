// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Whole-repository comment gate. A comment survives only as a license header, crate/module
//! documentation, rustdoc on a workspace-public symbol, a `SAFETY:` directive, a validated
//! decision link, or a tool directive. Workspace crates are private, so `pub` items are internal
//! contracts; `pub(crate)`, `pub(super)`, private fields, and private items are not.

use crate::hygiene_check::{collect_rust_files, scan_rust_source};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Fields, ImplItem, Item, TraitItem, Visibility};

pub(crate) fn check_comments(workspace: &Path) -> Result<(), String> {
    let files = collect_rust_files(workspace)?;
    let mut violations = Vec::new();

    for file in &files {
        let text = fs::read_to_string(file).map_err(|err| format!("{}: {err}", file.display()))?;
        let rel = rel_display(workspace, file);
        let parsed =
            syn::parse_file(&text).map_err(|err| format!("{rel}: unable to parse Rust: {err}"))?;
        let allowed_docs = allowed_doc_lines(&parsed);
        let license_lines = license_header_lines(&text);
        let mut safety_line = None;

        for (line, comment) in scan_rust_source(&text).comments {
            let trimmed = comment.trim_start();
            if let Some(marker) = banned_marker(&comment) {
                violations.push(format!(
                    "{rel}:{line}: forbidden marker `{marker}` in comment"
                ));
                continue;
            }
            if trimmed.starts_with("SAFETY:") {
                safety_line = Some(line);
                continue;
            }
            if safety_line.is_some_and(|previous| line == previous + 1) {
                safety_line = Some(line);
                continue;
            }
            safety_line = None;
            if license_lines.contains(&line) || allowed_docs.contains(&line) {
                continue;
            }
            if comment.starts_with('!') {
                continue;
            }
            if trimmed == "rustfmt::skip" {
                continue;
            }
            if let Some(target) = trimmed.strip_prefix("See ") {
                let mut parts = target.split_whitespace();
                let Some(target) = parts.next() else {
                    violations.push(format!(
                        "{rel}:{line}: unvalidated decision link `{comment}`"
                    ));
                    continue;
                };
                if parts.next().is_some() {
                    violations.push(format!(
                        "{rel}:{line}: unvalidated decision link `{comment}`"
                    ));
                    continue;
                }
                let target = target.trim_end_matches(['.', ',', ';', ':']);
                if decision_link_is_valid(workspace, target) {
                    continue;
                }
                violations.push(format!(
                    "{rel}:{line}: unvalidated decision link `{comment}`"
                ));
                continue;
            }
            violations.push(format!("{rel}:{line}: non-exempt comment `{comment}`"));
        }
    }

    if violations.is_empty() {
        println!("comment check passed: {} Rust files clean", files.len());
        return Ok(());
    }
    Err(format!(
        "{} comment violation(s):\n  {}",
        violations.len(),
        violations.join("\n  ")
    ))
}

fn rel_display(workspace: &Path, file: &Path) -> String {
    file.strip_prefix(workspace)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/")
}

fn license_header_lines(text: &str) -> BTreeSet<usize> {
    text.lines()
        .take(4)
        .enumerate()
        .filter_map(|(index, line)| {
            let line = line.trim_end_matches('\r');
            matches!(
                line,
                "// Cairn - High-performance Windows file search engine"
                    | "// Copyright (c) 2026 Cairn Contributors"
                    | "// SPDX-License-Identifier: Apache-2.0"
            )
            .then_some(index + 1)
        })
        .collect()
}

fn banned_marker(comment: &str) -> Option<&'static str> {
    let is_doc = comment.starts_with('/') || comment.starts_with('!');
    let comment = comment.trim_start_matches(['/', '!']).trim_start();
    if !is_doc && starts_with_numbered_step(comment) {
        return Some("numbered step narration");
    }
    ["TODO", "FIXME", "XXX", "HACK"]
        .into_iter()
        .find(|marker| contains_word(comment, marker))
        .or_else(|| {
            ["next milestone", "the old code"]
                .into_iter()
                .find(|phrase| contains_phrase_ci(comment, phrase))
        })
        .or_else(|| {
            ["Issue #", "PR #"]
                .into_iter()
                .find(|prefix| contains_numbered_tag(comment, prefix, false))
        })
        .or_else(|| {
            ["Seam", "Phase", "Round", "Step"]
                .into_iter()
                .find(|tag| contains_numbered_tag(comment, tag, true))
        })
}

fn starts_with_numbered_step(comment: &str) -> bool {
    let digit_len = comment.chars().take_while(char::is_ascii_digit).count();
    digit_len > 0 && comment[digit_len..].starts_with(". ")
}

fn contains_phrase_ci(haystack: &str, phrase: &str) -> bool {
    haystack
        .to_ascii_lowercase()
        .contains(&phrase.to_ascii_lowercase())
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(offset) = haystack[start..].find(needle) {
        let abs = start + offset;
        let end = abs + needle.len();
        let prev_ok = haystack[..abs]
            .chars()
            .next_back()
            .is_none_or(|ch| !is_ident_char(ch));
        let next_ok = haystack[end..]
            .chars()
            .next()
            .is_none_or(|ch| !is_ident_char(ch));
        if prev_ok && next_ok {
            return true;
        }
        let step = haystack[abs..].chars().next().map_or(1, char::len_utf8);
        start = abs + step;
    }
    false
}

fn contains_numbered_tag(haystack: &str, tag: &str, require_space: bool) -> bool {
    let lower = haystack.to_ascii_lowercase();
    let needle = tag.to_ascii_lowercase();
    let mut start = 0;
    while let Some(offset) = lower[start..].find(&needle) {
        let abs = start + offset;
        let prev_ok = lower[..abs]
            .chars()
            .next_back()
            .is_none_or(|ch| !is_ident_char(ch));
        if prev_ok {
            let rest = &lower[abs + needle.len()..];
            let has_sep = !require_space || rest.starts_with(char::is_whitespace);
            let after_ws = rest.trim_start();
            if has_sep && after_ws.starts_with(|ch: char| ch.is_ascii_digit()) {
                return true;
            }
        }
        let step = lower[abs..].chars().next().map_or(1, char::len_utf8);
        start = abs + step;
    }
    false
}

fn is_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn decision_link_is_valid(workspace: &Path, target: &str) -> bool {
    let (path, anchor) = target.split_once('#').unwrap_or((target, ""));
    if !path.starts_with("docs/") {
        return false;
    }
    let file = workspace.join(path);
    if !file.is_file() {
        return false;
    }
    if anchor.is_empty() {
        return true;
    }
    let Ok(text) = fs::read_to_string(file) else {
        return false;
    };
    markdown_anchors(&text).any(|candidate| candidate == anchor)
}

fn markdown_anchors(text: &str) -> impl Iterator<Item = String> + '_ {
    text.lines().filter_map(|line| {
        let heading = line.trim_start().strip_prefix('#')?;
        let heading = heading.trim_start_matches('#').trim();
        if heading.is_empty() {
            return None;
        }
        Some(github_anchor(heading))
    })
}

fn github_anchor(heading: &str) -> String {
    let mut anchor = String::new();
    for ch in heading.chars() {
        if ch.is_alphanumeric() || ch == '-' || ch == '_' {
            anchor.extend(ch.to_lowercase());
        } else if ch.is_whitespace() {
            anchor.push('-');
        }
    }
    anchor
}

fn allowed_doc_lines(file: &syn::File) -> BTreeSet<usize> {
    let mut lines = BTreeSet::new();
    collect_attrs(&file.attrs, &mut lines);

    let public_types = public_type_names(&file.items);
    collect_items(&file.items, &public_types, &mut lines);
    UnsafeFnDocs(&mut lines).visit_file(file);
    lines
}

struct UnsafeFnDocs<'a>(&'a mut BTreeSet<usize>);

impl<'ast> Visit<'ast> for UnsafeFnDocs<'_> {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if node.sig.unsafety.is_some() {
            collect_attrs(&node.attrs, self.0);
        }
        visit::visit_item_fn(self, node);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if node.sig.unsafety.is_some() {
            collect_attrs(&node.attrs, self.0);
        }
        visit::visit_impl_item_fn(self, node);
    }

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        if node.sig.unsafety.is_some() {
            collect_attrs(&node.attrs, self.0);
        }
        visit::visit_trait_item_fn(self, node);
    }
}

fn collect_items(items: &[Item], public_types: &BTreeSet<String>, lines: &mut BTreeSet<usize>) {
    for item in items {
        match item {
            Item::Mod(module) => {
                collect_attrs(&module.attrs, lines);
                if let Some((_, items)) = &module.content {
                    collect_items(items, public_types, lines);
                }
            }
            Item::Struct(item) => {
                if is_public(&item.vis) || has_clap_derive(&item.attrs) {
                    collect_attrs(&item.attrs, lines);
                    collect_fields(&item.fields, has_clap_derive(&item.attrs), lines);
                }
            }
            Item::Enum(item) => {
                if is_public(&item.vis) || has_clap_derive(&item.attrs) {
                    collect_attrs(&item.attrs, lines);
                    for variant in &item.variants {
                        collect_attrs(&variant.attrs, lines);
                        collect_fields(
                            &variant.fields,
                            is_public(&item.vis) || has_clap_derive(&item.attrs),
                            lines,
                        );
                    }
                }
            }
            Item::Union(item) => {
                if is_public(&item.vis) {
                    collect_attrs(&item.attrs, lines);
                    collect_named_fields(&item.fields, lines);
                }
            }
            Item::Trait(item) => {
                if is_public(&item.vis) || item.unsafety.is_some() {
                    collect_attrs(&item.attrs, lines);
                    for item in &item.items {
                        collect_trait_item(item, lines);
                    }
                }
            }
            Item::Impl(item) => {
                let public_impl = impl_is_public(item, public_types);
                if public_impl {
                    collect_attrs(&item.attrs, lines);
                    let trait_impl = item.trait_.is_some();
                    for item in &item.items {
                        collect_impl_item(item, trait_impl, lines);
                    }
                }
            }
            Item::Fn(item) if is_public(&item.vis) || item.sig.unsafety.is_some() => {
                collect_attrs(&item.attrs, lines);
            }
            Item::Const(item) if is_public(&item.vis) => collect_attrs(&item.attrs, lines),
            Item::Static(item) if is_public(&item.vis) => collect_attrs(&item.attrs, lines),
            Item::Type(item) if is_public(&item.vis) => collect_attrs(&item.attrs, lines),
            Item::TraitAlias(item) if is_public(&item.vis) => collect_attrs(&item.attrs, lines),
            Item::ExternCrate(item) if is_public(&item.vis) => collect_attrs(&item.attrs, lines),
            _ => {}
        }
    }
}

fn collect_fields(fields: &Fields, all_public: bool, lines: &mut BTreeSet<usize>) {
    for field in fields.iter() {
        if all_public || is_public(&field.vis) {
            collect_attrs(&field.attrs, lines);
        }
    }
}

fn collect_named_fields(fields: &syn::FieldsNamed, lines: &mut BTreeSet<usize>) {
    for field in &fields.named {
        if is_public(&field.vis) {
            collect_attrs(&field.attrs, lines);
        }
    }
}

fn collect_trait_item(item: &TraitItem, lines: &mut BTreeSet<usize>) {
    match item {
        TraitItem::Const(item) => collect_attrs(&item.attrs, lines),
        TraitItem::Fn(item) => collect_attrs(&item.attrs, lines),
        TraitItem::Type(item) => collect_attrs(&item.attrs, lines),
        _ => {}
    }
}

fn collect_impl_item(item: &ImplItem, trait_impl: bool, lines: &mut BTreeSet<usize>) {
    match item {
        ImplItem::Const(item) if trait_impl || is_public(&item.vis) => {
            collect_attrs(&item.attrs, lines);
        }
        ImplItem::Fn(item) if trait_impl || is_public(&item.vis) => {
            collect_attrs(&item.attrs, lines);
        }
        ImplItem::Type(item) if trait_impl || is_public(&item.vis) => {
            collect_attrs(&item.attrs, lines);
        }
        _ => {}
    }
}

fn collect_attrs(attrs: &[syn::Attribute], lines: &mut BTreeSet<usize>) {
    for attr in attrs {
        if !attr.path().is_ident("doc") {
            continue;
        }
        let span = attr.span();
        let start = span.start().line;
        let end = span.end().line;
        for line in start..=end {
            lines.insert(line);
        }
    }
}

fn has_clap_derive(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("derive") {
            return false;
        }
        let syn::Meta::List(list) = &attr.meta else {
            return false;
        };
        let text = list.tokens.to_string();
        text.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
            .any(|part| matches!(part, "Parser" | "Args" | "Subcommand" | "ValueEnum"))
    })
}

fn public_type_names(items: &[Item]) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    collect_type_names(items, &mut names);
    names
}

fn collect_type_names(items: &[Item], names: &mut BTreeSet<String>) {
    for item in items {
        match item {
            Item::Mod(module) => {
                if let Some((_, items)) = &module.content {
                    collect_type_names(items, names);
                }
            }
            Item::Struct(item) if is_public(&item.vis) => {
                names.insert(item.ident.to_string());
            }
            Item::Enum(item) if is_public(&item.vis) => {
                names.insert(item.ident.to_string());
            }
            Item::Union(item) if is_public(&item.vis) => {
                names.insert(item.ident.to_string());
            }
            Item::Trait(item) if is_public(&item.vis) => {
                names.insert(item.ident.to_string());
            }
            Item::Type(item) if is_public(&item.vis) => {
                names.insert(item.ident.to_string());
            }
            _ => {}
        }
    }
}

fn impl_is_public(item: &syn::ItemImpl, public_types: &BTreeSet<String>) -> bool {
    type_name(&item.self_ty).is_some_and(|name| public_types.contains(&name))
        || item.trait_.as_ref().is_some_and(|(_, path, _)| {
            path.segments
                .last()
                .is_some_and(|segment| public_types.contains(&segment.ident.to_string()))
        })
}

fn type_name(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Path(path) => path
            .path
            .segments
            .last()
            .map(|segment| segment.ident.to_string()),
        syn::Type::Reference(reference) => type_name(&reference.elem),
        syn::Type::Paren(paren) => type_name(&paren.elem),
        syn::Type::Group(group) => type_name(&group.elem),
        _ => None,
    }
}

fn is_public(vis: &Visibility) -> bool {
    matches!(vis, Visibility::Public(_))
}

#[cfg(test)]
mod tests {
    use super::{allowed_doc_lines, check_comments};
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn rustdoc_is_limited_to_project_public_symbols() {
        let file = syn::parse_file(
            r#"
            /// crate docs
            pub fn public_api() {}
            /// private helper
            fn private_helper() {}
            pub struct Public {
                /// public field
                pub field: u8,
                /// private field
                hidden: u8,
            }
            pub enum Choice {
                /// public variant
                One,
            }
            pub trait Contract {
                /// public trait item
                fn run();
            }
            impl Public {
                /// public method
                pub fn method() {}
                /// private method
                fn helper() {}
            }
            "#,
        )
        .expect("fixture parses");
        let lines = allowed_doc_lines(&file);
        for allowed in [2, 7, 13, 17, 21] {
            assert!(lines.contains(&allowed), "line {allowed} should be allowed");
        }
        for rejected in [4, 9, 23] {
            assert!(
                !lines.contains(&rejected),
                "line {rejected} should be rejected"
            );
        }
    }

    #[test]
    fn tool_consumed_docs_are_kept() {
        let file = syn::parse_file(
            r#"
            /// # Safety
            /// caller contract
            unsafe fn dangerous() {}
            #[derive(clap::Parser)]
            struct Cli {
                /// help text
                field: u8,
            }
            "#,
        )
        .expect("fixture parses");
        let lines = allowed_doc_lines(&file);
        for allowed in [2, 3, 7] {
            assert!(lines.contains(&allowed), "line {allowed} should be allowed");
        }
    }

    #[test]
    fn comment_gate_keeps_exempt_directives_and_rejects_prose() {
        let dir = tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("crates/demo/src")).expect("crate src");
        fs::create_dir_all(dir.path().join("docs/engineering")).expect("docs");
        fs::write(
            dir.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/demo\"]\n",
        )
        .expect("workspace");
        fs::write(
            dir.path().join("crates/demo/Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .expect("manifest");
        fs::write(
            dir.path().join("docs/engineering/ipc-security.md"),
            "# IPC\n",
        )
        .expect("decision doc");
        fs::write(
            dir.path().join("crates/demo/src/lib.rs"),
            "// Cairn - High-performance Windows file search engine\n// Copyright (c) 2026 Cairn Contributors\n// SPDX-License-Identifier: Apache-2.0\n\n//! TODO stale module marker\n//! XXX stale module marker\n// HACK stale\n// 1. numbered step\n// Issue #42\n// PR #9\n// Seam 6\n// next milestone fixes this\n\n/// 1. Public numbered documentation.\npub fn numbered_doc() {}\n\n/// Public API.\npub fn public_api() {}\n\n/// Private prose.\nfn private_helper() {}\n\n// SAFETY: caller guarantees the operation is valid.\n// The guard outlives the unsafe call.\nfn safety_contract() {}\n\n// SAFETY: valid unsafe rationale.\n// FIXME stale continuation\nfn stale_safety() {}\n\n// See docs/engineering/ipc-security.md#ipc\nfn linked_constraint() {}\n\n// See docs/engineering/ipc-security.md#missing\nfn bad_link() {}\n\n// See docs/engineering/ipc-security.md#ipc extra prose\nfn prose_link() {}\n\n// Redundant prose.\nfn redundant() {}\n",
        )
        .expect("source");

        let report = check_comments(dir.path()).expect_err("prose must be rejected");
        assert!(report.contains("Private prose"), "{report}");
        assert!(report.contains("Redundant prose"), "{report}");
        assert!(report.contains("forbidden marker"), "{report}");
        assert!(report.contains("TODO"), "{report}");
        assert!(report.contains("FIXME"), "{report}");
        assert!(report.contains("XXX"), "{report}");
        assert!(report.contains("HACK"), "{report}");
        assert!(report.contains("numbered step narration"), "{report}");
        assert!(report.contains("Issue #"), "{report}");
        assert!(report.contains("PR #"), "{report}");
        assert!(report.contains("Seam"), "{report}");
        assert!(report.contains("unvalidated decision link"), "{report}");
        assert!(!report.contains("Public API"), "{report}");
        assert!(
            !report.contains("Public numbered documentation"),
            "{report}"
        );
        assert!(!report.contains("caller guarantees"), "{report}");
        assert!(!report.contains("guard outlives"), "{report}");
        assert!(!report.contains("linked_constraint"), "{report}");
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Whole-repository comment gate. Every Rust file must carry the exact license header. A comment
//! survives only as crate/module documentation, rustdoc on an item reachable through a library
//! target's public module chain or a public re-export, Clap/unsafe tool documentation, a
//! `SAFETY:` directive adjacent to an unsafe block, or a validated decision link. `pub(crate)`,
//! `pub(super)`, private fields, private items, bin-only crates, and `cfg(test)` items are not
//! public contracts.

use crate::gate_common::{normalize_rel, parallel_try_map};
use crate::hygiene_check::{ScannedSource, is_ident_char, scan_rust_source};
use crate::visibility::{FileVisibility, VisibilityIndex, has_cfg_test};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Fields, ForeignItem, ImplItem, Item, TraitItem, Visibility};

struct PreScannedCommentFile {
    canonical: PathBuf,
    rel: String,
    text: std::sync::Arc<String>,
    visibility: FileVisibility,
    scanned: ScannedSource,
    license_lines: BTreeSet<usize>,
    has_license: bool,
    needs_doc_check: bool,
}

#[cfg(test)]
pub(crate) fn check_comments_summary(workspace: &Path) -> Result<String, String> {
    let inventory = crate::gate_common::WorkspaceInventory::collect(workspace)?;
    check_comments_with_inventory(workspace, &inventory)
}

pub(crate) fn check_comments_with_inventory(
    workspace: &Path,
    inventory: &crate::gate_common::WorkspaceInventory,
) -> Result<String, String> {
    let files = inventory.rust_files().to_vec();
    let prescanned = parallel_try_map(&files, |file| {
        let text = inventory.text(file)?;
        let canonical =
            fs::canonicalize(file).map_err(|err| format!("{}: {err}", file.display()))?;
        let rel = normalize_rel(workspace, file);
        let parsed =
            syn::parse_file(&text).map_err(|err| format!("{rel}: unable to parse Rust: {err}"))?;
        let visibility = FileVisibility::extract(&parsed);
        let license_lines = license_header_lines(&text);
        let has_license = has_license_header(&text);
        let scanned = scan_rust_source(&text);
        let needs_doc_check = scanned.comments.iter().any(|(line, comment)| {
            let trimmed = comment.trim_start();
            !license_lines.contains(line)
                && !comment.starts_with('!')
                && !trimmed.starts_with("SAFETY:")
                && !trimmed.starts_with("See ")
        });
        Ok(PreScannedCommentFile {
            canonical,
            rel,
            text,
            visibility,
            scanned,
            license_lines,
            has_license,
            needs_doc_check,
        })
    })?;

    let summaries_by_path: BTreeMap<PathBuf, &FileVisibility> = prescanned
        .iter()
        .map(|entry| (entry.canonical.clone(), &entry.visibility))
        .collect();
    let visibility = VisibilityIndex::build_from_summaries(workspace, &summaries_by_path)?;
    let empty = BTreeSet::new();

    let per_file_violations = parallel_try_map(&prescanned, |entry| {
        let mut violations = Vec::new();
        let allowed_docs = if entry.needs_doc_check {
            let parsed = syn::parse_file(&entry.text)
                .map_err(|err| format!("{}: unable to parse Rust: {err}", entry.rel))?;
            let public_file = visibility.is_public_canonical(&entry.canonical);
            let reexported = visibility
                .reexported_names_canonical(&entry.canonical)
                .unwrap_or(&empty);
            allowed_doc_lines(&parsed, public_file, reexported, visibility.public_types())
        } else {
            BTreeSet::new()
        };
        if !entry.has_license {
            violations.push(format!("{}:1: missing license header", entry.rel));
        }
        let mut safety_line = None;

        for (line, comment) in &entry.scanned.comments {
            let line = *line;
            let trimmed = comment.trim_start();
            if let Some(marker) = banned_marker(comment) {
                violations.push(format!(
                    "{}:{line}: forbidden marker `{marker}` in comment",
                    entry.rel
                ));
                continue;
            }
            if trimmed.starts_with("SAFETY:") {
                if safety_guards_unsafe(&entry.scanned.code_lines, line) {
                    safety_line = Some(line);
                } else {
                    violations.push(format!(
                        "{}:{line}: SAFETY comment has no following unsafe operation",
                        entry.rel
                    ));
                    safety_line = None;
                }
                continue;
            }
            if safety_line.is_some_and(|previous| line == previous + 1) {
                safety_line = Some(line);
                continue;
            }
            safety_line = None;
            if entry.license_lines.contains(&line) || allowed_docs.contains(&line) {
                continue;
            }
            if comment.starts_with('!') {
                continue;
            }
            if let Some(target) = trimmed.strip_prefix("See ") {
                let mut parts = target.split_whitespace();
                let Some(target) = parts.next() else {
                    violations.push(format!(
                        "{}:{line}: unvalidated decision link `{comment}`",
                        entry.rel
                    ));
                    continue;
                };
                if parts.next().is_some() {
                    violations.push(format!(
                        "{}:{line}: unvalidated decision link `{comment}`",
                        entry.rel
                    ));
                    continue;
                }
                let target = target.trim_end_matches(['.', ',', ';', ':']);
                if decision_link_is_valid(workspace, target) {
                    continue;
                }
                violations.push(format!(
                    "{}:{line}: unvalidated decision link `{comment}`",
                    entry.rel
                ));
                continue;
            }
            violations.push(format!(
                "{}:{line}: non-exempt comment `{comment}`",
                entry.rel
            ));
        }
        Ok(violations)
    })?;

    let violations: Vec<String> = per_file_violations.into_iter().flatten().collect();
    if violations.is_empty() {
        return Ok(format!(
            "{} Rust files clean",
            xtask::output::format_count(files.len())
        ));
    }
    Err(format!(
        "{} comment violation(s):\n  {}",
        violations.len(),
        violations.join("\n  ")
    ))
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

fn has_license_header(text: &str) -> bool {
    let mut lines = text.lines().take(3).map(|line| line.trim_end_matches('\r'));
    matches!(
        lines.next(),
        Some("// Cairn - High-performance Windows file search engine")
    ) && matches!(
        lines.next(),
        Some("// Copyright (c) 2026 Cairn Contributors")
    ) && matches!(lines.next(), Some("// SPDX-License-Identifier: Apache-2.0"))
}

fn safety_guards_unsafe(code_lines: &[(usize, String)], comment_line: usize) -> bool {
    let mut code = code_lines
        .iter()
        .filter(|(line, _)| *line >= comment_line)
        .filter(|(_, code)| !code.trim().is_empty())
        .map(|(_, code)| code.trim());
    let Some(first) = code.next() else {
        return false;
    };
    if contains_unsafe_block(first) {
        return true;
    }
    let initializer = ["let ", "static ", "const "]
        .iter()
        .any(|prefix| first.starts_with(prefix))
        && first.ends_with('=');
    initializer && code.next().is_some_and(contains_unsafe_block)
}

fn contains_unsafe_block(code: &str) -> bool {
    let mut start = 0;
    while let Some(offset) = code[start..].find("unsafe") {
        let abs = start + offset;
        let end = abs + "unsafe".len();
        let prev_ok = code[..abs]
            .chars()
            .next_back()
            .is_none_or(|ch| !is_ident_char(ch));
        let next_ok = code[end..]
            .chars()
            .next()
            .is_none_or(|ch| !is_ident_char(ch));
        if prev_ok && next_ok && code[end..].trim_start().starts_with('{') {
            return true;
        }
        let step = code[abs..].chars().next().map_or(1, char::len_utf8);
        start = abs + step;
    }
    false
}

fn banned_marker(comment: &str) -> Option<&'static str> {
    let is_doc = comment.starts_with('/') || comment.starts_with('!');
    let comment = comment.trim_start_matches(['/', '!']).trim_start();
    if !is_doc && starts_with_numbered_step(comment) {
        return Some("numbered step narration");
    }
    ["TODO", "FIXME", "XXX", "HACK"]
        .into_iter()
        .find(|marker| contains_word_ci(comment, marker))
        .or_else(|| {
            ["next milestone", "the old code"]
                .into_iter()
                .find(|phrase| contains_phrase_ci(comment, phrase))
        })
        .or_else(|| {
            ["Issue #", "PR #"]
                .into_iter()
                .find(|prefix| contains_numbered_tag(comment, prefix))
        })
        .or_else(|| {
            ["Seam", "Phase", "Round", "Step"]
                .into_iter()
                .find(|tag| contains_stage_tag(comment, tag))
        })
        .or_else(|| {
            contains_requirement_identifier(comment).then_some("legacy requirement identifier")
        })
}

fn contains_requirement_identifier(comment: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "REL", "IDX", "NFR", "SVC", "QRY", "UI", "SET", "CNT", "DSV", "SM",
    ];
    let bytes = comment.as_bytes();
    for (start, _) in comment.char_indices() {
        let prev_ok =
            start == 0 || !(bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
        if !prev_ok {
            continue;
        }
        for prefix in PREFIXES {
            let Some(rest) = comment[start..].strip_prefix(prefix) else {
                continue;
            };
            let Some(digits) = rest.strip_prefix('-') else {
                continue;
            };
            let digit_len = digits.bytes().take_while(u8::is_ascii_digit).count();
            if digit_len == 0 {
                continue;
            }
            let after = digits
                .as_bytes()
                .get(digit_len)
                .is_none_or(|b| !(b.is_ascii_alphanumeric() || *b == b'_'));
            if after {
                return true;
            }
        }
    }
    false
}

fn starts_with_numbered_step(comment: &str) -> bool {
    let digit_len = comment.chars().take_while(char::is_ascii_digit).count();
    if digit_len == 0 {
        return false;
    }
    let rest = &comment[digit_len..];
    rest.starts_with(". ") || rest.starts_with(") ")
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

fn contains_word_ci(haystack: &str, needle: &str) -> bool {
    contains_word(&haystack.to_ascii_lowercase(), &needle.to_ascii_lowercase())
}

fn contains_numbered_tag(haystack: &str, tag: &str) -> bool {
    contains_tag_number(haystack, tag, false)
}

fn contains_stage_tag(haystack: &str, tag: &str) -> bool {
    contains_tag_number(haystack, tag, true)
}

fn contains_tag_number(haystack: &str, tag: &str, stage: bool) -> bool {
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
            let rest = lower[abs + needle.len()..]
                .trim_start_matches(|ch: char| ch.is_whitespace() || matches!(ch, '-' | '_' | ':'));
            let digit_len = rest.chars().take_while(char::is_ascii_digit).count();
            if digit_len > 0 {
                if !stage {
                    return true;
                }
                let after = &rest[digit_len..];
                let decimal = after.starts_with('.')
                    && after[1..].starts_with(|ch: char| ch.is_ascii_digit());
                let word = after.starts_with(|ch: char| ch.is_ascii_alphanumeric());
                if !decimal && !word {
                    return true;
                }
            }
        }
        let step = lower[abs..].chars().next().map_or(1, char::len_utf8);
        start = abs + step;
    }
    false
}

fn decision_link_is_valid(workspace: &Path, target: &str) -> bool {
    let (path, anchor) = target.split_once('#').unwrap_or((target, ""));
    if !path.starts_with("docs/") {
        return false;
    }
    if Path::new(path)
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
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
    markdown_anchors(&text).contains(anchor)
}

fn markdown_anchors(text: &str) -> BTreeSet<String> {
    let mut anchors = BTreeSet::new();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut fence: Option<(char, usize)> = None;
    for line in text.lines() {
        if let Some((marker, len)) = fence_marker(line) {
            match fence {
                Some((open, open_len)) if open == marker && len >= open_len => fence = None,
                None => fence = Some((marker, len)),
                _ => {}
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        let Some(heading) = line.trim_start().strip_prefix('#') else {
            continue;
        };
        let heading = heading.trim_start_matches('#').trim();
        if heading.is_empty() {
            continue;
        }
        let base = github_anchor(heading);
        let count = counts.entry(base.clone()).or_default();
        let anchor = if *count == 0 {
            base
        } else {
            format!("{base}-{count}")
        };
        *count += 1;
        anchors.insert(anchor);
    }
    anchors
}

fn fence_marker(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start();
    let marker = trimmed.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let len = trimmed.chars().take_while(|ch| *ch == marker).count();
    (len >= 3).then_some((marker, len))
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

fn allowed_doc_lines(
    file: &syn::File,
    public_file: bool,
    reexported: &BTreeSet<String>,
    public_types: &BTreeSet<String>,
) -> BTreeSet<usize> {
    let mut lines = BTreeSet::new();
    collect_attrs(&file.attrs, &mut lines);

    collect_items(
        &file.items,
        public_file,
        reexported,
        public_types,
        &mut lines,
    );
    UnsafeFnDocs(&mut lines).visit_file(file);
    lines
}

struct UnsafeFnDocs<'a>(&'a mut BTreeSet<usize>);

fn signature_is_unsafe(sig: &syn::Signature) -> bool {
    matches!(&sig.safety, syn::Safety::Unsafe(_))
}

impl<'ast> Visit<'ast> for UnsafeFnDocs<'_> {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        visit::visit_item_mod(self, node);
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        if signature_is_unsafe(&node.sig) {
            collect_attrs(&node.attrs, self.0);
        }
        visit::visit_item_fn(self, node);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        if signature_is_unsafe(&node.sig) {
            collect_attrs(&node.attrs, self.0);
        }
        visit::visit_impl_item_fn(self, node);
    }

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        if signature_is_unsafe(&node.sig) {
            collect_attrs(&node.attrs, self.0);
        }
        visit::visit_trait_item_fn(self, node);
    }

    fn visit_item_foreign_mod(&mut self, node: &'ast syn::ItemForeignMod) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        visit::visit_item_foreign_mod(self, node);
    }

    fn visit_foreign_item_fn(&mut self, node: &'ast syn::ForeignItemFn) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        if !matches!(node.sig.safety, syn::Safety::Safe(_)) {
            collect_attrs(&node.attrs, self.0);
        }
        visit::visit_foreign_item_fn(self, node);
    }
}

fn collect_items(
    items: &[Item],
    public: bool,
    reexported: &BTreeSet<String>,
    public_types: &BTreeSet<String>,
    lines: &mut BTreeSet<usize>,
) {
    for entry in items {
        match entry {
            Item::Mod(module) => {
                if has_cfg_test(&module.attrs) {
                    continue;
                }
                collect_attrs(&module.attrs, lines);
                let child_public = public && is_public(&module.vis);
                if let Some((_, items)) = &module.content {
                    collect_items(items, child_public, reexported, public_types, lines);
                }
            }
            Item::ForeignMod(item) if !has_cfg_test(&item.attrs) => {
                collect_foreign_items(&item.items, public, reexported, lines);
            }
            Item::Struct(item) => {
                let clap = has_clap_derive(&item.attrs);
                let path_public = item_public(entry, public);
                if path_public || is_reexported(entry, reexported) || clap {
                    collect_attrs(&item.attrs, lines);
                    collect_fields(&item.fields, clap, lines);
                }
            }
            Item::Enum(item) => {
                let clap = has_clap_derive(&item.attrs);
                let path_public = item_public(entry, public);
                let visible = path_public || is_reexported(entry, reexported);
                if visible || clap {
                    collect_attrs(&item.attrs, lines);
                    for variant in &item.variants {
                        collect_attrs(&variant.attrs, lines);
                        collect_fields(&variant.fields, visible || clap, lines);
                    }
                }
            }
            Item::Union(item) => {
                if item_public(entry, public) || is_reexported(entry, reexported) {
                    collect_attrs(&item.attrs, lines);
                    collect_named_fields(&item.fields, lines);
                }
            }
            Item::Trait(item) => {
                let visible = item_public(entry, public) || is_reexported(entry, reexported);
                if visible || item.unsafety.is_some() {
                    collect_attrs(&item.attrs, lines);
                    for trait_item in &item.items {
                        collect_trait_item(trait_item, lines);
                    }
                }
            }
            Item::Impl(item) => {
                if impl_is_public(item, public_types) && !has_cfg_test(&item.attrs) {
                    collect_attrs(&item.attrs, lines);
                    let trait_impl = item.trait_.is_some();
                    for impl_item in &item.items {
                        collect_impl_item(impl_item, trait_impl, lines);
                    }
                }
            }
            Item::Fn(item)
                if item_public(entry, public)
                    || is_reexported(entry, reexported)
                    || (signature_is_unsafe(&item.sig) && !has_cfg_test(&item.attrs)) =>
            {
                collect_attrs(&item.attrs, lines);
            }
            Item::Const(item) if item_public(entry, public) || is_reexported(entry, reexported) => {
                collect_attrs(&item.attrs, lines);
            }
            Item::Static(item)
                if item_public(entry, public) || is_reexported(entry, reexported) =>
            {
                collect_attrs(&item.attrs, lines);
            }
            Item::Type(item) if item_public(entry, public) || is_reexported(entry, reexported) => {
                collect_attrs(&item.attrs, lines);
            }
            Item::TraitAlias(item)
                if item_public(entry, public) || is_reexported(entry, reexported) =>
            {
                collect_attrs(&item.attrs, lines);
            }
            Item::ExternCrate(item)
                if item_public(entry, public) || is_reexported(entry, reexported) =>
            {
                collect_attrs(&item.attrs, lines);
            }
            _ => {}
        }
    }
}

fn collect_foreign_items(
    items: &[ForeignItem],
    public: bool,
    reexported: &BTreeSet<String>,
    lines: &mut BTreeSet<usize>,
) {
    for item in items {
        let (vis, attrs, ident) = match item {
            ForeignItem::Fn(item) => (&item.vis, &item.attrs, Some(&item.sig.ident)),
            ForeignItem::Static(item) => (&item.vis, &item.attrs, Some(&item.ident)),
            ForeignItem::Type(item) => (&item.vis, &item.attrs, Some(&item.ident)),
            _ => continue,
        };
        if has_cfg_test(attrs) {
            continue;
        }
        let visible = (public && is_public(vis))
            || ident.is_some_and(|ident| reexported.contains(&ident.to_string()));
        if visible {
            collect_attrs(attrs, lines);
        }
    }
}

fn item_public(item: &Item, public: bool) -> bool {
    item_vis_attrs(item)
        .is_some_and(|(vis, attrs)| public && is_public(vis) && !has_cfg_test(attrs))
}

fn is_reexported(item: &Item, reexported: &BTreeSet<String>) -> bool {
    let Some(name) = item_ident(item) else {
        return false;
    };
    reexported.contains(&name.to_string())
        && item_vis_attrs(item).is_some_and(|(_, attrs)| !has_cfg_test(attrs))
}

fn item_vis_attrs(item: &Item) -> Option<(&Visibility, &[syn::Attribute])> {
    match item {
        Item::Struct(item) => Some((&item.vis, &item.attrs)),
        Item::Enum(item) => Some((&item.vis, &item.attrs)),
        Item::Union(item) => Some((&item.vis, &item.attrs)),
        Item::Trait(item) => Some((&item.vis, &item.attrs)),
        Item::Fn(item) => Some((&item.vis, &item.attrs)),
        Item::Const(item) => Some((&item.vis, &item.attrs)),
        Item::Static(item) => Some((&item.vis, &item.attrs)),
        Item::Type(item) => Some((&item.vis, &item.attrs)),
        Item::TraitAlias(item) => Some((&item.vis, &item.attrs)),
        Item::ExternCrate(item) => Some((&item.vis, &item.attrs)),
        _ => None,
    }
}

fn item_ident(item: &Item) -> Option<&syn::Ident> {
    match item {
        Item::Struct(item) => Some(&item.ident),
        Item::Enum(item) => Some(&item.ident),
        Item::Union(item) => Some(&item.ident),
        Item::Trait(item) => Some(&item.ident),
        Item::Fn(item) => Some(&item.sig.ident),
        Item::Const(item) => Some(&item.ident),
        Item::Static(item) => Some(&item.ident),
        Item::Type(item) => Some(&item.ident),
        Item::TraitAlias(item) => Some(&item.ident),
        Item::ExternCrate(item) => Some(&item.ident),
        _ => None,
    }
}

fn collect_fields(fields: &Fields, all_public: bool, lines: &mut BTreeSet<usize>) {
    for field in fields.iter() {
        if has_cfg_test(&field.attrs) {
            continue;
        }
        if all_public || is_public(&field.vis) {
            collect_attrs(&field.attrs, lines);
        }
    }
}

fn collect_named_fields(fields: &syn::FieldsNamed, lines: &mut BTreeSet<usize>) {
    for field in &fields.named {
        if has_cfg_test(&field.attrs) {
            continue;
        }
        if is_public(&field.vis) {
            collect_attrs(&field.attrs, lines);
        }
    }
}

fn collect_trait_item(item: &TraitItem, lines: &mut BTreeSet<usize>) {
    let attrs = match item {
        TraitItem::Const(item) => &item.attrs,
        TraitItem::Fn(item) => &item.attrs,
        TraitItem::Type(item) => &item.attrs,
        _ => return,
    };
    if !has_cfg_test(attrs) {
        collect_attrs(attrs, lines);
    }
}

fn collect_impl_item(item: &ImplItem, trait_impl: bool, lines: &mut BTreeSet<usize>) {
    let (attrs, visible) = match item {
        ImplItem::Const(item) => (&item.attrs, trait_impl || is_public(&item.vis)),
        ImplItem::Fn(item) => (&item.attrs, trait_impl || is_public(&item.vis)),
        ImplItem::Type(item) => (&item.attrs, trait_impl || is_public(&item.vis)),
        _ => return,
    };
    if visible && !has_cfg_test(attrs) {
        collect_attrs(attrs, lines);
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

fn impl_is_public(item: &syn::ItemImpl, public_types: &BTreeSet<String>) -> bool {
    type_name(&item.self_ty).is_some_and(|name| public_types.contains(&name))
        || item.trait_.as_ref().is_some_and(|(path, _)| {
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
    use super::{allowed_doc_lines, check_comments_summary, markdown_anchors};
    use std::collections::BTreeSet;
    use std::fs;
    use tempfile::{TempDir, tempdir};

    const LICENSE_HEADER: &str = "// Cairn - High-performance Windows file search engine\n// Copyright (c) 2026 Cairn Contributors\n// SPDX-License-Identifier: Apache-2.0\n\n";

    fn source_workspace(source: &str) -> TempDir {
        source_workspace_with_header(source, true)
    }

    fn source_workspace_with_header(source: &str, header: bool) -> TempDir {
        workspace_for(source, "src/lib.rs", header)
    }

    fn workspace_for(source: &str, target: &str, header: bool) -> TempDir {
        let dir = tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("crates/demo/src")).expect("crate src");
        fs::create_dir_all(dir.path().join("docs")).expect("docs");
        fs::write(
            dir.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/demo\"]\n",
        )
        .expect("workspace");
        fs::write(
            dir.path().join("crates/demo/Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
        )
        .expect("manifest");
        let source = if header {
            format!("{LICENSE_HEADER}{source}")
        } else {
            source.to_string()
        };
        fs::write(dir.path().join("crates/demo").join(target), source).expect("source");
        dir
    }

    fn bin_workspace(source: &str) -> TempDir {
        workspace_for(source, "src/main.rs", true)
    }

    #[test]
    fn markdown_anchors_skip_fences_and_suffix_duplicates() {
        let anchors =
            markdown_anchors("# Title\n\n```\n# Not a heading\n```\n\n## Repeat\n## Repeat\n");
        assert!(anchors.contains("title"));
        assert!(!anchors.contains("not-a-heading"));
        assert!(anchors.contains("repeat"));
        assert!(anchors.contains("repeat-1"));
    }

    #[test]
    fn effective_visibility_limits_item_docs() {
        let dir = source_workspace("pub mod api {\n    /// Public API.\n    pub fn run() {}\n}\n");
        check_comments_summary(dir.path()).expect("public module docs pass");

        let dir =
            source_workspace("mod internal {\n    /// Internal prose.\n    pub fn run() {}\n}\n");
        let report = check_comments_summary(dir.path()).expect_err("private module docs fail");
        assert!(report.contains("Internal prose"), "{report}");

        let dir = source_workspace(
            "#[cfg(test)]\nmod tests {\n    /// Test helper.\n    pub fn helper() {}\n}\n",
        );
        let report = check_comments_summary(dir.path()).expect_err("test-only docs fail");
        assert!(report.contains("Test helper"), "{report}");

        let dir = source_workspace(
            "#[cfg(not(test))]\npub mod always {\n    /// Present in non-test builds.\n    pub fn run() {}\n}\n",
        );
        check_comments_summary(dir.path()).expect("not(test) docs pass");

        let dir = source_workspace(
            "#[cfg(feature = \"testing\")]\npub mod feature {\n    /// Feature docs.\n    pub fn run() {}\n}\n",
        );
        check_comments_summary(dir.path()).expect("feature docs pass");

        let dir = source_workspace(
            "#[cfg(any(test, feature = \"x\"))]\npub mod either {\n    /// Production or test builds.\n    pub fn run() {}\n}\n",
        );
        check_comments_summary(dir.path()).expect("any(test, feature) docs pass");

        let dir = source_workspace(
            "#[cfg(all(test, feature = \"x\"))]\npub mod test_only {\n    /// Test-only combination.\n    pub fn run() {}\n}\n",
        );
        let report = check_comments_summary(dir.path()).expect_err("all(test, feature) docs fail");
        assert!(report.contains("Test-only combination"), "{report}");

        let dir = source_workspace(
            "mod internal {\n    /// Re-exported API.\n    pub struct Thing;\n}\npub use internal::Thing;\n",
        );
        check_comments_summary(dir.path()).expect("public re-export docs pass");

        let dir = bin_workspace("/// Bin-only API.\npub fn run() {}\n");
        let report = check_comments_summary(dir.path()).expect_err("bin-only docs fail");
        assert!(report.contains("Bin-only API"), "{report}");
    }

    #[test]
    fn rust_sources_require_a_license_header() {
        let dir = source_workspace_with_header("fn item() {}\n", false);
        let report =
            check_comments_summary(dir.path()).expect_err("missing header must be rejected");
        assert!(report.contains("missing license header"), "{report}");
    }

    #[test]
    fn marker_variants_are_rejected() {
        for source in [
            "// 1) numbered step\nfn item() {}\n",
            "// Seam-6\nfn item() {}\n",
            "// Seam6\nfn item() {}\n",
            "// Phase_2\nfn item() {}\n",
            "// Step:1\nfn item() {}\n",
            "// Issue #42.1\nfn item() {}\n",
            "// PR #9.1\nfn item() {}\n",
            "// todo: lowercase marker\nfn item() {}\n",
            "// fixme lowercase marker\nfn item() {}\n",
        ] {
            let dir = source_workspace(source);
            let report = check_comments_summary(dir.path()).expect_err("marker must be rejected");
            assert!(report.contains("forbidden marker"), "{source}: {report}");
        }
    }

    #[test]
    fn legacy_requirement_identifiers_are_banned_but_legitimate_tokens_are_not() {
        for comment in [
            " covers UI-01 and SVC-05 handling",
            "!IDX-12 pipeline",
            "/ (QRY-07) offset contract",
            " SPEC SET-02 data root, SM-2 budget",
        ] {
            assert_eq!(
                super::banned_marker(comment),
                Some("legacy requirement identifier"),
                "{comment}"
            );
        }
        for comment in [
            " UTF-8 encoding and UTF-16 units",
            " SHA-256 hex digest",
            " HTTP-404 style response",
            " PDF-1.4 fixture bytes",
            " Win32 file system paths",
        ] {
            assert_eq!(super::banned_marker(comment), None, "{comment}");
        }
    }

    #[test]
    fn rustfmt_comment_is_not_a_directive() {
        let dir = source_workspace("// rustfmt::skip\nfn item() {}\n");
        let report = check_comments_summary(dir.path()).expect_err("comment form must be rejected");
        assert!(report.contains("non-exempt comment"), "{report}");
        assert!(report.contains("rustfmt::skip"), "{report}");
    }

    #[test]
    fn decision_links_cannot_escape_the_docs_tree() {
        let dir = source_workspace("// See docs/../Cargo.toml\nfn item() {}\n");
        let report =
            check_comments_summary(dir.path()).expect_err("path traversal must be rejected");
        assert!(report.contains("unvalidated decision link"), "{report}");
    }

    #[test]
    fn safety_comments_require_a_following_unsafe_operation() {
        let dir = source_workspace("// SAFETY: no unsafe operation follows.\nfn item() {}\n");
        let report =
            check_comments_summary(dir.path()).expect_err("inactive SAFETY must be rejected");
        assert!(
            report.contains("SAFETY comment has no following unsafe operation"),
            "{report}"
        );

        let dir = source_workspace(
            "fn item() {\n    // SAFETY: the block is valid.\n    unsafe { 0 };\n}\n",
        );
        check_comments_summary(dir.path()).expect("active SAFETY block must be accepted");

        let dir = source_workspace("// SAFETY: declarations use docs.\nunsafe fn item() {}\n");
        let report =
            check_comments_summary(dir.path()).expect_err("unsafe fn is not an unsafe block");
        assert!(
            report.contains("SAFETY comment has no following unsafe operation"),
            "{report}"
        );

        let dir = source_workspace(
            "fn outer() {\n    // SAFETY: the initializer is valid.\n    let _ =\n        unsafe { 0 };\n}\n",
        );
        check_comments_summary(dir.path()).expect("let initializer SAFETY must be accepted");

        let dir = source_workspace(
            "fn outer() {\n    // SAFETY: this is not the unsafe block.\n    let x = 1;\n    unsafe { let _ = x; }\n}\n",
        );
        let report = check_comments_summary(dir.path())
            .expect_err("SAFETY must be adjacent to its unsafe block");
        assert!(
            report.contains("SAFETY comment has no following unsafe operation"),
            "{report}"
        );
    }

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
        let empty = BTreeSet::new();
        let public_types = BTreeSet::from(["Public".to_string()]);
        let lines = allowed_doc_lines(&file, true, &empty, &public_types);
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
        let empty = BTreeSet::new();
        let lines = allowed_doc_lines(&file, false, &empty, &empty);
        for allowed in [2, 3, 7] {
            assert!(lines.contains(&allowed), "line {allowed} should be allowed");
        }
    }

    #[test]
    fn foreign_function_docs_follow_explicit_safety() {
        let file = syn::parse_file(
            r#"
unsafe extern "C" {
    /// # Safety
    /// inherited contract
    fn inherited();
    /// # Safety
    /// explicit contract
    unsafe fn explicit();
    /// safe contract
    safe fn safe();
}
extern "C" {
    /// # Safety
    /// bare extern contract
    fn bare();
}
"#,
        )
        .expect("fixture parses");
        let empty = BTreeSet::new();
        let lines = allowed_doc_lines(&file, false, &empty, &empty);
        for allowed in [3, 4, 6, 7, 13, 14] {
            assert!(lines.contains(&allowed), "line {allowed} should be allowed");
        }
        assert!(!lines.contains(&9), "line 9 should be rejected");
    }

    #[test]
    fn public_foreign_items_keep_public_docs() {
        let file = syn::parse_file(
            r#"
unsafe extern "C" {
    /// public safe function
    pub safe fn public_safe();
    /// public static
    pub static PUBLIC_VALUE: u8;
    /// private safe function
    safe fn private_safe();
}
"#,
        )
        .expect("fixture parses");
        let empty = BTreeSet::new();
        let public_lines = allowed_doc_lines(&file, true, &empty, &empty);
        for allowed in [3, 5] {
            assert!(
                public_lines.contains(&allowed),
                "line {allowed} should be allowed"
            );
        }
        assert!(!public_lines.contains(&7));

        let reexported = BTreeSet::from(["public_safe".to_string()]);
        let reexported_lines = allowed_doc_lines(&file, false, &reexported, &empty);
        assert!(reexported_lines.contains(&3));
        assert!(!reexported_lines.contains(&5));
        assert!(!reexported_lines.contains(&7));
    }

    #[test]
    fn cfg_test_unsafe_items_do_not_gain_doc_exemptions() {
        let dir = source_workspace(
            r#"
#[cfg(test)]
/// test function contract
unsafe fn test_only() {}

#[cfg(test)]
/// test foreign contract
unsafe extern "C" {
    fn foreign();
}

#[cfg(test)]
mod tests {
    /// nested test contract
    unsafe fn nested() {}
}
"#,
        );
        let report = check_comments_summary(dir.path()).expect_err("test-only docs must fail");
        for prose in [
            "test function contract",
            "test foreign contract",
            "nested test contract",
        ] {
            assert!(report.contains(prose), "{report}");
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
            "[package]\nname = \"demo\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
        )
        .expect("manifest");
        fs::write(
            dir.path().join("docs/engineering/ipc-security.md"),
            "# IPC\n",
        )
        .expect("decision doc");
        fs::write(
            dir.path().join("crates/demo/src/lib.rs"),
            "// Cairn - High-performance Windows file search engine\n// Copyright (c) 2026 Cairn Contributors\n// SPDX-License-Identifier: Apache-2.0\n\n//! TODO stale module marker\n//! XXX stale module marker\n// HACK stale\n// 1. numbered step\n// Issue #42\n// PR #9\n// Seam 6\n// next milestone fixes this\n\n/// 1. Public numbered documentation.\npub fn numbered_doc() {}\n\n/// Public API.\npub fn public_api() {}\n\n/// Private prose.\nfn private_helper() {}\n\nfn safety_contract() {\n// SAFETY: caller guarantees the operation is valid.\n// The guard outlives the unsafe call.\nunsafe { 0 };\n}\n\n// SAFETY: valid unsafe rationale.\n// FIXME stale continuation\nfn stale_safety() {}\n\n// SAFETY: this safe function has no unsafe operation.\nfn fake_safety() {}\n\n// See docs/engineering/ipc-security.md#ipc\nfn linked_constraint() {}\n\n// See docs/engineering/ipc-security.md#missing\nfn bad_link() {}\n\n// See docs/engineering/ipc-security.md#ipc extra prose\nfn prose_link() {}\n\n// Redundant prose.\nfn redundant() {}\n",
        )
        .expect("source");

        let report = check_comments_summary(dir.path()).expect_err("prose must be rejected");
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
        assert!(
            report.contains("SAFETY comment has no following unsafe operation"),
            "{report}"
        );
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

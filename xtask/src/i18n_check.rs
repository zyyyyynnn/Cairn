// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Each desktop entry and its native extension share their product's Fluent catalogs.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::hygiene_check::{
    is_ident_char, match_quoted_string_prefix, match_raw_string_start, scan_quoted_string,
    scan_raw_string, try_skip_char_literal, try_skip_comment,
};
use xtask::versioning::normalize_path;

const LOCALE_NAMES: [&str; 2] = ["zh-CN", "en-US"];
const MAINTENANCE: &str = "cairn-setup";

#[cfg(test)]
pub(crate) fn check_i18n_summary(workspace: &Path) -> Result<String, String> {
    let inventory = crate::gate_common::WorkspaceInventory::collect(workspace)?;
    check_i18n_with_inventory(workspace, &inventory)
}

pub(crate) fn check_i18n_with_inventory(
    workspace: &Path,
    inventory: &crate::gate_common::WorkspaceInventory,
) -> Result<String, String> {
    let mut report = String::new();
    let catalogs = catalogs(workspace, inventory);
    if catalogs.is_empty() {
        return Err(format!(
            "No directory owns a locales directory with {}.",
            LOCALE_NAMES.join(" and ")
        ));
    }

    let checked = catalogs.len();
    for (owner, locales, sources) in catalogs {
        if let Err(problems) = check_catalog(&owner, &locales, sources, inventory) {
            let _ = writeln!(report, "{problems}");
        }
    }

    if !report.is_empty() {
        return Err(report.trim_end().to_string());
    }

    Ok(format!(
        "{checked} {} aligned ({} / {})",
        xtask::output::plural(checked, "catalog", "catalogs"),
        LOCALE_NAMES[0],
        LOCALE_NAMES[1]
    ))
}

fn catalogs(
    workspace: &Path,
    inventory: &crate::gate_common::WorkspaceInventory,
) -> Vec<(String, PathBuf, Vec<PathBuf>)> {
    crate::gate_common::catalog_owners(workspace)
        .into_iter()
        .map(|(owner, dir)| {
            let sources = owner_sources(workspace, inventory, &owner, &dir);
            (owner, dir.join("locales"), sources)
        })
        .collect()
}

fn owner_sources(
    workspace: &Path,
    inventory: &crate::gate_common::WorkspaceInventory,
    owner: &str,
    owner_dir: &Path,
) -> Vec<PathBuf> {
    match owner {
        crate::gate_common::DESKTOP_APP => {
            let mut sources = desktop_sources(workspace, inventory, false);
            sources.extend(inventory.files_under(&workspace.join("crates/cairn-app/src")));
            sources.extend(inventory.files_under(&workspace.join("crates/cairn-desktop/src")));
            sources
        }
        MAINTENANCE => {
            let mut sources = inventory.files_under(&owner_dir.join("src"));
            sources.extend(desktop_sources(workspace, inventory, true));
            sources
        }
        _ => inventory.files_under(&owner_dir.join("src")),
    }
}

fn desktop_sources(
    workspace: &Path,
    inventory: &crate::gate_common::WorkspaceInventory,
    maintenance: bool,
) -> Vec<PathBuf> {
    let desktop = workspace.join(crate::gate_common::DESKTOP_APP);
    inventory
        .files_under(&desktop)
        .into_iter()
        .filter(|file| {
            let rel = crate::gate_common::normalize_rel(&desktop, file);
            let in_maintenance = rel == "Setup.tsx"
                || rel.starts_with("src/setup")
                || rel.starts_with("ext/cairn-maintenance/");
            maintenance == in_maintenance
                && !crate::gate_common::is_standalone_test_file(&rel)
                && !rel.ends_with(".test.tsx")
                && !rel.ends_with(".test.ts")
                && !rel.ends_with(".d.ts")
        })
        .collect()
}

fn check_catalog(
    owner: &str,
    locales_dir: &Path,
    sources: Vec<PathBuf>,
    inventory: &crate::gate_common::WorkspaceInventory,
) -> Result<(), String> {
    let mut messages_by_locale: Vec<BTreeMap<String, BTreeSet<String>>> = Vec::new();
    let mut locale_sources = Vec::new();
    for locale in LOCALE_NAMES {
        let path = locales_dir.join(format!("{locale}.ftl"));
        let source = fs::read_to_string(&path).map_err(|e| format!("{owner}: {path:?}: {e}"))?;
        messages_by_locale.push(extract_messages(&source));
        locale_sources.push(source);
    }

    let zh_messages = &messages_by_locale[0];
    let en_messages = &messages_by_locale[1];
    let zh: BTreeSet<String> = zh_messages.keys().cloned().collect();
    let en: BTreeSet<String> = en_messages.keys().cloned().collect();
    let mut problems = String::new();

    let missing_in_en: Vec<&String> = zh.difference(&en).collect();
    let missing_in_zh: Vec<&String> = en.difference(&zh).collect();
    if !missing_in_en.is_empty() || !missing_in_zh.is_empty() {
        let _ = writeln!(
            problems,
            "{owner}: the two locales are not aligned.\n  in {} but not {}: {missing_in_en:?}\n  in {} but not {}: {missing_in_zh:?}",
            LOCALE_NAMES[0], LOCALE_NAMES[1], LOCALE_NAMES[1], LOCALE_NAMES[0]
        );
        return Err(problems);
    }

    for (locale, source) in LOCALE_NAMES.iter().zip(&locale_sources) {
        for key in ellipsis_violations(source) {
            let _ = writeln!(
                problems,
                "{owner}: {locale} message {key} uses an ellipsis outside ongoing status text."
            );
        }
    }

    let mut var_mismatches = Vec::new();
    for (key, zh_vars) in zh_messages {
        if let Some(en_vars) = en_messages.get(key)
            && zh_vars != en_vars
        {
            var_mismatches.push(format!(
                "  {key}: {} has {:?}, {} has {:?}",
                LOCALE_NAMES[0], zh_vars, LOCALE_NAMES[1], en_vars
            ));
        }
    }
    if !var_mismatches.is_empty() {
        let _ = writeln!(
            problems,
            "{owner}: placeholder variables differ between {} and {}:\n{}",
            LOCALE_NAMES[0],
            LOCALE_NAMES[1],
            var_mismatches.join("\n")
        );
    }

    let literals = collect_literals(sources, inventory)?;
    let namespaces = namespaces(&zh);

    let undefined: Vec<&String> = literals
        .keys()
        .filter(|literal| is_message_shaped(literal, &namespaces) && !zh.contains(*literal))
        .collect();
    if !undefined.is_empty() {
        let _ = writeln!(
            problems,
            "{owner}: the code asks for message ids that no locale defines."
        );
        for literal in undefined {
            let _ = writeln!(problems, "  {literal} ({})", literals[literal].display());
        }
    }

    let composed = composition_prefixes(&literals);
    let orphans: Vec<&String> = zh
        .iter()
        .filter(|key| !literals.contains_key(*key))
        .filter(|key| !composed.iter().any(|prefix| key.starts_with(prefix)))
        .collect();
    if !orphans.is_empty() {
        let _ = writeln!(
            problems,
            "{owner}: the locale defines message ids that no code asks for."
        );
        for key in orphans {
            let _ = writeln!(problems, "  {key}");
        }
    }

    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

fn fluent_messages(content: &str) -> Vec<(String, String)> {
    let mut messages = Vec::new();
    let mut current: Option<(String, String)> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.starts_with('#') {
            continue;
        }
        if !line.is_empty() && !line.starts_with(char::is_whitespace) {
            if let Some(message) = current.take() {
                messages.push(message);
            }
            if let Some((raw_key, rhs)) = line.split_once('=') {
                let key = raw_key.trim();
                if is_message_key(key) {
                    current = Some((key.to_string(), rhs.to_string()));
                    continue;
                }
            }
        }
        if let Some((_, text)) = current.as_mut() {
            text.push('\n');
            text.push_str(line);
        }
    }
    if let Some(message) = current {
        messages.push(message);
    }
    messages
}

fn is_message_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && key.starts_with(|c: char| c.is_ascii_alphabetic())
}

fn extract_messages(content: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut messages = BTreeMap::new();
    for (key, text) in fluent_messages(content) {
        let vars = messages.entry(key).or_default();
        for line in text.lines() {
            collect_line_placeholders(line, vars);
        }
    }
    messages
}

fn ellipsis_violations(content: &str) -> Vec<String> {
    fluent_messages(content)
        .into_iter()
        .filter_map(|(key, text)| {
            if text.contains("...") || (text.contains('…') && !is_ongoing_status_key(&key)) {
                Some(key)
            } else {
                None
            }
        })
        .collect()
}

fn is_ongoing_status_key(key: &str) -> bool {
    key.starts_with("status_") && key.ends_with("_in_progress")
}

fn collect_line_placeholders(line: &str, vars: &mut BTreeSet<String>) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'{' {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'$' {
            j += 1;
            let start = j;
            while j < bytes.len()
                && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'-')
            {
                j += 1;
            }
            if j > start {
                let mut k = j;
                while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                    k += 1;
                }
                if !bytes[k..].starts_with(b"->") {
                    vars.insert(line[start..j].to_string());
                }
            }
        }
        i += 1;
    }
}

fn namespaces(keys: &BTreeSet<String>) -> BTreeSet<String> {
    keys.iter()
        .filter_map(|key| key.split('_').next())
        .filter(|segment| !segment.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn is_message_shaped(literal: &str, namespaces: &BTreeSet<String>) -> bool {
    let Some((namespace, rest)) = literal.split_once('_') else {
        return false;
    };
    if !namespaces.contains(namespace) || rest.is_empty() {
        return false;
    }
    rest.split('_').all(|segment| {
        !segment.is_empty()
            && segment
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    })
}

fn composition_prefixes(literals: &BTreeMap<String, PathBuf>) -> Vec<String> {
    let mut prefixes: Vec<String> = literals
        .keys()
        .filter_map(|literal| {
            let head = literal.split('{').next()?;
            head.ends_with('_').then(|| head.to_string())
        })
        .collect();
    prefixes.sort();
    prefixes.dedup();
    prefixes
}

fn collect_literals(
    sources: Vec<PathBuf>,
    inventory: &crate::gate_common::WorkspaceInventory,
) -> Result<BTreeMap<String, PathBuf>, String> {
    let mut scanned_files = Vec::new();
    let mut excluded_files = BTreeSet::new();
    let mut excluded_dirs = BTreeSet::new();

    for path in sources {
        let text = inventory.text(&path)?;
        let scan = scan_source(&path, &text);
        if scan.whole_file_is_test {
            excluded_files.insert(normalize_path(&path));
            continue;
        }
        for mod_path in scan.excluded_modules {
            if mod_path.extension().is_some_and(|ext| ext == "rs") {
                excluded_files.insert(mod_path);
            } else {
                excluded_dirs.insert(mod_path);
            }
        }
        scanned_files.push((path, scan.literals));
    }

    let mut literals = BTreeMap::new();
    for (path, file_literals) in scanned_files {
        let norm = normalize_path(&path);
        if excluded_files.contains(&norm) || excluded_dirs.iter().any(|dir| norm.starts_with(dir)) {
            continue;
        }
        for literal in file_literals {
            literals.entry(literal).or_insert_with(|| path.clone());
        }
    }
    Ok(literals)
}

struct ScannedLiterals {
    literals: Vec<String>,
    excluded_modules: Vec<PathBuf>,
    whole_file_is_test: bool,
}

fn skip_ts_regex(chars: &[char], slash: usize) -> Option<usize> {
    let previous = chars[..slash].iter().rfind(|ch| !ch.is_whitespace());
    if previous.is_some_and(|ch| !"([{=,:;!&|?>".contains(*ch)) {
        return None;
    }
    let mut in_class = false;
    let mut i = slash + 1;
    while i < chars.len() {
        match chars[i] {
            '\n' | '\r' => return None,
            '\\' => i += 1,
            '[' => in_class = true,
            ']' => in_class = false,
            '/' if !in_class => return Some(i + 1),
            _ => {}
        }
        i += 1;
    }
    None
}

fn scan_source(file_path: &Path, text: &str) -> ScannedLiterals {
    let typescript = matches!(
        file_path.extension().and_then(|s| s.to_str()),
        Some("ts" | "tsx")
    );
    let chars: Vec<char> = text.chars().collect();
    let mut literals = Vec::new();
    let mut excluded_modules = Vec::new();
    let mut i = 0usize;

    while i < chars.len() {
        if let Some(next) = try_skip_comment(&chars, i) {
            i = next;
            continue;
        }
        if typescript {
            if chars[i] == '/'
                && let Some(next) = skip_ts_regex(&chars, i)
            {
                i = next;
            } else if matches!(chars[i], '"' | '\'' | '`') {
                let (literal, next) = scan_quoted_string(&chars, i + 1);
                literals.push(literal);
                i = next;
            } else {
                i += 1;
            }
            continue;
        }
        if chars[i] == '#'
            && chars.get(i + 1) == Some(&'!')
            && chars.get(i + 2) == Some(&'[')
            && let Some((attr, after)) = parse_attribute_body(&chars, i + 2)
        {
            if is_cfg_test_attr(&attr) {
                return ScannedLiterals {
                    literals: Vec::new(),
                    excluded_modules: Vec::new(),
                    whole_file_is_test: true,
                };
            }
            i = after;
            continue;
        }
        if chars[i] == '#'
            && chars.get(i + 1) == Some(&'[')
            && let Some((attr, after)) = parse_attribute_body(&chars, i + 1)
            && is_cfg_test_attr(&attr)
        {
            i = skip_cfg_test_item(&chars, after, file_path, &mut excluded_modules);
            continue;
        }
        if let Some((after_open, hashes)) = match_raw_string_start(&chars, i) {
            let (raw, next) = scan_raw_string(&chars, after_open, hashes);
            literals.push(raw);
            i = next;
            continue;
        }
        if let Some(after_prefix) = match_quoted_string_prefix(&chars, i) {
            let (lit, next) = scan_quoted_string(&chars, after_prefix);
            literals.push(lit);
            i = next;
            continue;
        }
        if let Some(next) = try_skip_char_literal(&chars, i) {
            i = next;
            continue;
        }
        i += 1;
    }

    ScannedLiterals {
        literals,
        excluded_modules,
        whole_file_is_test: false,
    }
}

fn skip_ws_and_comments(chars: &[char], i: &mut usize) {
    while *i < chars.len() {
        if chars[*i].is_whitespace() {
            *i += 1;
        } else if let Some(next) = try_skip_comment(chars, *i) {
            *i = next;
        } else {
            break;
        }
    }
}

fn parse_attribute_body(chars: &[char], open_bracket: usize) -> Option<(String, usize)> {
    if chars.get(open_bracket) != Some(&'[') {
        return None;
    }
    let mut i = open_bracket + 1;
    let mut depth = 1usize;
    let mut body = String::new();

    while i < chars.len() && depth > 0 {
        if let Some(next) = try_skip_comment(chars, i) {
            i = next;
            continue;
        }
        if let Some((after_open, hashes)) = match_raw_string_start(chars, i) {
            let (raw, next) = scan_raw_string(chars, after_open, hashes);
            body.push('"');
            body.push_str(&raw);
            body.push('"');
            i = next;
            continue;
        }
        if let Some(after_prefix) = match_quoted_string_prefix(chars, i) {
            let (lit, next) = scan_quoted_string(chars, after_prefix);
            body.push('"');
            body.push_str(&lit);
            body.push('"');
            i = next;
            continue;
        }
        if let Some(next) = try_skip_char_literal(chars, i) {
            i = next;
            continue;
        }
        match chars[i] {
            '[' => {
                depth += 1;
                body.push('[');
            }
            ']' => {
                depth -= 1;
                if depth > 0 {
                    body.push(']');
                }
            }
            ch => body.push(ch),
        }
        i += 1;
    }

    (depth == 0).then_some((body, i))
}

fn is_cfg_test_attr(attr_body: &str) -> bool {
    let compact: String = attr_body.chars().filter(|ch| !ch.is_whitespace()).collect();
    compact == "cfg(test)"
}

fn extract_path_attr(attr_body: &str) -> Option<String> {
    let trimmed = attr_body.trim();
    let rest = trimmed.strip_prefix("path")?.trim_start();
    let rest = rest.strip_prefix('=')?.trim();
    let inner = rest.strip_prefix('"')?.strip_suffix('"')?;
    Some(inner.to_string())
}

fn skip_cfg_test_item(
    chars: &[char],
    mut i: usize,
    file_path: &Path,
    excluded_modules: &mut Vec<PathBuf>,
) -> usize {
    let mut path_attr: Option<String> = None;
    loop {
        skip_ws_and_comments(chars, &mut i);
        if i < chars.len()
            && chars[i] == '#'
            && chars.get(i + 1) == Some(&'[')
            && let Some((attr, after)) = parse_attribute_body(chars, i + 1)
        {
            if let Some(p) = extract_path_attr(&attr) {
                path_attr = Some(p);
            }
            i = after;
            continue;
        }
        break;
    }

    let mut brace_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut saw_brace = false;
    let mut needs_semicolon_after_brace = false;
    let mut header_idents: Vec<String> = Vec::new();
    let mut cur_ident = String::new();

    while i < chars.len() {
        if let Some(next) = try_skip_comment(chars, i) {
            i = next;
            continue;
        }
        if let Some((after_open, hashes)) = match_raw_string_start(chars, i) {
            let (_, next) = scan_raw_string(chars, after_open, hashes);
            i = next;
            continue;
        }
        if let Some(after_prefix) = match_quoted_string_prefix(chars, i) {
            let (_, next) = scan_quoted_string(chars, after_prefix);
            i = next;
            continue;
        }
        if let Some(next) = try_skip_char_literal(chars, i) {
            i = next;
            continue;
        }

        let ch = chars[i];
        if brace_depth == 0 && paren_depth == 0 && bracket_depth == 0 && !saw_brace {
            if is_ident_char(ch) {
                cur_ident.push(ch);
                i += 1;
                continue;
            }
            if !cur_ident.is_empty() {
                header_idents.push(std::mem::take(&mut cur_ident));
            }
        }

        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            '{' => {
                if brace_depth == 0 && paren_depth == 0 && bracket_depth == 0 {
                    saw_brace = true;
                    needs_semicolon_after_brace = starts_value_or_type_alias(&header_idents);
                }
                brace_depth += 1;
            }
            '}' => {
                brace_depth = brace_depth.saturating_sub(1);
                if saw_brace && brace_depth == 0 && paren_depth == 0 && bracket_depth == 0 {
                    i += 1;
                    if !needs_semicolon_after_brace {
                        return i;
                    }
                    continue;
                }
            }
            ';' if brace_depth == 0 && paren_depth == 0 && bracket_depth == 0 => {
                if !saw_brace
                    && header_idents.len() >= 2
                    && header_idents[header_idents.len() - 2] == "mod"
                {
                    let mod_name = &header_idents[header_idents.len() - 1];
                    record_excluded_module(
                        file_path,
                        mod_name,
                        path_attr.as_deref(),
                        excluded_modules,
                    );
                }
                return i + 1;
            }
            _ => {}
        }
        i += 1;
    }

    i
}

fn starts_value_or_type_alias(idents: &[String]) -> bool {
    let mut idx = 0usize;
    if idents.get(idx).is_some_and(|w| w == "pub") {
        idx += 1;
        if idents
            .get(idx)
            .is_some_and(|w| matches!(w.as_str(), "crate" | "super" | "self"))
        {
            idx += 1;
        }
    }
    match idents.get(idx).map(String::as_str) {
        Some("static" | "type") => true,
        Some("const") => !matches!(
            idents.get(idx + 1).map(String::as_str),
            Some("fn" | "unsafe" | "extern")
        ),
        _ => false,
    }
}

fn record_excluded_module(
    parent_file: &Path,
    mod_name: &str,
    path_attr: Option<&str>,
    excluded: &mut Vec<PathBuf>,
) {
    let Some(parent_dir) = parent_file.parent() else {
        return;
    };
    if let Some(rel) = path_attr {
        excluded.push(normalize_path(&parent_dir.join(rel)));
        return;
    }
    let stem = parent_file.file_stem().and_then(|s| s.to_str());
    let base_dir = match stem {
        Some("lib" | "main" | "mod") => parent_dir.to_path_buf(),
        Some(other) => parent_dir.join(other),
        None => parent_dir.to_path_buf(),
    };
    excluded.push(normalize_path(&base_dir.join(format!("{mod_name}.rs"))));
    excluded.push(normalize_path(&base_dir.join(mod_name)));
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::check_i18n_summary;

    fn workspace(zh: &str, en: &str, source: &str) -> TempDir {
        locale_workspace("demo", zh, en, source)
    }

    fn locale_workspace(name: &str, zh: &str, en: &str, source: &str) -> TempDir {
        let dir = TempDir::new().expect("a temporary workspace");
        let crate_dir = dir.path().join("crates").join(name);
        fs::create_dir_all(crate_dir.join("locales")).expect("the locale directory");
        fs::create_dir_all(crate_dir.join("src")).expect("the source directory");
        fs::write(crate_dir.join("locales").join("zh-CN.ftl"), zh).expect("the zh locale");
        fs::write(crate_dir.join("locales").join("en-US.ftl"), en).expect("the en locale");
        fs::write(crate_dir.join("src").join("main.rs"), source).expect("the source file");
        dir
    }

    fn desktop_workspace(zh: &str, en: &str) -> TempDir {
        let dir = TempDir::new().expect("a temporary workspace");
        let locales = dir.path().join("desktop").join("locales");
        fs::create_dir_all(&locales).expect("the desktop locale directory");
        fs::write(locales.join("zh-CN.ftl"), zh).expect("the zh locale");
        fs::write(locales.join("en-US.ftl"), en).expect("the en locale");
        dir
    }

    const ZH: &str = "menu_scope = 搜索范围\nmenu_about = 关于\n";
    const EN: &str = "menu_scope = Search scope\nmenu_about = About\n";
    const ASKS_FOR_BOTH: &str = "fn main() { let _ = \"menu_scope\"; let _ = \"menu_about\"; }";

    #[test]
    fn typescript_regex_quotes_do_not_hide_labels_or_create_message_ids() {
        let source = r#"
            const match = /"menu_hidden"[/"]/.test(text);
            text.replace(/parent:(?:"[^"]*(?:"|$)|\S*)/i, " ");
            item("menu_open");
            const width = size / label('menu_size').length / 2;
        "#;
        let scan = super::scan_source(std::path::Path::new("menu.ts"), source);
        assert_eq!(scan.literals, [" ", "menu_open", "menu_size"]);
    }

    #[test]
    fn desktop_messages_count_only_in_shipping_sources() {
        let dir = desktop_workspace(ZH, EN);
        let desktop = dir.path().join("desktop");
        for (file, code) in [
            ("App.tsx", "label('menu_scope'); // label(\"menu_about\")"),
            (
                "src/view.ts",
                "const font = `${size}px`; label(\"menu_unknown\")",
            ),
            ("src/view.test.tsx", "label(\"menu_about\")"),
            ("tests/window.tsx", "label(\"menu_about\")"),
            (".nsh/generated.ts", "label(\"menu_about\")"),
        ] {
            let path = desktop.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, code).unwrap();
        }
        let errors = check_i18n_summary(dir.path()).unwrap_err();
        assert!(errors.contains("menu_unknown") && errors.contains("menu_about"));
        assert!(!errors.contains("menu_scope"));
        fs::write(desktop.join("src/view.ts"), "label(\"menu_scope\")").unwrap();
        let core = dir.path().join("crates/cairn-desktop/src");
        fs::create_dir_all(&core).unwrap();
        fs::write(
            core.join("rename.rs"),
            r#"fn key() -> &'static str { "menu_about" }"#,
        )
        .unwrap();
        check_i18n_summary(dir.path()).unwrap();
    }

    #[test]
    fn the_search_entry_reads_the_desktop_catalog() {
        let dir = desktop_workspace(ZH, EN);
        let entry = dir.path().join("crates/cairn-app/src");
        fs::create_dir_all(&entry).unwrap();
        fs::write(entry.join("main.rs"), ASKS_FOR_BOTH).unwrap();

        let report = check_i18n_summary(dir.path()).expect("the search entry is a catalog source");
        assert!(report.starts_with("1 catalog aligned"), "{report}");
    }

    #[test]
    fn setup_messages_belong_to_the_maintenance_entry_and_its_native_bindings() {
        let dir = locale_workspace("cairn-setup", ZH, EN, "");
        let desktop = dir.path().join("desktop");
        let native = desktop.join("ext/cairn-maintenance/src");
        fs::create_dir_all(&native).unwrap();
        fs::write(desktop.join("App.tsx"), "label('menu_about')").unwrap();
        fs::write(desktop.join("Setup.tsx"), "label('menu_scope')").unwrap();
        let errors = check_i18n_summary(dir.path()).unwrap_err();
        assert!(errors.contains("menu_about") && !errors.contains("menu_scope"));
        fs::write(native.join("lib.rs"), r#"const KEY: &str = "menu_about";"#).unwrap();
        check_i18n_summary(dir.path()).unwrap();
    }

    #[test]
    fn a_workspace_whose_code_and_locales_agree_passes() {
        let dir = workspace(ZH, EN, ASKS_FOR_BOTH);
        check_i18n_summary(dir.path()).expect("the workspace is aligned");
    }

    #[test]
    fn ellipses_are_limited_to_ongoing_status_text() {
        let dir = workspace(
            "menu_open = 打开…\nmenu_open_ascii = 打开...\nprogress_open = 打开…\nloading_placeholder = 搜索…\nstatus_copy_in_progress = 正在复制…\nstatus_copy_in_progress_ascii = 正在复制...\n",
            "menu_open = Open…\nmenu_open_ascii = Open...\nprogress_open = Open…\nloading_placeholder = Search…\nstatus_copy_in_progress = Copying…\nstatus_copy_in_progress_ascii = Copying...\n",
            "fn main() { let _ = \"menu_open\"; let _ = \"menu_open_ascii\"; let _ = \"progress_open\"; let _ = \"loading_placeholder\"; let _ = \"status_copy_in_progress\"; let _ = \"status_copy_in_progress_ascii\"; }",
        );
        let report = check_i18n_summary(dir.path()).expect_err("command ellipsis must be reported");
        for key in [
            "menu_open",
            "menu_open_ascii",
            "progress_open",
            "loading_placeholder",
            "status_copy_in_progress_ascii",
        ] {
            assert!(report.contains(key), "{key} must be reported: {report}");
        }
        assert!(
            !report.contains("message status_copy_in_progress uses"),
            "ongoing status may use a single ellipsis: {report}"
        );
    }

    #[test]
    fn a_message_id_the_code_asks_for_but_no_locale_defines_is_reported() {
        let dir = workspace(
            ZH,
            EN,
            "fn main() { let _ = \"menu_scope\"; let _ = \"menu_scope_typo\"; }",
        );
        let report = check_i18n_summary(dir.path()).expect_err("the unknown id must be reported");
        assert!(report.contains("menu_scope_typo"), "{report}");
    }

    #[test]
    fn a_message_id_a_locale_defines_but_no_code_asks_for_is_reported() {
        let dir = workspace(ZH, EN, "fn main() { let _ = \"menu_scope\"; }");
        let report = check_i18n_summary(dir.path()).expect_err("the unused id must be reported");
        assert!(report.contains("menu_about"), "{report}");
    }

    #[test]
    fn a_message_id_mentioned_only_in_a_comment_is_not_a_use() {
        let dir = workspace(
            ZH,
            EN,
            "// \"menu_about\" is mentioned here but never asked for\nfn main() { let _ = \"menu_scope\"; }",
        );
        let report = check_i18n_summary(dir.path()).expect_err("the unused id must be reported");
        assert!(report.contains("menu_about"), "{report}");
    }

    #[test]
    fn a_key_the_code_composes_at_runtime_counts_as_used() {
        let zh = "menu_scope = 搜索范围\nvolume_state_ready = 就绪\n";
        let en = "menu_scope = Search scope\nvolume_state_ready = Ready\n";
        let dir = workspace(
            zh,
            en,
            "fn main() { let key = format!(\"volume_state_{}\", \"ready\"); let _ = (key, \"menu_scope\"); }",
        );
        check_i18n_summary(dir.path()).expect("the composed key is used");
    }

    #[test]
    fn a_locale_pair_that_drifted_apart_is_reported() {
        let dir = workspace(ZH, "menu_scope = Search scope\n", ASKS_FOR_BOTH);
        let report = check_i18n_summary(dir.path()).expect_err("the drift must be reported");
        assert!(report.contains("menu_about"), "{report}");
    }

    #[test]
    fn a_snake_case_literal_outside_the_message_namespaces_is_left_alone() {
        let dir = workspace(
            ZH,
            EN,
            "fn main() { let _ = \"default_language\"; let _ = \"content_index_enabled\"; }",
        );
        let report =
            check_i18n_summary(dir.path()).expect_err("the unused ids must still be reported");
        assert!(report.contains("menu_about"), "{report}");
        assert!(!report.contains("default_language"), "{report}");
    }

    #[test]
    fn locales_dir_missing_zh_cn_is_reported_not_skipped() {
        let dir = TempDir::new().expect("tempdir");
        let crate_dir = dir.path().join("crates").join("demo");
        fs::create_dir_all(crate_dir.join("locales")).expect("locales");
        fs::create_dir_all(crate_dir.join("src")).expect("src");
        fs::write(crate_dir.join("locales/en-US.ftl"), EN).expect("en");
        fs::write(crate_dir.join("src/main.rs"), ASKS_FOR_BOTH).expect("src");

        let report = check_i18n_summary(dir.path()).expect_err("missing zh-CN.ftl must fail");
        assert!(report.contains("zh-CN.ftl"), "{report}");
    }

    #[test]
    fn cfg_test_and_external_test_modules_do_not_mask_orphan_keys() {
        let dir = workspace(
            ZH,
            EN,
            "fn main() { let _ = \"menu_scope\"; }\n#[cfg(test)]\nmod tests {\n    fn f() { let _ = \"menu_about\"; }\n}\n#[cfg(test)]\n#[path = \"extra_tests.rs\"]\nmod extra;\n",
        );
        fs::write(
            dir.path().join("crates/demo/src/extra_tests.rs"),
            "fn g() { let _ = \"menu_about\"; }\n",
        )
        .expect("extra_tests");

        let report =
            check_i18n_summary(dir.path()).expect_err("test-only usage must not keep orphan key");
        assert!(report.contains("menu_about"), "{report}");
    }

    #[test]
    fn raw_strings_nested_comments_and_escaped_char_literals_scan_accurately() {
        let dir = workspace(
            ZH,
            EN,
            "fn main() {\n    let _ = '\\'';\n    let _ = '\\u{27}';\n    /* outer /* inner \"menu_about\" */ */\n    let _ = r#\"\"menu_scope\"\"#;\n    let _ = r\"menu_scope\";\n    let _ = \"menu_about\";\n}\n",
        );
        check_i18n_summary(dir.path()).expect("raw string and nested comment lexing must succeed");
    }

    #[test]
    fn fluent_variable_placeholder_mismatch_is_reported() {
        let dir = workspace(
            "menu_scope = 范围 { $count } ({ $unit })\n",
            "menu_scope = Scope { $count }\n",
            "fn main() { let _ = \"menu_scope\"; }\n",
        );
        let report = check_i18n_summary(dir.path()).expect_err("placeholder mismatch must fail");
        assert!(report.contains("placeholder variables differ"), "{report}");
        assert!(report.contains("menu_scope"), "{report}");
    }
}

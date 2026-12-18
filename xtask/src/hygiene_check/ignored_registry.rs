// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Ignored-test registry parity: source attributes, the registration table, and CI filters.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::gate_common::normalize_rel;

use super::ci_scan::{CI_WORKFLOW_DOC, MAINTAIN_SCRIPT_DOC};

pub(super) const TESTING_DOC: &str = "docs/engineering/testing.md";
pub(super) const IGNORED_SECTION_HEADER: &str = "## 被忽略的测试";

pub(crate) fn check_sources(
    workspace: &Path,
    rust_files: &[PathBuf],
    inventory: &crate::gate_common::WorkspaceInventory,
    violations: &mut Vec<String>,
) -> Result<usize, String> {
    let per_file = crate::gate_common::parallel_try_map(rust_files, |file| {
        let text = inventory.text(file)?;
        let rel = normalize_rel(workspace, file);
        let crate_name = crate_name_for(&rel);
        let scanned = super::source_scan::scan_rust_source(&text);
        let mut file_violations = Vec::new();
        let mut found_ignored = Vec::new();

        for (idx, (line_no, code)) in scanned.code_lines.iter().enumerate() {
            let trimmed = code.trim();
            if let Some(forbidden_lint) = super::unsuppressible_clippy_lints()
                .find(|lint| trimmed.contains(&format!("clippy::{lint}")))
            {
                file_violations.push(format!(
                    "{rel}:{line_no}: forbidden clippy suppression `{trimmed}` (`clippy::{forbidden_lint}`)"
                ));
            }
            if trimmed.contains(concat!("core::prelude::", "rust_"))
                || trimmed.contains(concat!("std::prelude::", "rust_"))
            {
                file_violations.push(format!(
                    "{rel}:{line_no}: forbidden edition-tied prelude import `{trimmed}`"
                ));
            }
            if !(trimmed.starts_with("#[") && trimmed.contains("ignore")) {
                continue;
            }
            let raw_line = text.lines().nth(line_no.saturating_sub(1)).unwrap_or("");
            if !has_ignore_reason(raw_line) {
                file_violations.push(format!(
                    "{rel}:{line_no}: #[ignore] must include a non-empty reason (e.g. #[ignore = \"...\"])"
                ));
            }
            match find_next_fn_name(&scanned.code_lines[idx + 1..]) {
                Some(fn_name) => {
                    let inline_modules = inline_module_prefix(&scanned.code_lines, idx);
                    let fn_path = if inline_modules.is_empty() {
                        fn_name
                    } else {
                        format!("{inline_modules}::{fn_name}")
                    };
                    let qualified = qualified_test_name(&rel, &fn_path);
                    found_ignored.push((*line_no, crate_name.clone(), qualified));
                }
                None => {
                    file_violations.push(format!(
                        "{rel}:{line_no}: #[ignore] attribute has no following `fn`"
                    ));
                }
            }
        }
        let found_includes = super::source_scan::include_paths_in(&text);

        Ok((rel, file_violations, found_ignored, found_includes))
    })?;

    let mut actual: BTreeSet<(String, String)> = BTreeSet::new();
    let mut actual_includes: BTreeSet<(String, String)> = BTreeSet::new();
    for (rel, file_violations, found_ignored, found_includes) in per_file {
        for path in &found_includes {
            actual_includes.insert((rel.clone(), path.clone()));
        }
        violations.extend(file_violations);
        for (line_no, crate_name, qualified) in found_ignored {
            if !actual.insert((crate_name.clone(), qualified.clone())) {
                violations.push(format!(
                    "{rel}:{line_no}: duplicate #[ignore] test `{crate_name}` `{qualified}`"
                ));
            }
        }
    }

    let testing_path = workspace.join(TESTING_DOC);
    if testing_path.is_file() {
        let testing_doc = fs::read_to_string(&testing_path)
            .map_err(|err| format!("{}: {err}", testing_path.display()))?;
        let registered = parse_ignored_table(&testing_doc, violations)?;
        for (crate_name, fn_name) in actual.difference(&registered) {
            violations.push(format!(
                "{TESTING_DOC}: unregistered #[ignore] test `{crate_name}` `{fn_name}`"
            ));
        }
        for (crate_name, fn_name) in registered.difference(&actual) {
            violations.push(format!(
                "{TESTING_DOC}: stale ignored-test entry `{crate_name}` `{fn_name}` (no matching #[ignore] test found)"
            ));
        }
    } else {
        violations.push(format!("{TESTING_DOC} is missing"));
    }
    if workspace.join("crates/cairn-shared").is_dir() {
        violations.extend(super::source_scan::include_inventory_violations(
            &actual_includes,
        ));
    }

    violations.extend(super::ci_scan::publish_guard_violations(workspace)?);
    check_ci_ignored_test_filters(workspace, &actual, violations)?;

    Ok(actual.len())
}

pub(crate) fn check_ci_ignored_test_filters(
    workspace: &Path,
    actual: &BTreeSet<(String, String)>,
    violations: &mut Vec<String>,
) -> Result<(), String> {
    let ci_path = workspace.join(CI_WORKFLOW_DOC);
    let maintain_path = workspace.join(MAINTAIN_SCRIPT_DOC);
    if !ci_path.is_file() {
        violations.push(format!("{CI_WORKFLOW_DOC} is missing"));
        if !maintain_path.is_file() {
            violations.push(format!("{MAINTAIN_SCRIPT_DOC} is missing"));
        }
        return Ok(());
    }
    let ci_text =
        fs::read_to_string(&ci_path).map_err(|err| format!("{}: {err}", ci_path.display()))?;
    let valid_filters: BTreeSet<&str> = actual
        .iter()
        .map(|(_, name)| runtime_test_name(name))
        .collect();
    for (line_no, filter) in extract_ci_ignored_test_filters(&ci_text) {
        if filter.is_empty() {
            violations.push(format!(
                "{CI_WORKFLOW_DOC}:{line_no}: unrecognized CI ignored-test filter"
            ));
        } else if !valid_filters.contains(filter.as_str()) {
            violations.push(format!(
                "{CI_WORKFLOW_DOC}:{line_no}: stale CI ignored-test filter `{filter}` (no matching #[ignore] test found)"
            ));
        }
    }
    let leaf_names: BTreeSet<&str> = actual
        .iter()
        .map(|(_, name)| name.rsplit("::").next().unwrap_or(name))
        .collect();
    for (line_no, filter) in super::ci_scan::ci_substring_filters(&ci_text) {
        let identifier = !filter.is_empty()
            && filter
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '.' | '-'));
        if filter.is_empty() || filter.starts_with('$') {
            violations.push(format!(
                "{CI_WORKFLOW_DOC}:{line_no}: unrecognized CI substring test filter"
            ));
        } else if identifier
            && !leaf_names.contains(filter.as_str())
            && !actual.iter().any(|(_, n)| n.contains(filter.as_str()))
        {
            violations.push(format!(
                "{CI_WORKFLOW_DOC}:{line_no}: stale CI substring test filter `{filter}` (no matching #[ignore] test found)"
            ));
        } else if !identifier {
            violations.push(format!(
                "{CI_WORKFLOW_DOC}:{line_no}: unrecognized CI substring test filter"
            ));
        }
    }
    if maintain_path.is_file() {
        let workflows_dir = workspace.join(".github/workflows");
        let mut workflows = Vec::new();
        if workflows_dir.is_dir() {
            let mut entries = fs::read_dir(&workflows_dir)
                .map_err(|err| format!("{}: {err}", workflows_dir.display()))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|err| format!("{}: {err}", workflows_dir.display()))?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                let path = entry.path();
                let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
                    continue;
                };
                if ext != "yml" && ext != "yaml" {
                    continue;
                }
                let text = fs::read_to_string(&path)
                    .map_err(|err| format!("{}: {err}", path.display()))?;
                if !text.contains("shared-key:") {
                    continue;
                }
                let rel = path
                    .strip_prefix(workspace)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                workflows.push((rel, text));
            }
        }
        if !workspace.join(super::ci_scan::FORGE_WORKFLOW_DOC).is_file() {
            violations.push(format!("{} is missing", super::ci_scan::FORGE_WORKFLOW_DOC));
        }
        let workflow_refs = workflows
            .iter()
            .map(|(doc, text)| (doc.as_str(), text.as_str()))
            .collect::<Vec<_>>();
        violations.extend(super::ci_scan::keep_alive_slot_violations(
            &workflow_refs,
            &fs::read_to_string(&maintain_path)
                .map_err(|err| format!("{}: {err}", maintain_path.display()))?,
        ));
    } else {
        violations.push(format!("{MAINTAIN_SCRIPT_DOC} is missing"));
    }
    let workflows_dir = workspace.join(".github/workflows");
    violations.extend(super::ci_scan::workflow_sparse_violations(&workflows_dir)?);
    Ok(())
}

pub(crate) fn runtime_test_name(qualified: &str) -> &str {
    if let Some(rest) = qualified.strip_prefix("tests::")
        && let Some((_, inner)) = rest.split_once("::")
    {
        return inner;
    }
    qualified
}

pub(crate) fn extract_ci_ignored_test_filters(ci_yml: &str) -> Vec<(usize, String)> {
    fn clean(tok: &str) -> String {
        tok.trim_matches(['\'', '"', ',', ';', '(', ')', '{', '}'])
            .to_string()
    }
    fn is_statement_separator(tok: &str) -> bool {
        matches!(tok, ";" | "|" | "}" | "&&" | "||")
    }
    fn is_ps_switch_param(lower: &str) -> bool {
        matches!(lower, "-verbose" | "-debug" | "-whatif" | "-confirm")
    }
    fn is_ps_value_param(lower: &str) -> bool {
        matches!(
            lower,
            "-exe"
                | "-erroraction"
                | "-warningaction"
                | "-informationaction"
                | "-errorvariable"
                | "-warningvariable"
                | "-informationvariable"
                | "-outvariable"
                | "-outbuffer"
                | "-pipelinevariable"
        )
    }
    fn is_libtest_value_option(tok: &str) -> bool {
        matches!(
            tok,
            "--test-threads" | "--format" | "--logfile" | "--skip" | "--color" | "-Z"
        )
    }
    fn push_filter(filters: &mut Vec<(usize, String)>, line_no: usize, value: Option<String>) {
        match value {
            Some(f) if !f.is_empty() && !f.contains('$') => filters.push((line_no, f)),
            _ => filters.push((line_no, String::new())),
        }
    }
    let mut filters = Vec::new();
    for (line_idx, raw) in ci_yml.lines().enumerate() {
        let trimmed = super::ci_scan::strip_ci_comment(raw).trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let line_no = line_idx + 1;
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        if let Some(invoke_idx) = tokens
            .iter()
            .position(|tok| clean(tok).eq_ignore_ascii_case("invoke-ignoredtest"))
        {
            if invoke_idx > 0 && clean(tokens[invoke_idx - 1]).eq_ignore_ascii_case("function") {
                continue;
            }
            let args = &tokens[invoke_idx + 1..];
            let mut named_value = false;
            let mut filter: Option<String> = None;
            let mut malformed = false;
            let mut positionals: Vec<String> = Vec::new();
            for (idx, raw_tok) in args.iter().enumerate() {
                if is_statement_separator(raw_tok) {
                    break;
                }
                let ends_stmt = raw_tok.ends_with([';', '}']);
                let cleaned = clean(raw_tok);
                if cleaned.is_empty() || cleaned == "2>&1" || cleaned == "1>&2" {
                    if ends_stmt {
                        break;
                    }
                    continue;
                }
                if named_value {
                    named_value = false;
                    if ends_stmt {
                        break;
                    }
                    continue;
                }
                let lower = cleaned.to_ascii_lowercase();
                if lower == "-filter" {
                    if filter.is_some() {
                        malformed = true;
                    }
                    match args.get(idx + 1) {
                        Some(value) if !is_statement_separator(value) => {
                            filter = Some(clean(value));
                            named_value = true;
                        }
                        _ => malformed = true,
                    }
                } else if let Some(colon_val) = lower
                    .strip_prefix("-filter:")
                    .map(|_| &cleaned["-filter:".len()..])
                {
                    if filter.is_some() {
                        malformed = true;
                    }
                    filter = Some(clean(colon_val));
                } else if lower.starts_with('-') && lower.len() > 1 {
                    if !lower.contains(':') && !is_ps_switch_param(&lower) {
                        if is_ps_value_param(&lower) {
                            if args
                                .get(idx + 1)
                                .is_some_and(|v| !is_statement_separator(v))
                            {
                                named_value = true;
                            } else {
                                malformed = true;
                            }
                        } else {
                            malformed = true;
                        }
                    }
                } else {
                    positionals.push(cleaned);
                }
                if ends_stmt {
                    break;
                }
            }
            let chosen = if malformed {
                None
            } else if let Some(f) = filter {
                if positionals.len() <= 1 {
                    Some(f)
                } else {
                    None
                }
            } else if positionals.len() == 2 {
                positionals.into_iter().nth(1)
            } else {
                None
            };
            push_filter(&mut filters, line_no, chosen);
            continue;
        }
        if trimmed.contains("--ignored") {
            if tokens
                .iter()
                .any(|tok| tok.trim_matches(['@', '(', ')', ',', '\'', '"']) == "$Filter")
            {
                continue;
            }
            let exe_idx = tokens
                .iter()
                .position(|tok| clean(tok) == "&")
                .map(|amp| amp + 1)
                .filter(|idx| *idx < tokens.len())
                .or_else(|| tokens.iter().position(|tok| clean(tok).ends_with(".exe")));
            let Some(exe_idx) = exe_idx else {
                filters.push((line_no, String::new()));
                continue;
            };
            let mut positionals: Vec<String> = Vec::new();
            let mut skip_value = false;
            for raw_tok in &tokens[exe_idx + 1..] {
                if is_statement_separator(raw_tok) {
                    break;
                }
                let ends_stmt = raw_tok.ends_with([';', '}']);
                let cleaned = clean(raw_tok);
                if skip_value {
                    skip_value = false;
                    if ends_stmt {
                        break;
                    }
                    continue;
                }
                if matches!(cleaned.as_str(), ">" | ">>" | "2>" | "1>") {
                    skip_value = true;
                    continue;
                }
                if cleaned.is_empty() || cleaned == "2>&1" || cleaned == "1>&2" {
                    if ends_stmt {
                        break;
                    }
                    continue;
                }
                if is_libtest_value_option(&cleaned) {
                    skip_value = true;
                    continue;
                }
                if cleaned.starts_with('-') {
                    if ends_stmt {
                        break;
                    }
                    continue;
                }
                positionals.push(cleaned);
                if ends_stmt {
                    break;
                }
            }
            if positionals.is_empty() || positionals.iter().any(|f| f.contains('$')) {
                filters.push((line_no, String::new()));
            } else {
                filters.extend(positionals.into_iter().map(|f| (line_no, f)));
            }
        }
    }
    filters
}

pub(crate) fn find_next_fn_name(lines: &[(usize, String)]) -> Option<String> {
    for (_, raw) in lines {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("#[") {
            continue;
        }
        if let Some(after_fn) = find_fn_keyword(line) {
            let ident: String = after_fn
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                .collect();
            if !ident.is_empty() {
                return Some(ident);
            }
        }
    }
    None
}

pub(crate) fn find_fn_keyword(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    for (idx, _) in line.match_indices("fn") {
        let prev_ok = idx == 0 || bytes[idx - 1].is_ascii_whitespace();
        let after = idx + 2;
        let next_ok = bytes.get(after).is_some_and(u8::is_ascii_whitespace);
        if prev_ok && next_ok {
            return Some(line[after..].trim_start());
        }
    }
    None
}

pub(crate) fn parse_ignored_table(
    doc: &str,
    violations: &mut Vec<String>,
) -> Result<BTreeSet<(String, String)>, String> {
    let mut entries = BTreeSet::new();
    let mut in_section = false;
    let mut saw_table = false;

    for (line_idx, raw) in doc.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed == IGNORED_SECTION_HEADER {
            in_section = true;
            continue;
        }
        if !in_section {
            continue;
        }
        if trimmed.starts_with("## ") {
            break;
        }
        if !trimmed.starts_with('|') {
            continue;
        }
        saw_table = true;
        let cells: Vec<&str> = trimmed
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cells.len() < 3 {
            continue;
        }
        if cells[0] == "测试" || cells[0].chars().all(|ch| ch == '-' || ch == ':') {
            continue;
        }
        let ticks = super::backtick_tokens(cells[0]);
        if ticks.len() < 2 {
            violations.push(format!(
                "{TESTING_DOC}:{}: ignored-test row column 1 must contain `<crate> <fn_name>` in backticks",
                line_idx + 1
            ));
            continue;
        }
        if cells[1].is_empty() || cells[2].is_empty() {
            violations.push(format!(
                "{TESTING_DOC}:{}: ignored-test row `{}` `{}` must document both reason and run prerequisites",
                line_idx + 1,
                ticks[0],
                ticks[1]
            ));
        }
        let key = (ticks[0].to_string(), ticks[1].to_string());
        if !entries.insert(key.clone()) {
            violations.push(format!(
                "{TESTING_DOC}:{}: duplicate ignored-test entry `{}` `{}`",
                line_idx + 1,
                key.0,
                key.1
            ));
        }
    }

    if !in_section || !saw_table {
        violations.push(format!(
            "{TESTING_DOC}: missing section `{IGNORED_SECTION_HEADER}` with registration table"
        ));
    }

    Ok(entries)
}

pub(crate) fn inline_module_prefix(lines: &[(usize, String)], end: usize) -> String {
    let mut depth = 0i32;
    let mut modules: Vec<(String, i32)> = Vec::new();
    for (_, line) in &lines[..end] {
        let trimmed = line.trim();
        if let Some(name) = inline_module_name(trimmed) {
            modules.push((name, depth));
        }
        depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;
        while modules
            .last()
            .is_some_and(|(_, module_depth)| depth <= *module_depth)
        {
            modules.pop();
        }
    }
    modules
        .into_iter()
        .map(|(name, _)| name)
        .collect::<Vec<_>>()
        .join("::")
}

pub(crate) fn inline_module_name(line: &str) -> Option<String> {
    let rest = if let Some(rest) = line.strip_prefix("pub(") {
        let close = rest.find(')')?;
        rest[close + 1..].trim_start()
    } else {
        ["pub "]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
            .unwrap_or(line)
    };
    let rest = rest.strip_prefix("mod ")?;
    if !rest.contains('{') {
        return None;
    }
    let name: String = rest
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
        .collect();
    (!name.is_empty()).then_some(name)
}

pub(crate) fn qualified_test_name(rel_path: &str, fn_name: &str) -> String {
    let rest = rel_path
        .strip_prefix("crates/")
        .and_then(|tail| tail.split_once('/').map(|(_, tail)| tail))
        .or_else(|| rel_path.split_once('/').map(|(_, tail)| tail))
        .unwrap_or(rel_path);
    if matches!(rest, "src/lib.rs" | "src/main.rs") {
        return fn_name.to_string();
    }
    let without_src = rest.strip_prefix("src/").unwrap_or(rest);
    let stem = without_src.strip_suffix(".rs").unwrap_or(without_src);
    let module_path = stem.strip_suffix("/mod").unwrap_or(stem).replace('/', "::");
    if module_path.is_empty() {
        fn_name.to_string()
    } else {
        format!("{module_path}::{fn_name}")
    }
}

fn crate_name_for(rel_path: &str) -> String {
    let mut parts = rel_path.split('/');
    match (parts.next(), parts.next()) {
        (Some("crates"), Some(crate_dir)) => crate_dir.to_string(),
        (Some(first), _) => first.to_string(),
        _ => String::new(),
    }
}

pub(crate) fn has_ignore_reason(attr_line: &str) -> bool {
    let Some(pos) = attr_line.find("ignore") else {
        return false;
    };
    let rest = &attr_line[pos + "ignore".len()..];
    let Some((_, rhs)) = rest.split_once('=') else {
        return false;
    };
    let value = rhs
        .trim()
        .trim_end_matches([')', ']'])
        .trim()
        .trim_matches('"')
        .trim();
    !value.is_empty()
}

#[cfg(test)]
mod extract_tests {
    use super::extract_ci_ignored_test_filters;

    fn filters(text: &str) -> Vec<(usize, String)> {
        extract_ci_ignored_test_filters(text)
    }

    #[test]
    fn invoke_named_and_positional_and_direct_shapes_are_parsed() {
        let text = concat!(
            "function Invoke-IgnoredTest {\n",
            "  $testArgs = @($Filter, '--ignored', '--nocapture', '--exact')\n",
            "}\n",
            "Invoke-IgnoredTest -Exe $demoLib -Filter 'sub::hardware_round_trip'\n",
            "Invoke-IgnoredTest $seamBin 'seam_round_trip'\n",
            "$output = & package-test.exe sub::hardware_round_trip --ignored --nocapture --exact 2>&1\n",
            "& pkg.exe --ignored other_test --exact\n",
        );
        assert_eq!(
            filters(text),
            vec![
                (4, "sub::hardware_round_trip".to_string()),
                (5, "seam_round_trip".to_string()),
                (6, "sub::hardware_round_trip".to_string()),
                (7, "other_test".to_string()),
            ]
        );
    }

    #[test]
    fn unrecognized_shapes_fail_closed_with_an_empty_filter() {
        for text in [
            "Invoke-IgnoredTest -Exe $demoLib\n",
            "Invoke-IgnoredTest -Exe $demoLib -Filter $dynamic\n",
            "Invoke-IgnoredTest -Exe $demoLib -Filter 'a_test' 'b_test' 'c_test'\n",
            "& pkg.exe --ignored --exact\n",
            "& pkg.exe $dynamic --ignored --exact\n",
        ] {
            assert_eq!(filters(text), vec![(1, String::new())], "{text}");
        }
    }

    #[test]
    fn non_leading_invoke_switches_case_insensitive_filter_and_valued_libtest_opts_parse() {
        let text = concat!(
            "if ($run) { Invoke-IgnoredTest -Verbose -Exe $bin -filter 'sub::a_test' }\n",
            "& Invoke-IgnoredTest -Exe:$bin -Filter:'sub::b_test'\n",
            "& pkg.exe --ignored --test-threads 1 --format json sub::c_test --exact\n",
        );
        assert_eq!(
            filters(text),
            vec![
                (1, "sub::a_test".to_string()),
                (2, "sub::b_test".to_string()),
                (3, "sub::c_test".to_string()),
            ]
        );
    }
}

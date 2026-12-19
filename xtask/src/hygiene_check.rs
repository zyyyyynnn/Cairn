// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Repository hygiene gate: enforces workspace lint inheritance, formatting settings,
//! `#[ignore]` registry parity with `docs/engineering/testing.md`, and UI/product copy symbol
//! restrictions across `.ftl` and product specifications.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::Path;

mod ci_scan;
mod ignored_registry;
#[cfg(test)]
use ci_scan::{
    CI_WORKFLOW_DOC, FORGE_WORKFLOW_DOC, cache_action_pairing_violations, ci_substring_filters,
    keep_alive_slot_violations,
};
#[cfg(test)]
use ignored_registry::TESTING_DOC;
mod source_scan;

pub(crate) use source_scan::{
    ScannedSource, collect_source_files, is_ident_char, match_quoted_string_prefix,
    match_raw_string_start, scan_quoted_string, scan_raw_string, scan_rust_source,
    try_skip_char_literal, try_skip_comment,
};

use crate::gate_common::normalize_rel;

const MUTANTS_SLOT: &str = "windows-mutants";

const FORBID_UNSAFE_ENTRYPOINTS: &[&str] = &[
    "crates/cairn-core/src/lib.rs",
    "crates/cairn-protocol/src/lib.rs",
    "crates/cairn-content/src/lib.rs",
    "crates/cairn-client/src/lib.rs",
    "crates/cairn-app/src/main.rs",
    "crates/cairn-desktop/src/index_settings.rs",
    "crates/cairn-desktop/src/index_watch.rs",
    "crates/cairn-desktop/src/rename.rs",
    "crates/cairn-desktop/src/results.rs",
    "crates/cairn-desktop/src/volume_alerts.rs",
    "crates/cairn-cli/src/main.rs",
    "crates/cairn-worker/src/main.rs",
    "crates/cairn-worker/src/detector.rs",
    "crates/cairn-worker/src/extractor.rs",
    "crates/cairn-worker/src/property_extract.rs",
    "crates/cairn-worker/src/runner.rs",
    "crates/cairn-service/src/main.rs",
    "crates/cairn-service/src/service_log.rs",
    "crates/cairn-setup-bin/src/bin/cairn-setup.rs",
    "crates/cairn-setup-bin/src/bin/cairn-uninstall.rs",
    "crates/cairn-install-guard/src/main.rs",
    "desktop/ext/cairn-native/src/lib.rs",
    "desktop/ext/cairn-maintenance/src/lib.rs",
    "xtask/src/lib.rs",
    "xtask/src/main.rs",
];

#[cfg(test)]
pub(crate) fn check_hygiene_summary(workspace: &Path) -> Result<String, String> {
    let inventory = crate::gate_common::WorkspaceInventory::collect(workspace)?;
    check_hygiene_with_inventory(workspace, &inventory)
}

pub(crate) fn check_hygiene_with_inventory(
    workspace: &Path,
    inventory: &crate::gate_common::WorkspaceInventory,
) -> Result<String, String> {
    let mut violations = Vec::new();

    let rust_files = inventory.rust_files().to_vec();
    let member_count = check_workspace_lints(workspace, &mut violations)?;
    let ignored_count =
        ignored_registry::check_sources(workspace, &rust_files, inventory, &mut violations)?;
    let copy_count = check_copy_symbols(workspace, &mut violations)?;

    if !violations.is_empty() {
        return Err(format!(
            "{} hygiene violation(s):\n  {}",
            violations.len(),
            violations.join("\n  ")
        ));
    }

    Ok(format!(
        "{member_count} crates, {ignored_count} ignored tests, {} Rust & {copy_count} copy/spec files clean",
        xtask::output::format_count(rust_files.len())
    ))
}

const WORKSPACE_EDITION: &str = "2024";
const WORKSPACE_RESOLVER: &str = "3";

const REQUIRED_RUST_LINTS: &[(&str, &str)] = &[
    ("unsafe_op_in_unsafe_fn", "deny"),
    ("elided_lifetimes_in_paths", "warn"),
];
const REQUIRED_RUSTDOC_LINTS: &[(&str, &str)] = &[
    ("broken_intra_doc_links", "deny"),
    ("private_intra_doc_links", "deny"),
];
const REQUIRED_CLIPPY_LINTS: &[(&str, &str)] = &[
    ("allow_attributes", "deny"),
    ("allow_attributes_without_reason", "deny"),
    ("undocumented_unsafe_blocks", "deny"),
    ("missing_safety_doc", "deny"),
    ("await_holding_lock", "deny"),
    ("too_many_arguments", "deny"),
    ("large_enum_variant", "deny"),
    ("dbg_macro", "deny"),
    ("todo", "deny"),
    ("unimplemented", "deny"),
    ("uninlined_format_args", "warn"),
    ("redundant_closure_for_method_calls", "warn"),
    ("unnested_or_patterns", "warn"),
    ("manual_let_else", "warn"),
];
fn unsuppressible_clippy_lints() -> impl Iterator<Item = &'static str> {
    REQUIRED_CLIPPY_LINTS
        .iter()
        .filter(|(lint, level)| *level == "deny" && *lint != "allow_attributes")
        .map(|(lint, _level)| *lint)
}

fn check_workspace_lints(workspace: &Path, violations: &mut Vec<String>) -> Result<usize, String> {
    let root_toml = read_rel(workspace, Path::new("Cargo.toml"))?;
    let root_doc = match root_toml.parse::<toml::Table>() {
        Ok(table) => Some(table),
        Err(err) => {
            violations.push(format!("Cargo.toml: invalid TOML: {err}"));
            None
        }
    };

    let workspace_table = root_doc
        .as_ref()
        .and_then(|doc| doc.get("workspace"))
        .and_then(toml::Value::as_table);

    let root_resolver = workspace_table
        .and_then(|ws| ws.get("resolver"))
        .and_then(toml::Value::as_str);

    match root_resolver {
        Some(resolver) if resolver == WORKSPACE_RESOLVER => {}
        Some(resolver) => violations.push(format!(
            "Cargo.toml: [workspace].resolver is `{resolver}`, expected `{WORKSPACE_RESOLVER}`"
        )),
        None => {
            violations.push("Cargo.toml: missing string `[workspace].resolver`".to_string());
        }
    }

    let root_edition = workspace_table
        .and_then(|ws| ws.get("package"))
        .and_then(toml::Value::as_table)
        .and_then(|pkg| pkg.get("edition"))
        .and_then(toml::Value::as_str);

    match root_edition {
        Some(edition) if edition == WORKSPACE_EDITION => {}
        Some(edition) => violations.push(format!(
            "Cargo.toml: [workspace.package].edition is `{edition}`, expected `{WORKSPACE_EDITION}`"
        )),
        None => {
            violations.push("Cargo.toml: missing string `[workspace.package].edition`".to_string());
        }
    }

    let lints_table = workspace_table
        .and_then(|ws| ws.get("lints"))
        .and_then(toml::Value::as_table);
    for (section, required) in [
        ("rust", REQUIRED_RUST_LINTS),
        ("rustdoc", REQUIRED_RUSTDOC_LINTS),
        ("clippy", REQUIRED_CLIPPY_LINTS),
    ] {
        let Some(section_table) = lints_table
            .and_then(|lints| lints.get(section))
            .and_then(toml::Value::as_table)
        else {
            violations.push(format!(
                "Cargo.toml: missing `[workspace.lints.{section}]` table"
            ));
            continue;
        };
        for &(key, expected_level) in required {
            let level = Some(section_table)
                .and_then(|t| t.get(key))
                .and_then(|v| v.as_str().or_else(|| v.as_table()?.get("level")?.as_str()));
            match level {
                Some(level) if level == expected_level => {}
                Some(level) => violations.push(format!(
                    "Cargo.toml: [workspace.lints.{section}].{key} is `{level}`, expected `{expected_level}`"
                )),
                None => violations.push(format!(
                    "Cargo.toml: missing `[workspace.lints.{section}].{key} = \"{expected_level}\"`"
                )),
            }
        }
    }

    for entry_rel in FORBID_UNSAFE_ENTRYPOINTS {
        let path = workspace.join(entry_rel);
        if !path.is_file() {
            violations.push(format!(
                "{entry_rel}: required safe-by-contract entrypoint is missing"
            ));
            continue;
        }
        let text = fs::read_to_string(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        let scanned = scan_rust_source(&text);
        if !scanned
            .code_lines
            .iter()
            .any(|(_, line)| line.contains("#![forbid(unsafe_code)]"))
        {
            violations.push(format!(
                "{entry_rel}: safe-by-contract entrypoint must declare `#![forbid(unsafe_code)]`"
            ));
        }
    }

    let expected_edition = root_edition.unwrap_or(WORKSPACE_EDITION);
    let rustfmt_path = workspace.join("rustfmt.toml");
    if !rustfmt_path.is_file() {
        violations.push("rustfmt.toml is missing at workspace root".to_string());
    } else {
        let rustfmt = fs::read_to_string(&rustfmt_path)
            .map_err(|err| format!("{}: {err}", rustfmt_path.display()))?;
        match rustfmt.parse::<toml::Table>() {
            Ok(table) => {
                match table.get("edition").and_then(toml::Value::as_str) {
                    Some(edition) if edition == expected_edition => {}
                    Some(edition) => violations.push(format!(
                        "rustfmt.toml: `edition = \"{edition}\"` does not match `[workspace.package].edition` (`{expected_edition}`)"
                    )),
                    None => violations.push(format!(
                        "rustfmt.toml: missing `edition = \"{expected_edition}\"`"
                    )),
                }
            }
            Err(err) => {
                violations.push(format!("rustfmt.toml: invalid TOML: {err}"));
            }
        }
    }

    let mut manifests = xtask::versioning::workspace_members(workspace)?;
    manifests.sort();

    let workspace_dep_packages = extract_workspace_dep_packages(workspace_table);

    for manifest in &manifests {
        let content =
            fs::read_to_string(manifest).map_err(|err| format!("{}: {err}", manifest.display()))?;
        let rel = normalize_rel(workspace, manifest);
        let parsed = match content.parse::<toml::Table>() {
            Ok(table) => table,
            Err(err) => {
                violations.push(format!("{rel}: invalid TOML: {err}"));
                continue;
            }
        };
        if !inherits_workspace_key(&parsed, &["package", "edition"]) {
            violations.push(format!(
                "{rel}: missing `[package] edition.workspace = true`"
            ));
        }
        if !inherits_workspace_key(&parsed, &["lints"]) {
            violations.push(format!("{rel}: missing `[lints] workspace = true`"));
        }
        if ISOLATED_SERVICE_CONTENT_MANIFESTS.contains(&rel.as_str()) {
            check_isolated_manifest_deps(&rel, &parsed, &workspace_dep_packages, violations);
        }
    }

    check_isolated_lockfile_deps(workspace, violations)?;

    Ok(manifests.len())
}

const ISOLATED_SERVICE_CONTENT_MANIFESTS: &[&str] = &[
    "crates/cairn-service/Cargo.toml",
    "crates/cairn-content/Cargo.toml",
];

const ISOLATED_LOCKFILE_ROOTS: &[&str] = &["cairn-service", "cairn-content"];

const FORBIDDEN_PARSER_AND_WORKER_DEPS: &[&str] = &[
    "cairn-worker",
    "lopdf",
    "zip",
    "quick-xml",
    "chardetng",
    "encoding_rs",
];

fn normalize_crate_name(name: &str) -> String {
    name.replace('_', "-").to_ascii_lowercase()
}

fn is_forbidden_isolated_crate(normalized: &str) -> bool {
    FORBIDDEN_PARSER_AND_WORKER_DEPS
        .iter()
        .any(|forbidden| normalize_crate_name(forbidden) == normalized)
}

fn extract_workspace_dep_packages(
    workspace_table: Option<&toml::Table>,
) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Some(deps) = workspace_table
        .and_then(|ws| ws.get("dependencies"))
        .and_then(toml::Value::as_table)
    else {
        return map;
    };
    for (alias, spec) in deps {
        let pkg = spec
            .as_table()
            .and_then(|t| t.get("package"))
            .and_then(toml::Value::as_str)
            .unwrap_or(alias.as_str());
        map.insert(normalize_crate_name(alias), normalize_crate_name(pkg));
    }
    map
}

fn check_isolated_manifest_deps(
    rel: &str,
    parsed: &toml::Table,
    workspace_dep_packages: &BTreeMap<String, String>,
    violations: &mut Vec<String>,
) {
    let mut check_dep_table = |section: &str, table: &toml::Table| {
        for (alias, spec) in table {
            let explicit_pkg = spec
                .as_table()
                .and_then(|t| t.get("package"))
                .and_then(toml::Value::as_str);
            let actual_pkg = if let Some(pkg) = explicit_pkg {
                normalize_crate_name(pkg)
            } else if spec
                .as_table()
                .and_then(|t| t.get("workspace"))
                .and_then(toml::Value::as_bool)
                == Some(true)
            {
                let key = normalize_crate_name(alias);
                workspace_dep_packages.get(&key).cloned().unwrap_or(key)
            } else {
                normalize_crate_name(alias)
            };
            if is_forbidden_isolated_crate(&actual_pkg) {
                violations.push(format!(
                    "{rel}: forbidden isolated dependency `{actual_pkg}` in [{section}]"
                ));
            }
        }
    };

    for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(deps) = parsed.get(section).and_then(toml::Value::as_table) {
            check_dep_table(section, deps);
        }
    }
    if let Some(targets) = parsed.get("target").and_then(toml::Value::as_table) {
        for (cfg, target_val) in targets {
            let Some(target_table) = target_val.as_table() else {
                continue;
            };
            for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
                if let Some(deps) = target_table.get(section).and_then(toml::Value::as_table) {
                    check_dep_table(&format!("target.{cfg}.{section}"), deps);
                }
            }
        }
    }
}

fn check_isolated_lockfile_deps(
    workspace: &Path,
    violations: &mut Vec<String>,
) -> Result<(), String> {
    let lock_path = workspace.join("Cargo.lock");
    if !lock_path.is_file() {
        return Ok(());
    }
    let content =
        fs::read_to_string(&lock_path).map_err(|err| format!("{}: {err}", lock_path.display()))?;
    let parsed = match content.parse::<toml::Table>() {
        Ok(table) => table,
        Err(err) => {
            violations.push(format!("Cargo.lock: invalid TOML: {err}"));
            return Ok(());
        }
    };
    let Some(packages) = parsed.get("package").and_then(toml::Value::as_array) else {
        return Ok(());
    };

    let mut deps_by_pkg: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for package in packages {
        let Some(pkg_table) = package.as_table() else {
            continue;
        };
        let Some(name) = pkg_table.get("name").and_then(toml::Value::as_str) else {
            continue;
        };
        let entry = deps_by_pkg.entry(normalize_crate_name(name)).or_default();
        if let Some(deps) = pkg_table
            .get("dependencies")
            .and_then(toml::Value::as_array)
        {
            for dep in deps {
                if let Some(dep_name) = dep.as_str().and_then(|s| s.split_whitespace().next()) {
                    entry.insert(normalize_crate_name(dep_name));
                }
            }
        }
    }

    for &root in ISOLATED_LOCKFILE_ROOTS {
        if !deps_by_pkg.contains_key(root) {
            continue;
        }
        let mut queue = VecDeque::from([root.to_string()]);
        let mut visited = BTreeSet::from([root.to_string()]);
        let mut parent: BTreeMap<String, String> = BTreeMap::new();
        let mut reported = BTreeSet::new();

        while let Some(curr) = queue.pop_front() {
            let Some(next_deps) = deps_by_pkg.get(&curr) else {
                continue;
            };
            for next in next_deps {
                if is_forbidden_isolated_crate(next) && reported.insert(next.clone()) {
                    let mut chain = vec![next.as_str()];
                    let mut cursor = curr.as_str();
                    chain.push(cursor);
                    while let Some(prev) = parent.get(cursor) {
                        chain.push(prev.as_str());
                        cursor = prev.as_str();
                    }
                    chain.reverse();
                    violations.push(format!(
                        "Cargo.lock: forbidden isolated dependency `{next}` reachable from `{root}` via `{}`",
                        chain.join(" -> ")
                    ));
                    continue;
                }
                if visited.insert(next.clone()) {
                    parent.insert(next.clone(), curr.clone());
                    queue.push_back(next.clone());
                }
            }
        }
    }

    Ok(())
}

fn inherits_workspace_key(manifest: &toml::Table, path: &[&str]) -> bool {
    let mut current: Option<&toml::Value> = None;
    for (idx, segment) in path.iter().enumerate() {
        current = if idx == 0 {
            manifest.get(*segment)
        } else {
            current
                .and_then(toml::Value::as_table)
                .and_then(|t| t.get(*segment))
        };
    }
    current
        .and_then(toml::Value::as_table)
        .and_then(|table| table.get("workspace"))
        .and_then(toml::Value::as_bool)
        == Some(true)
}

fn backtick_tokens(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else {
            break;
        };
        out.push(&after[..end]);
        rest = &after[end + 1..];
    }
    out
}

fn check_copy_symbols(workspace: &Path, violations: &mut Vec<String>) -> Result<usize, String> {
    let mut files = Vec::new();

    for (_, owner) in crate::gate_common::catalog_owners(workspace) {
        let locales_dir = owner.join("locales");
        for ftl in
            fs::read_dir(&locales_dir).map_err(|err| format!("{}: {err}", locales_dir.display()))?
        {
            let ftl = ftl.map_err(|err| format!("{}: {err}", locales_dir.display()))?;
            let path = ftl.path();
            if path.extension().is_some_and(|ext| ext == "ftl") {
                files.push(path);
            }
        }
    }

    let mut doc_files = Vec::new();
    for root_doc in ["README.md", "CONTRIBUTING.md"] {
        let p = workspace.join(root_doc);
        if p.is_file() {
            doc_files.push((p, false));
        }
    }
    let spec = workspace.join("docs").join("SPEC.md");
    if spec.is_file() {
        doc_files.push((spec, true));
    }
    for sub in ["product", "engineering"] {
        let dir = workspace.join("docs").join(sub);
        if dir.is_dir() {
            for entry in fs::read_dir(&dir).map_err(|err| format!("{}: {err}", dir.display()))? {
                let entry = entry.map_err(|err| format!("{}: {err}", dir.display()))?;
                let path = entry.path();
                if path.extension().is_some_and(|ext| ext == "md") {
                    doc_files.push((path, true));
                }
            }
        }
    }
    files.sort();
    doc_files.sort();

    for file in &files {
        let text = fs::read_to_string(file).map_err(|err| format!("{}: {err}", file.display()))?;
        let rel = normalize_rel(workspace, file);
        for (line_idx, line) in text.lines().enumerate() {
            if let Some(ch) = line.chars().find(|&c| is_forbidden_copy_char(c)) {
                violations.push(format!(
                    "{rel}:{}: forbidden symbol U+{:04X} (`{ch}`) in locale copy",
                    line_idx + 1,
                    ch as u32
                ));
            }
        }
    }

    for (file, check_stage_words) in &doc_files {
        let text = fs::read_to_string(file).map_err(|err| format!("{}: {err}", file.display()))?;
        let rel = normalize_rel(workspace, file);
        let check_stage_words = *check_stage_words || rel == "README.md";
        for (line_idx, line) in text.lines().enumerate() {
            if let Some(ch) = line.chars().find(|&c| is_forbidden_copy_char(c)) {
                violations.push(format!(
                    "{rel}:{}: forbidden symbol U+{:04X} (`{ch}`) in documentation",
                    line_idx + 1,
                    ch as u32
                ));
            }
            if check_stage_words {
                for banned in [
                    "Milestone",
                    "milestone",
                    "首期",
                    "不在本期",
                    "首版",
                    "设计验证阶段",
                    "验证阶段",
                ] {
                    if line.contains(banned) {
                        violations.push(format!(
                            "{rel}:{}: forbidden process/stage wording `{banned}`",
                            line_idx + 1
                        ));
                    }
                }
            }
        }
    }

    Ok(files.len() + doc_files.len())
}

fn is_forbidden_copy_char(ch: char) -> bool {
    matches!(ch, '·' | '▼' | '▾' | '\u{FE0F}')
        || matches!(ch as u32, 0x1F300..=0x1FAFF | 0x2600..=0x27BF)
}

fn read_rel(workspace: &Path, rel: &Path) -> Result<String, String> {
    let full = workspace.join(rel);
    fs::read_to_string(&full).map_err(|err| format!("{}: {err}", full.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed_valid_workspace(root: &Path) {
        fs::create_dir_all(root.join("crates/demo/src")).expect("crate src");
        fs::create_dir_all(root.join("crates/demo/locales")).expect("locales");
        fs::create_dir_all(root.join("xtask/src")).expect("xtask src");
        fs::create_dir_all(root.join("docs/engineering")).expect("docs eng");
        fs::create_dir_all(root.join("docs/product")).expect("docs prod");

        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nresolver = \"3\"\n[workspace.package]\nedition = \"2024\"\n[workspace.lints.rust]\nunsafe_op_in_unsafe_fn = \"deny\"\nelided_lifetimes_in_paths = \"warn\"\n[workspace.lints.rustdoc]\nbroken_intra_doc_links = \"deny\"\nprivate_intra_doc_links = \"deny\"\n[workspace.lints.clippy]\nallow_attributes = \"deny\"\nallow_attributes_without_reason = \"deny\"\nundocumented_unsafe_blocks = \"deny\"\nmissing_safety_doc = \"deny\"\nawait_holding_lock = \"deny\"\ntoo_many_arguments = \"deny\"\nlarge_enum_variant = \"deny\"\ndbg_macro = \"deny\"\ntodo = \"deny\"\nunimplemented = \"deny\"\nuninlined_format_args = \"warn\"\nredundant_closure_for_method_calls = \"warn\"\nunnested_or_patterns = \"warn\"\nmanual_let_else = \"warn\"\n",
        )
        .expect("root cargo");
        fs::write(root.join("rustfmt.toml"), "edition = \"2024\"\n").expect("rustfmt");
        for entry_rel in FORBID_UNSAFE_ENTRYPOINTS {
            let path = root.join(entry_rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("entrypoint parent");
            }
            fs::write(path, "#![forbid(unsafe_code)]\n").expect("forbid unsafe entrypoint");
        }
        fs::write(
            root.join("crates/demo/Cargo.toml"),
            "[package]\nname = \"demo\"\nedition.workspace = true\n[lints]\nworkspace = true\n",
        )
        .expect("demo cargo");
        fs::write(
            root.join("xtask/Cargo.toml"),
            "[package]\nname = \"xtask\"\nedition.workspace = true\n[lints]\nworkspace = true\n",
        )
        .expect("xtask cargo");
        fs::write(
            root.join("crates/demo/src/lib.rs"),
            "/// 1. Markdown list item in doc comment.\n// Around 2 entries share one path.\n#[test]\n#[ignore = \"requires hardware device\"]\nfn hardware_round_trip() {}\n",
        )
        .expect("demo lib");
        fs::write(root.join("crates/demo/locales/en-US.ftl"), "title = Demo\n").expect("ftl");
        fs::write(root.join("docs/SPEC.md"), "# Spec\n").expect("spec");
        fs::write(
            root.join("docs/engineering/testing.md"),
            "# Testing\n\n## 被忽略的测试\n\n| 测试 | 忽略理由 | 运行方式与前条件 |\n| --- | --- | --- |\n| `demo` `hardware_round_trip` | Requires hardware device | Run with `-- --ignored` |\n",
        )
        .expect("testing doc");
        fs::create_dir_all(root.join(".github/workflows")).expect("ci dir");
        fs::create_dir_all(root.join("scripts")).expect("scripts dir");
        fs::create_dir_all(root.join("tools/xtask")).expect("xtask tool dir");
        let stub = b"xtask-stub";
        let hash = {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(stub);
            let mut out = String::new();
            for byte in digest {
                out.push_str(&format!("{byte:02x}"));
            }
            out
        };
        fs::write(root.join("tools/xtask/CairnXtask.exe"), stub).expect("xtask stub");
        fs::write(
            root.join("scripts/install-xtask.ps1"),
            format!("$sha256 = '{hash}'\n"),
        )
        .expect("xtask installer");
        fs::write(root.join(".github/workflows/ci.yml"), "name: CI\n").expect("ci");
        fs::write(
            root.join(".github/workflows/forge.yml"),
            "name: Forge Validation\n",
        )
        .expect("forge");
    }

    #[test]
    fn valid_workspace_passes_and_false_positives_are_ignored() {
        let temp = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp.path());
        fs::write(
            temp.path().join("crates/demo/src/strings.rs"),
            "const S: &str = \"· ▼\";\nconst R: &str = r#\"\n#[ignore]\n  // raw string text\n\"#;\n",
        )
        .expect("strings");

        check_hygiene_summary(temp.path()).expect("valid workspace passes");
    }

    #[test]
    fn expect_and_multiline_clippy_suppressions_are_rejected() {
        for source in [
            "#[expect(clippy::too_many_arguments)]\nfn helper(a: u8) {}\n",
            "#[allow(\n    clippy::too_many_arguments\n)]\nfn helper(a: u8) {}\n",
        ] {
            let temp = tempfile::tempdir().expect("tempdir");
            seed_valid_workspace(temp.path());
            fs::write(temp.path().join("crates/demo/src/lib.rs"), source).expect("demo lib");
            let err = check_hygiene_summary(temp.path()).expect_err("suppression must fail");
            assert!(err.contains("forbidden clippy suppression"), "{err}");
        }
    }

    #[test]
    fn missing_workspace_lint_inheritance_fails() {
        let temp = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp.path());
        fs::write(
            temp.path().join("crates/demo/Cargo.toml"),
            "[package]\nname = \"demo\"\n",
        )
        .expect("overwrite cargo");

        let err = check_hygiene_summary(temp.path()).expect_err("missing [lints] must fail");
        assert!(err.contains("crates/demo/Cargo.toml"), "{err}");
    }

    #[test]
    fn bare_or_unregistered_ignore_and_stale_doc_entry_fail() {
        let temp = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp.path());

        for attr in ["#[ignore]", "#[ignore = \"\"]", "#[cfg_attr(test, ignore)]"] {
            fs::write(
                temp.path().join("crates/demo/src/lib.rs"),
                format!("#[test]\n{attr}\nfn undocumented_skip() {{}}\n"),
            )
            .expect("overwrite lib");

            let err = check_hygiene_summary(temp.path()).expect_err("ignore drift must fail");
            assert!(err.contains("non-empty reason"), "{attr}: {err}");
            assert!(err.contains("unregistered #[ignore] test"), "{attr}: {err}");
            assert!(err.contains("stale ignored-test entry"), "{attr}: {err}");
        }
    }

    #[test]
    fn forbidden_copy_symbols_fail() {
        let temp = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp.path());

        fs::write(
            temp.path().join("crates/demo/locales/en-US.ftl"),
            "bad_label = Item · Detail\n",
        )
        .expect("bad ftl");
        let locales = temp.path().join("desktop/locales");
        fs::create_dir_all(&locales).expect("desktop locales");
        fs::write(locales.join("zh-CN.ftl"), "bad_label = Item · Detail\n").expect("bad ftl");

        let err = check_hygiene_summary(temp.path()).expect_err("symbols must fail");
        assert!(err.contains("bad_label") || err.contains("U+00B7"), "{err}");
        assert!(
            err.contains("desktop/locales/zh-CN.ftl"),
            "the desktop catalog is checked: {err}"
        );
    }

    #[test]
    fn missing_forbid_unsafe_and_eng_stage_fail() {
        let temp = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp.path());

        fs::write(temp.path().join("xtask/src/lib.rs"), "pub fn helper() {}\n").expect("xtask");
        fs::write(
            temp.path().join("crates/demo/src/steps.rs"),
            concat!("#[allow(clippy::", "too_many_arguments)]\nfn f() {}\n",),
        )
        .expect("steps");
        fs::write(
            temp.path().join("docs/engineering/design.md"),
            "## 架构\n\n首期暂不支持 · 细节\n",
        )
        .expect("eng doc");

        let err =
            check_hygiene_summary(temp.path()).expect_err("extended hygiene violations must fail");
        assert!(err.contains("forbid(unsafe_code)"), "{err}");
        assert!(err.contains("forbidden clippy suppression"), "{err}");
        assert!(err.contains("首期"), "{err}");
        assert!(err.contains("U+00B7"), "{err}");
    }

    #[test]
    fn missing_elided_lifetimes_lint_fails() {
        let temp = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp.path());
        fs::write(
            temp.path().join("Cargo.toml"),
            "[workspace]\nresolver = \"3\"\n[workspace.package]\nedition = \"2024\"\n[workspace.lints.rust]\nunsafe_op_in_unsafe_fn = \"deny\"\n[workspace.lints.rustdoc]\nbroken_intra_doc_links = \"deny\"\nprivate_intra_doc_links = \"deny\"\n[workspace.lints.clippy]\nallow_attributes = \"deny\"\nallow_attributes_without_reason = \"deny\"\nundocumented_unsafe_blocks = \"deny\"\nmissing_safety_doc = \"deny\"\nawait_holding_lock = \"deny\"\ntoo_many_arguments = \"deny\"\nlarge_enum_variant = \"deny\"\ndbg_macro = \"deny\"\ntodo = \"deny\"\nunimplemented = \"deny\"\nuninlined_format_args = \"warn\"\nredundant_closure_for_method_calls = \"warn\"\nunnested_or_patterns = \"warn\"\n",
        )
        .expect("root cargo");

        let err = check_hygiene_summary(temp.path())
            .expect_err("missing elided_lifetimes_in_paths must fail");
        assert!(err.contains("elided_lifetimes_in_paths"), "{err}");
        assert!(err.contains("manual_let_else"), "{err}");
    }

    #[test]
    fn edition_tied_prelude_import_and_resolver_drift_fail() {
        for import in [
            concat!("use core::prelude::", "rust_2024::test;\n"),
            concat!("use std::prelude::", "rust_2021::test;\n"),
        ] {
            let temp = tempfile::tempdir().expect("tempdir");
            seed_valid_workspace(temp.path());
            fs::write(temp.path().join("crates/demo/src/prelude_leak.rs"), import)
                .expect("write prelude leak");
            let err =
                check_hygiene_summary(temp.path()).expect_err("edition prelude import must fail");
            assert!(
                err.contains("forbidden edition-tied prelude import"),
                "{err}"
            );
        }

        let temp_drift = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp_drift.path());
        let drifted = fs::read_to_string(temp_drift.path().join("Cargo.toml"))
            .expect("read root cargo")
            .replace("resolver = \"3\"", "resolver = \"2\"");
        fs::write(temp_drift.path().join("Cargo.toml"), drifted).expect("write drifted cargo");
        let err = check_hygiene_summary(temp_drift.path()).expect_err("resolver drift must fail");
        assert!(err.contains("[workspace].resolver"), "{err}");

        let temp_missing = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp_missing.path());
        let missing = fs::read_to_string(temp_missing.path().join("Cargo.toml"))
            .expect("read root cargo")
            .replace("resolver = \"3\"\n", "");
        fs::write(temp_missing.path().join("Cargo.toml"), &missing).expect("write missing cargo");
        let err =
            check_hygiene_summary(temp_missing.path()).expect_err("missing resolver must fail");
        assert!(
            err.contains("missing string `[workspace].resolver`"),
            "{err}"
        );

        let temp_inline = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp_inline.path());
        let inline_lint = fs::read_to_string(temp_inline.path().join("Cargo.toml"))
            .expect("read root cargo")
            .replace(
                "elided_lifetimes_in_paths = \"warn\"",
                "elided_lifetimes_in_paths = { level = \"warn\", priority = -1 }",
            );
        fs::write(temp_inline.path().join("Cargo.toml"), inline_lint).expect("write inline lint");
        check_hygiene_summary(temp_inline.path()).expect("inline lint table with level must pass");
    }

    #[test]
    fn root_and_rustfmt_edition_drift_fails() {
        let temp = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp.path());
        fs::write(temp.path().join("rustfmt.toml"), "edition = \"2021\"\n").expect("rustfmt");

        let err = check_hygiene_summary(temp.path()).expect_err("rustfmt edition drift must fail");
        assert!(err.contains("rustfmt.toml"), "{err}");

        let temp_root = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp_root.path());
        let root_cargo = fs::read_to_string(temp_root.path().join("Cargo.toml"))
            .expect("read root cargo")
            .replace("edition = \"2024\"", "edition = \"2021\"");
        fs::write(temp_root.path().join("Cargo.toml"), root_cargo).expect("write root cargo");

        let err =
            check_hygiene_summary(temp_root.path()).expect_err("root edition drift must fail");
        assert!(err.contains("[workspace.package].edition"), "{err}");

        let temp_member = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp_member.path());
        fs::write(
            temp_member.path().join("crates/demo/Cargo.toml"),
            "[package]\nname = \"demo\"\nedition = \"2024\"\n[lints]\nworkspace = true\n",
        )
        .expect("overwrite demo cargo");

        let err = check_hygiene_summary(temp_member.path())
            .expect_err("non-inherited member edition must fail");
        assert!(err.contains("crates/demo/Cargo.toml"), "{err}");
        assert!(err.contains("edition.workspace = true"), "{err}");
    }

    #[test]
    fn isolated_manifests_reject_worker_and_parser_dependencies() {
        for (crate_dir, bad_section) in [
            (
                "cairn-service",
                "[dependencies]\ncairn-worker.workspace = true\n",
            ),
            ("cairn-content", "[dependencies]\nlopdf.workspace = true\n"),
            (
                "cairn-service",
                "[dependencies]\npdf_alias = { package = \"lopdf\", workspace = true }\n",
            ),
            (
                "cairn-content",
                "[dev-dependencies]\nquick-xml.workspace = true\n",
            ),
            (
                "cairn-service",
                "[build-dependencies]\nquick_xml.workspace = true\n",
            ),
            (
                "cairn-content",
                "[dependencies]\nencoding-rs.workspace = true\n",
            ),
            (
                "cairn-service",
                "[target.'cfg(windows)'.dependencies]\nzip.workspace = true\n",
            ),
        ] {
            let temp = tempfile::tempdir().expect("tempdir");
            seed_valid_workspace(temp.path());
            fs::create_dir_all(temp.path().join("crates").join(crate_dir)).expect("crate dir");
            fs::write(
                temp.path().join("crates").join(crate_dir).join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{crate_dir}\"\nedition.workspace = true\n[lints]\nworkspace = true\n{bad_section}"
                ),
            )
            .expect("write isolated manifest");

            let err = check_hygiene_summary(temp.path())
                .expect_err("parser or worker dependency in isolated crate must fail");
            assert!(err.contains("forbidden isolated dependency"), "{err}");
        }

        let temp_alias = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp_alias.path());
        fs::create_dir_all(temp_alias.path().join("crates/cairn-service")).expect("crate dir");
        fs::write(
            temp_alias.path().join("crates/cairn-service/Cargo.toml"),
            "[package]\nname = \"cairn-service\"\nedition.workspace = true\n[lints]\nworkspace = true\n[dependencies]\nzip = { package = \"benign-crate\", version = \"1.0\" }\n",
        )
        .expect("write benign alias");
        check_hygiene_summary(temp_alias.path()).expect("benign crate aliased as zip must pass");
    }

    #[test]
    fn missing_or_commented_forbid_unsafe_entrypoint_fails() {
        let missing = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(missing.path());
        fs::remove_file(missing.path().join("crates/cairn-core/src/lib.rs"))
            .expect("remove entrypoint");
        let err = check_hygiene_summary(missing.path()).expect_err("missing entrypoint must fail");
        assert!(
            err.contains(
                "crates/cairn-core/src/lib.rs: required safe-by-contract entrypoint is missing"
            ),
            "{err}"
        );

        let commented = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(commented.path());
        fs::write(
            commented.path().join("crates/cairn-core/src/lib.rs"),
            "// #![forbid(unsafe_code)]\npub fn f() {}\n",
        )
        .expect("commented forbid");
        let err = check_hygiene_summary(commented.path()).expect_err("commented forbid must fail");
        assert!(
            err.contains("crates/cairn-core/src/lib.rs: safe-by-contract entrypoint must declare"),
            "{err}"
        );
    }

    #[test]
    fn workspace_renamed_and_lockfile_transitive_forbidden_deps_fail() {
        let renamed = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(renamed.path());
        let root_cargo = fs::read_to_string(renamed.path().join("Cargo.toml"))
            .expect("read root cargo")
            + "\n[workspace.dependencies]\npdf_alias = { package = \"lopdf\", version = \"0.47\" }\n";
        fs::write(renamed.path().join("Cargo.toml"), root_cargo).expect("write root cargo");
        fs::write(
            renamed.path().join("crates/cairn-service/Cargo.toml"),
            "[package]\nname = \"cairn-service\"\nedition.workspace = true\n[lints]\nworkspace = true\n[dependencies]\npdf_alias.workspace = true\n",
        )
        .expect("write cairn-service");
        let err =
            check_hygiene_summary(renamed.path()).expect_err("workspace alias to lopdf must fail");
        assert!(err.contains("forbidden isolated dependency"), "{err}");

        let lock = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(lock.path());
        fs::write(
            lock.path().join("Cargo.lock"),
            "version = 4\n\n[[package]]\nname = \"cairn-content\"\nversion = \"0.0.0\"\ndependencies = [\"helper\"]\n\n[[package]]\nname = \"helper\"\nversion = \"0.0.0\"\ndependencies = [\"quick_xml 9.9.9\"]\n\n[[package]]\nname = \"quick_xml\"\nversion = \"9.9.9\"\n",
        )
        .expect("write lockfile");
        let err =
            check_hygiene_summary(lock.path()).expect_err("transitive lockfile dep must fail");
        assert!(
            err.contains("Cargo.lock: forbidden isolated dependency"),
            "{err}"
        );
        assert!(
            err.contains("cairn-content -> helper -> quick-xml"),
            "{err}"
        );
    }

    #[test]
    fn inline_modules_keep_distinct_ignored_test_keys() {
        let temp = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp.path());
        fs::write(
            temp.path().join("crates/demo/src/lib.rs"),
            "mod alpha {\n    #[test]\n    #[ignore = \"alpha\"]\n    fn same_name() {}\n}\n\
             pub(in crate::foo) mod beta {\n    #[test]\n    #[ignore = \"beta\"]\n    fn same_name() {}\n}\n",
        )
        .expect("inline modules");
        fs::write(
            temp.path().join("docs/engineering/testing.md"),
            "# Testing\n\n## 被忽略的测试\n\n| 测试 | 忽略理由 | 运行方式与前条件 |\n| --- | --- | --- |\n| `demo` `alpha::same_name` | Alpha | Local |\n",
        )
        .expect("testing doc");

        let err = check_hygiene_summary(temp.path()).expect_err("beta test must not be hidden");
        assert!(err.contains("beta::same_name"), "{err}");
    }

    #[test]
    fn allow_attributes_exempt_but_unsuppressible_deny_lints_fail() {
        let expected: std::collections::HashSet<&str> = [
            "allow_attributes_without_reason",
            "undocumented_unsafe_blocks",
            "missing_safety_doc",
            "await_holding_lock",
            "too_many_arguments",
            "large_enum_variant",
            "dbg_macro",
            "todo",
            "unimplemented",
        ]
        .into_iter()
        .collect();
        assert_eq!(
            super::unsuppressible_clippy_lints().collect::<std::collections::HashSet<_>>(),
            expected,
            "the unsuppressible set must stay pinned to the deny-level clippy lints"
        );
        let denied = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(denied.path());
        fs::write(
            denied.path().join("crates/demo/src/lib.rs"),
            "#[allow(clippy::await_holding_lock)]\nfn helper() {}\n",
        )
        .expect("write lint");
        let err =
            check_hygiene_summary(denied.path()).expect_err("deny clippy suppression must fail");
        assert!(err.contains("forbidden clippy suppression"), "{err}");

        let suppressible = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(suppressible.path());
        let source = format!(
            "#[allow(clippy::{}_attributes)]\nfn helper() {{}}\n",
            "allow"
        );
        fs::write(
            suppressible.path().join("crates/demo/src/suppressible.rs"),
            source,
        )
        .expect("write suppressible lint");
        check_hygiene_summary(suppressible.path())
            .expect("allow_attributes suppression is permitted");
    }

    #[test]
    fn duplicate_ignored_test_registry_entry_fails() {
        let temp = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp.path());
        check_hygiene_summary(temp.path()).expect("seeded registry entry passes");

        fs::write(
            temp.path().join("docs/engineering/testing.md"),
            "# Testing\n\n## 被忽略的测试\n\n| 测试 | 忽略理由 | 运行方式与前条件 |\n| --- | --- | --- |\n| `demo` `hardware_round_trip` | Requires hardware device | Run with `-- --ignored` |\n| `demo` `hardware_round_trip` | Duplicate | Run with `-- --ignored` |\n",
        )
        .expect("dup testing doc");
        let err = check_hygiene_summary(temp.path()).expect_err("duplicate doc row must fail");
        assert!(err.contains("duplicate ignored-test entry"), "{err}");
    }

    #[test]
    fn ci_workflow_ignored_test_filters_must_match_actual_tests() {
        let temp = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp.path());
        fs::create_dir_all(temp.path().join("crates/demo/src/sub")).expect("sub dir");
        fs::create_dir_all(temp.path().join("crates/demo/tests")).expect("tests dir");
        fs::create_dir_all(temp.path().join(".github/workflows")).expect("workflows dir");

        fs::write(
            temp.path().join("crates/demo/src/lib.rs"),
            "#[cfg(test)]\nmod sub;\n",
        )
        .expect("demo lib");
        fs::write(
            temp.path().join("crates/demo/src/sub/mod.rs"),
            "#[test]\n#[ignore = \"requires hardware\"]\nfn hardware_round_trip() {}\n",
        )
        .expect("sub mod");
        fs::write(
            temp.path().join("crates/demo/tests/seam.rs"),
            "#[test]\n#[ignore = \"requires seam\"]\nfn seam_round_trip() {}\n",
        )
        .expect("seam test");
        fs::write(
            temp.path().join("docs/engineering/testing.md"),
            "# Testing\n\n## 被忽略的测试\n\n| 测试 | 忽略理由 | 运行方式与前条件 |\n| --- | --- | --- |\n| `demo` `sub::hardware_round_trip` | Hardware | Local |\n| `demo` `tests::seam::seam_round_trip` | Seam | Local |\n",
        )
        .expect("testing doc");

        let valid_ci = "\
function Invoke-IgnoredTest {
  $testArgs = @($Filter, '--ignored', '--nocapture', '--exact')
}
Invoke-IgnoredTest -Exe $demoLib -Filter 'sub::hardware_round_trip'
Invoke-IgnoredTest -Exe $seamBin -Filter 'seam_round_trip'
$output = & package-test.exe sub::hardware_round_trip --ignored --nocapture --exact 2>&1
if ($tests -match 'hardware_round_trip') { Write-Host $tests }
";
        fs::write(temp.path().join(".github/workflows/ci.yml"), valid_ci).expect("valid ci");
        check_hygiene_summary(temp.path()).expect("matching CI ignored-test filters pass");

        let stale_ci =
            valid_ci.replace("'sub::hardware_round_trip'", "'stale::hardware_round_trip'");
        fs::write(temp.path().join(".github/workflows/ci.yml"), stale_ci).expect("stale ci");
        let err = check_hygiene_summary(temp.path()).expect_err("stale CI filter must fail");
        assert!(err.contains("stale CI ignored-test filter"), "{err}");
        assert!(err.contains("stale::hardware_round_trip"), "{err}");

        let stale_substring_ci = valid_ci.replace(
            "($tests -match 'hardware_round_trip')",
            "($tests -match 'stale_round_trip')",
        );
        fs::write(
            temp.path().join(".github/workflows/ci.yml"),
            stale_substring_ci,
        )
        .expect("stale substring ci");
        let err =
            check_hygiene_summary(temp.path()).expect_err("stale CI substring filter must fail");
        assert!(err.contains("stale CI substring test filter"), "{err}");
        assert!(err.contains("stale_round_trip"), "{err}");
    }

    fn slot_set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|slot| (*slot).to_string()).collect()
    }

    #[test]
    fn keep_alive_slots_expand_pr_only_and_exclude_mutants() {
        let ci = concat!(
            "shared-key: ubuntu-xtask\n",
            "shared-key: windows-lint\n",
            "shared-key: windows-mutants\n",
            "shared-key: windows-release-engine-${{ github.event_name == 'pull_request' && 'pr' || 'main' }}\n",
            "shared-key: windows-release-${{ matrix.group == 'both' && 'setup-pr' || matrix.group == 'setup' && 'setup-main' || 'uninstall-main' }}\n",
            "shared-key: windows-bench-query-${{ github.event_name == 'pull_request' && 'pr' || 'main' }}\n",
        );
        let keep = slot_set(&[
            "windows-lint",
            "windows-release-engine-pr",
            "windows-release-setup-pr",
        ]);
        let violations = keep_alive_slot_violations(&[(CI_WORKFLOW_DOC, ci)], &keep);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(
            violations[0].contains("windows-bench-query-pr"),
            "{violations:?}"
        );
        let mut full = keep.clone();
        full.insert("windows-bench-query-pr".to_string());
        assert!(keep_alive_slot_violations(&[(CI_WORKFLOW_DOC, ci)], &full).is_empty());
        let forge = concat!(
            "jobs:\n",
            "  inventory:\n",
            "    strategy:\n",
            "      matrix:\n",
            "        include:\n",
            "          - slot: windows-nextest-engine\n",
            "          - slot: windows-forge-wrapper\n",
            "    steps:\n",
            "      - with:\n",
            "          shared-key: ${{ matrix.slot }}\n",
        );
        let mut forge_keep = full.clone();
        forge_keep.insert("windows-nextest-engine".to_string());
        forge_keep.insert("windows-forge-wrapper".to_string());
        assert!(
            keep_alive_slot_violations(
                &[(CI_WORKFLOW_DOC, ci), (FORGE_WORKFLOW_DOC, forge)],
                &forge_keep,
            )
            .is_empty()
        );
        let split_jobs = concat!(
            "jobs:\n",
            "  inventory:\n",
            "    strategy:\n",
            "      matrix:\n",
            "        include:\n",
            "          - slot: windows-nextest-engine\n",
            "  support:\n",
            "    steps:\n",
            "      - with:\n",
            "          shared-key: ${{ matrix.slot }}\n",
        );
        let split_violations = keep_alive_slot_violations(
            &[(CI_WORKFLOW_DOC, ci), (FORGE_WORKFLOW_DOC, split_jobs)],
            &forge_keep,
        );
        assert!(
            split_violations
                .iter()
                .any(|violation| violation.contains("has no slot values")),
            "{split_violations:?}"
        );
        let forge_missing = keep_alive_slot_violations(
            &[(CI_WORKFLOW_DOC, ci), (FORGE_WORKFLOW_DOC, forge)],
            &full,
        );
        assert_eq!(forge_missing.len(), 2, "{forge_missing:?}");
        assert!(
            forge_missing
                .iter()
                .any(|violation| violation.contains("windows-nextest-engine"))
        );
        let ci_commented = concat!(
            "shared-key: windows-lint # primary slot\n",
            "shared-key: windows-odd-${{ matrix.slot }}\n",
        );
        let commented_violations = keep_alive_slot_violations(
            &[(CI_WORKFLOW_DOC, ci_commented)],
            &slot_set(&["windows-lint"]),
        );
        assert_eq!(commented_violations.len(), 1, "{commented_violations:?}");
        assert!(
            commented_violations[0].contains("unrecognized shared-key expression"),
            "{commented_violations:?}"
        );
        let ci_format = "shared-key: windows-odd-${{ format('pr-{0}', matrix.slot) }}\n";
        let format_violations = keep_alive_slot_violations(
            &[(CI_WORKFLOW_DOC, ci_format)],
            &slot_set(&["windows-lint"]),
        );
        assert_eq!(format_violations.len(), 2, "{format_violations:?}");
        assert!(
            keep_alive_slot_violations(
                &[(CI_WORKFLOW_DOC, "shared-key: 'windows-lint'\n")],
                &slot_set(&["windows-lint"]),
            )
            .is_empty()
        );
        for indicator in [">", "|", ">-", "|+", "|-", ">+"] {
            let block_ci = format!("shared-key: {indicator}\n");
            let block_violations = keep_alive_slot_violations(
                &[(CI_WORKFLOW_DOC, &block_ci)],
                &slot_set(&["windows-lint"]),
            );
            assert!(
                block_violations
                    .iter()
                    .any(|violation| violation.contains("unrecognized shared-key form")),
                "{indicator}: {block_violations:?}"
            );
        }
        let stale = keep_alive_slot_violations(
            &[(CI_WORKFLOW_DOC, "shared-key: windows-lint\n")],
            &slot_set(&["windows-lint", "windows-stale"]),
        );
        assert_eq!(stale.len(), 1, "{stale:?}");
        assert!(
            stale[0].contains("stale KEEP_ALIVE_PR_SLOTS entry"),
            "{stale:?}"
        );
        let production = slot_set(crate::cache_slots::KEEP_ALIVE_PR_SLOTS);
        assert!(production.contains("windows-lint"));
        assert!(production.contains("windows-forge-wrapper"));
    }

    #[test]
    fn cargo_cache_restore_requires_explicit_save_and_stats_steps() {
        let valid = concat!(
            "jobs:\n",
            "  build:\n",
            "    steps:\n",
            "      - name: Setup Cargo cache\n",
            "        uses: ./.github/actions/cargo-cache\n",
            "        with:\n",
            "          shared-key: windows-lint\n",
            "          r2-bucket: ${{ secrets.KEEP_R2_BUCKET }}\n",
            "          r2-endpoint: ${{ secrets.KEEP_R2_ENDPOINT }}\n",
            "          r2-access-key-id: ${{ secrets.KEEP_R2_ACCESS_KEY_ID }}\n",
            "          r2-secret-access-key: ${{ secrets.KEEP_R2_SECRET_ACCESS_KEY }}\n",
            "      - name: Test\n",
            "        run: cargo xtask verify\n",
            "      - name: Save Cargo cache\n",
            "        if: success()\n",
            "        uses: ./.github/actions/cargo-cache-save\n",
            "        with:\n",
            "          r2-bucket: ${{ secrets.KEEP_R2_BUCKET }}\n",
            "          r2-endpoint: ${{ secrets.KEEP_R2_ENDPOINT }}\n",
            "          r2-access-key-id: ${{ secrets.KEEP_R2_ACCESS_KEY_ID }}\n",
            "          r2-secret-access-key: ${{ secrets.KEEP_R2_SECRET_ACCESS_KEY }}\n",
            "      - name: Report sccache stats\n",
            "        if: always()\n",
            "        uses: ./.github/actions/sccache-stats\n",
        );
        assert!(cache_action_pairing_violations(&[(CI_WORKFLOW_DOC, valid)]).is_empty());
        let fallback = concat!(
            "jobs:\n",
            "  gates:\n",
            "    steps:\n",
            "      - uses: ./.github/actions/cargo-cache\n",
            "        with:\n",
            "          shared-key: ubuntu-xtask\n",
            "      - run: cargo check\n",
            "      - if: success()\n",
            "        uses: ./.github/actions/cargo-cache-save\n",
            "      - if: always()\n",
            "        uses: ./.github/actions/sccache-stats\n",
        );
        assert!(cache_action_pairing_violations(&[(CI_WORKFLOW_DOC, fallback)]).is_empty());
        let missing_save = valid.replace(
            "      - name: Save Cargo cache\n        if: success()\n        uses: ./.github/actions/cargo-cache-save\n        with:\n          r2-bucket: ${{ secrets.KEEP_R2_BUCKET }}\n          r2-endpoint: ${{ secrets.KEEP_R2_ENDPOINT }}\n          r2-access-key-id: ${{ secrets.KEEP_R2_ACCESS_KEY_ID }}\n          r2-secret-access-key: ${{ secrets.KEEP_R2_SECRET_ACCESS_KEY }}\n",
            "",
        );
        let violations = cache_action_pairing_violations(&[(CI_WORKFLOW_DOC, &missing_save)]);
        assert!(
            violations
                .iter()
                .any(|violation| violation.contains("requires an explicit")
                    && violation.contains("cargo-cache-save")),
            "{violations:?}"
        );
        let missing_stats = valid.replace(
            "      - name: Report sccache stats\n        if: always()\n        uses: ./.github/actions/sccache-stats\n",
            "",
        );
        let violations = cache_action_pairing_violations(&[(CI_WORKFLOW_DOC, &missing_stats)]);
        assert!(
            violations
                .iter()
                .any(|violation| violation.contains("sccache-stats")),
            "{violations:?}"
        );
        let wrong_conditions = valid
            .replace("        if: success()\n", "        if: always()\n")
            .replace(
                "        if: always()\n        uses: ./.github/actions/sccache-stats",
                "        if: success()\n        uses: ./.github/actions/sccache-stats",
            );
        let violations = cache_action_pairing_violations(&[(CI_WORKFLOW_DOC, &wrong_conditions)]);
        assert_eq!(violations.len(), 2, "{violations:?}");
        assert!(
            violations
                .iter()
                .any(|violation| violation.contains("must use `if: success()`")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|violation| violation.contains("must use `if: always()`")),
            "{violations:?}"
        );
        let omitted_secret = valid.replace(
            "      - name: Save Cargo cache\n        if: success()\n        uses: ./.github/actions/cargo-cache-save\n        with:\n          r2-bucket: ${{ secrets.KEEP_R2_BUCKET }}\n          r2-endpoint: ${{ secrets.KEEP_R2_ENDPOINT }}\n          r2-access-key-id: ${{ secrets.KEEP_R2_ACCESS_KEY_ID }}\n          r2-secret-access-key: ${{ secrets.KEEP_R2_SECRET_ACCESS_KEY }}\n",
            "      - name: Save Cargo cache\n        if: success()\n        uses: ./.github/actions/cargo-cache-save\n        with:\n          r2-bucket: ${{ secrets.KEEP_R2_BUCKET }}\n          r2-endpoint: ${{ secrets.KEEP_R2_ENDPOINT }}\n          r2-access-key-id: ${{ secrets.KEEP_R2_ACCESS_KEY_ID }}\n",
        );
        let violations = cache_action_pairing_violations(&[(CI_WORKFLOW_DOC, &omitted_secret)]);
        assert!(
            violations
                .iter()
                .any(|violation| violation.contains("silently omits `r2-secret-access-key`")),
            "{violations:?}"
        );
        let swapped = concat!(
            "jobs:\n",
            "  build:\n",
            "    steps:\n",
            "      - uses: ./.github/actions/cargo-cache\n",
            "      - if: always()\n",
            "        uses: ./.github/actions/sccache-stats\n",
            "      - if: success()\n",
            "        uses: ./.github/actions/cargo-cache-save\n",
        );
        let violations = cache_action_pairing_violations(&[(CI_WORKFLOW_DOC, swapped)]);
        assert!(
            violations
                .iter()
                .any(|violation| violation.contains("must precede cache stats")),
            "{violations:?}"
        );
    }

    #[test]
    fn ci_substring_filters_skip_comments_and_collect_all_matches() {
        let ci = concat!(
            "# $tests -match 'commented_stale'\n",
            "if ($a -match 'alpha_test') { }\n",
            "if ($a -match 'alpha_test' -or $b -match 'beta_test') { }\n",
            "& pkg.exe precise_test --ignored --exact\n",
            "if ($t -cmatch \"gamma_test\") { } # -match 'stale_test'\n",
            "if ($t -notmatch 'delta_test') { }\n",
            "if ($t -match) { }\n",
            "if ($plainOutput -match 'test result: ok.') { }\n",
            "if ($tests -match 'stale.*test') { }\n",
            "$s = \"a # b\"; if ($t -match 'epsilon_test') { }\n",
        );
        assert_eq!(
            ci_substring_filters(ci),
            vec![
                (2, "alpha_test".to_string()),
                (3, "alpha_test".to_string()),
                (3, "beta_test".to_string()),
                (5, "gamma_test".to_string()),
                (6, "delta_test".to_string()),
                (7, String::new()),
                (9, "stale.*test".to_string()),
                (10, "epsilon_test".to_string()),
            ]
        );
    }

    #[test]
    fn sparse_checkout_lists_cover_local_actions() {
        use super::ci_scan::sparse_checkout_violations;

        let resolve_none = |_: &str| None::<String>;
        let covered = concat!(
            "jobs:\n",
            "  package:\n",
            "    steps:\n",
            "      - uses: actions/checkout@v4\n",
            "        with:\n",
            "          sparse-checkout: |\n",
            "            assets/icons\n",
            "            \".github/actions/setup-wix\"\n",
            "      - uses: ./.github/actions/setup-wix\n",
        );
        assert!(
            sparse_checkout_violations(covered, ".github/workflows/ci.yml", &resolve_none)
                .is_empty()
        );
        let parent_covered = covered.replace("\".github/actions/setup-wix\"\n", "\".github\"\n");
        assert!(parent_covered.contains("./.github/actions/setup-wix"));
        assert!(!parent_covered.contains("\".github/actions/setup-wix\""));
        assert!(
            sparse_checkout_violations(&parent_covered, ".github/workflows/ci.yml", &resolve_none)
                .is_empty()
        );
        let missing = covered.replace("            \".github/actions/setup-wix\"\n", "");
        let violations =
            sparse_checkout_violations(&missing, ".github/workflows/ci.yml", &resolve_none);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].contains("package"), "{violations:?}");
        assert!(
            violations[0].contains(".github/actions/setup-wix"),
            "{violations:?}"
        );
        let bare_missing = missing.replace("- uses:", "uses:");
        let violations =
            sparse_checkout_violations(&bare_missing, ".github/workflows/ci.yml", &resolve_none);
        assert_eq!(violations.len(), 1, "{violations:?}");
        let flow_covered = concat!(
            "jobs:\n",
            "  package:\n",
            "    steps:\n",
            "      - uses: actions/checkout@v4\n",
            "        with:\n",
            "          sparse-checkout: [assets/icons, \".github/actions/setup-wix\"]\n",
            "      - uses: ./.github/actions/setup-wix\n",
        );
        assert!(
            sparse_checkout_violations(flow_covered, ".github/workflows/ci.yml", &resolve_none)
                .is_empty()
        );
        let four_space = concat!(
            "jobs:\n",
            "    package:\n",
            "      steps:\n",
            "        - uses: actions/checkout@v4\n",
            "          with:\n",
            "            sparse-checkout: |\n",
            "              assets/icons\n",
            "              .github/actions/setup-wix\n",
            "        - uses: ./.github/actions/setup-wix\n",
        );
        assert!(
            sparse_checkout_violations(four_space, ".github/workflows/ci.yml", &resolve_none)
                .is_empty()
        );
        let two_jobs = concat!(
            "jobs:\n",
            "  alpha:\n",
            "    steps:\n",
            "      - uses: actions/checkout@v4\n",
            "        with:\n",
            "          sparse-checkout: |\n",
            "            assets/icons\n",
            "      - uses: ./.github/actions/setup-wix\n",
            "  beta:\n",
            "    steps:\n",
            "      - uses: ./.github/actions/setup-wix\n",
        );
        let violations =
            sparse_checkout_violations(two_jobs, ".github/workflows/ci.yml", &resolve_none);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].contains("`alpha`"), "{violations:?}");
        let script_block = concat!(
            "jobs:\n",
            "  package:\n",
            "    steps:\n",
            "      - uses: actions/checkout@v4\n",
            "        with:\n",
            "          sparse-checkout: |\n",
            "            assets/icons\n",
            "      - run: |\n",
            "          echo \"uses: ./.github/actions/setup-wix\"\n",
        );
        assert!(
            sparse_checkout_violations(script_block, ".github/workflows/ci.yml", &resolve_none)
                .is_empty()
        );
        let resolve_nested = |local: &str| -> Option<String> {
            (local == ".github/actions/setup-wix")
                .then(|| "steps:\n  - uses: ./.github/actions/setup-nested\n".to_string())
        };
        let nested_violations =
            sparse_checkout_violations(covered, ".github/workflows/ci.yml", &resolve_nested);
        assert_eq!(nested_violations.len(), 1, "{nested_violations:?}");
        assert!(
            nested_violations[0].contains(".github/actions/setup-nested"),
            "{nested_violations:?}"
        );
        let full_checkout =
            "jobs:\n  package:\n    steps:\n      - uses: ./.github/actions/setup-wix\n";
        assert!(
            sparse_checkout_violations(full_checkout, ".github/workflows/ci.yml", &resolve_none)
                .is_empty()
        );
        assert_eq!(
            super::ci_scan::workflow_sparse_violations(std::path::Path::new(
                "definitely/missing/workflows"
            ))
            .expect("missing dir handled"),
            vec![".github/workflows is missing".to_string()]
        );
    }

    #[test]
    fn conditional_checkout_requires_matching_if_on_local_actions() {
        use super::ci_scan::sparse_checkout_violations;

        let resolve_none = |_: &str| None::<String>;
        let unguarded = concat!(
            "jobs:\n",
            "  deny:\n",
            "    steps:\n",
            "      - name: Checkout\n",
            "        if: needs.changes.outputs.docs_only != 'true'\n",
            "        uses: actions/checkout@v7\n",
            "      - name: Install Rust\n",
            "        uses: ./.github/actions/setup-ubuntu-rust\n",
            "        with:\n",
            "          enabled: ${{ needs.changes.outputs.docs_only != 'true' }}\n",
        );
        let violations =
            sparse_checkout_violations(unguarded, ".github/workflows/ci.yml", &resolve_none);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].contains("`deny`"), "{violations:?}");
        assert!(
            violations[0].contains(".github/actions/setup-ubuntu-rust"),
            "{violations:?}"
        );

        let guarded_before = concat!(
            "jobs:\n",
            "  deny:\n",
            "    steps:\n",
            "      - name: Checkout\n",
            "        if: needs.changes.outputs.docs_only != 'true'\n",
            "        uses: actions/checkout@v7\n",
            "      - name: Install Rust\n",
            "        if: needs.changes.outputs.docs_only != 'true'\n",
            "        uses: ./.github/actions/setup-ubuntu-rust\n",
        );
        assert!(
            sparse_checkout_violations(guarded_before, ".github/workflows/ci.yml", &resolve_none)
                .is_empty()
        );

        let guarded_after = concat!(
            "jobs:\n",
            "  deny:\n",
            "    steps:\n",
            "      - uses: actions/checkout@v7\n",
            "        if: needs.changes.outputs.docs_only != 'true'\n",
            "      - uses: ./.github/actions/setup-ubuntu-rust\n",
            "        if: needs.changes.outputs.docs_only != 'true' && runner.os == 'Linux'\n",
        );
        assert!(
            sparse_checkout_violations(guarded_after, ".github/workflows/ci.yml", &resolve_none)
                .is_empty()
        );

        let mismatched = concat!(
            "jobs:\n",
            "  deny:\n",
            "    steps:\n",
            "      - name: Checkout\n",
            "        if: needs.changes.outputs.docs_only != 'true'\n",
            "        uses: actions/checkout@v7\n",
            "      - name: Install Rust\n",
            "        if: always()\n",
            "        uses: ./.github/actions/setup-ubuntu-rust\n",
        );
        assert_eq!(
            sparse_checkout_violations(mismatched, ".github/workflows/ci.yml", &resolve_none).len(),
            1
        );
    }

    #[test]
    fn missing_gate_inputs_are_all_reported() {
        let temp = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp.path());
        std::fs::remove_file(temp.path().join(FORGE_WORKFLOW_DOC)).expect("remove forge");
        let err = check_hygiene_summary(temp.path()).expect_err("missing forge must fail");
        assert!(
            err.contains(&format!("{FORGE_WORKFLOW_DOC} is missing")),
            "{err}"
        );
        std::fs::remove_file(temp.path().join(CI_WORKFLOW_DOC)).expect("remove ci");
        std::fs::remove_file(temp.path().join(TESTING_DOC)).expect("remove testing doc");
        let err = check_hygiene_summary(temp.path()).expect_err("missing gate inputs must fail");
        assert!(err.contains(&format!("{TESTING_DOC} is missing")), "{err}");
        assert!(
            err.contains(&format!("{CI_WORKFLOW_DOC} is missing")),
            "{err}"
        );
    }

    #[test]
    fn xtask_binary_checksum_must_match_installer_pin() {
        let temp = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp.path());
        fs::write(temp.path().join("tools/xtask/CairnXtask.exe"), b"tampered")
            .expect("tamper binary");
        let err = check_hygiene_summary(temp.path()).expect_err("checksum drift must fail");
        assert!(err.contains("does not match pinned checksum"), "{err}");
        let temp = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp.path());
        fs::write(
            temp.path().join("scripts/install-xtask.ps1"),
            "# no checksum pin\n",
        )
        .expect("remove checksum pin");
        let err = check_hygiene_summary(temp.path()).expect_err("missing pin must fail");
        assert!(
            err.contains("missing 64-character lowercase SHA-256 pin"),
            "{err}"
        );
    }

    #[test]
    fn cairn_shared_guards_enforce_include_inventory_and_publish_false() {
        let temp = tempfile::tempdir().expect("tempdir");
        seed_valid_workspace(temp.path());
        fs::create_dir_all(temp.path().join("crates/cairn-shared")).expect("cairn-shared dir");
        fs::write(
            temp.path().join("crates/demo/src/lib.rs"),
            "include!(\"../../cairn-shared/unlisted.rs\");\n#[test]\n#[ignore = \"requires hardware device\"]\nfn hardware_round_trip() {}\n",
        )
        .expect("demo lib");
        let err = check_hygiene_summary(temp.path()).expect_err(
            "cairn-shared guards must fail on missing publish=false and unlisted include",
        );
        assert!(
            err.contains("uninventoried shared include `../../cairn-shared/unlisted.rs`"),
            "{err}"
        );
        assert!(
            err.contains("workspace publish must stay false while crates/cairn-shared sources are included textually"),
            "{err}"
        );
    }
}

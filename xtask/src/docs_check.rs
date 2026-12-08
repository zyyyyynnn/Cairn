// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Lightweight documentation gate: required pages exist and every Markdown relative link
//! resolves inside the workspace. External URLs and fragments are intentionally out of scope.

use std::fs;
use std::path::{Path, PathBuf};

const REQUIRED: &[&str] = &[
    "README.md",
    "README.en.md",
    "CONTRIBUTING.md",
    "SECURITY.md",
    "CODE_OF_CONDUCT.md",
    "CHANGELOG.md",
    "docs/SPEC.md",
    "docs/product/ui.md",
    "docs/product/search-syntax.md",
    "docs/product/brand.md",
    "docs/engineering/architecture.md",
    "docs/engineering/indexing.md",
    "docs/engineering/ipc-security.md",
    "docs/engineering/frontend.md",
    "docs/engineering/performance.md",
    "docs/engineering/release.md",
    "docs/engineering/testing.md",
    "docs/engineering/third-party-patches.md",
];

pub(crate) fn check_docs_summary(workspace: &Path) -> Result<String, String> {
    let mut files = Vec::new();
    collect_markdown(workspace, &mut files);
    files.sort();

    let mut broken = Vec::new();
    let mut relative_links = 0usize;
    for file in &files {
        let text =
            fs::read_to_string(file).map_err(|error| format!("{}: {error}", file.display()))?;
        for (line, target) in links_in(&text) {
            let Some(path) = resolve_link(workspace, file, &target) else {
                continue;
            };
            relative_links += 1;
            if !path.exists() {
                broken.push(format!(
                    "{}:{line} -> {target}",
                    file.strip_prefix(workspace).unwrap_or(file).display()
                ));
            }
        }
    }

    let missing: Vec<&str> = REQUIRED
        .iter()
        .copied()
        .filter(|path| !workspace.join(path).is_file())
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "required documentation is missing:\n  {}",
            missing.join("\n  ")
        ));
    }
    let parity_violations = error_code_parity_violations(workspace)?;
    if !parity_violations.is_empty() {
        return Err(format!(
            "{} unregistered protocol error code(s):\n  {}",
            parity_violations.len(),
            parity_violations.join("\n  ")
        ));
    }
    if !broken.is_empty() {
        return Err(format!(
            "{} broken relative link(s):\n  {}",
            broken.len(),
            broken.join("\n  ")
        ));
    }
    Ok(format!(
        "{} Markdown files, {} relative links valid",
        xtask::output::format_count(files.len()),
        xtask::output::format_count(relative_links)
    ))
}

fn collect_markdown(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if name.starts_with('.') || matches!(name.as_ref(), "target" | "node_modules" | "dist")
            {
                continue;
            }
            collect_markdown(&path, files);
        } else if name.ends_with(".md") {
            files.push(path);
        }
    }
}

fn links_in(text: &str) -> Vec<(usize, String)> {
    let mut links = Vec::new();
    let mut in_fence = false;
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut rest = line;
        while let Some(start) = rest.find("](") {
            let after = &rest[start + 2..];
            let Some(end) = after.find(')') else {
                break;
            };
            if let Some(target) = link_target(&after[..end]) {
                links.push((index + 1, target));
            }
            rest = &after[end + 1..];
        }
        if let Some(rest) = line.trim_start().strip_prefix('[')
            && let Some((_, target)) = rest.split_once("]: ")
            && let Some(target) = link_target(target)
        {
            links.push((index + 1, target));
        }
    }
    links
}

fn link_target(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let raw = raw
        .strip_prefix('<')
        .and_then(|value| value.split_once('>'))
        .map_or(raw, |(value, _)| value);
    let target = raw.split_whitespace().next()?.trim();
    if target.is_empty() || target.starts_with('#') {
        return None;
    }
    let lower = target.to_ascii_lowercase();
    if [
        "http://", "https://", "mailto:", "tel:", "data:", "file:", "ftp://",
    ]
    .iter()
    .any(|scheme| lower.starts_with(scheme))
    {
        return None;
    }
    let target = target.split(['#', '?']).next().unwrap_or(target);
    if target.is_empty() {
        return None;
    }
    Some(target.replace("%20", " "))
}

fn resolve_link(workspace: &Path, source: &Path, target: &str) -> Option<PathBuf> {
    if target.starts_with(['/', '\\']) {
        let target = target.trim_start_matches(['/', '\\']);
        return (!target.is_empty()).then(|| workspace.join(target));
    }
    if target.is_empty() {
        return None;
    }
    let base = source.parent().unwrap_or(workspace);
    Some(base.join(target))
}

fn collect_error_code_consts(
    items: &[syn::Item],
    codes: &mut std::collections::BTreeMap<String, u32>,
    violations: &mut Vec<String>,
) {
    for item in items {
        match item {
            syn::Item::Const(constant) if matches!(constant.vis, syn::Visibility::Public(_)) => {
                let name = constant.ident.to_string();
                if !name.starts_with("ERROR_CODE_") {
                    continue;
                }
                let parsed = match constant.expr.as_ref() {
                    syn::Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Int(lit),
                        ..
                    }) => lit.base10_parse::<u32>().ok(),
                    _ => None,
                };
                match parsed {
                    Some(value) => {
                        if codes.insert(name.clone(), value).is_some() {
                            violations.push(format!("duplicate {name} definition in message.rs"));
                        }
                    }
                    None => violations.push(format!(
                        "{name} in message.rs must have an integer literal value"
                    )),
                }
            }
            syn::Item::Mod(module) => {
                if let Some((_, inner)) = &module.content {
                    collect_error_code_consts(inner, codes, violations);
                }
            }
            _ => {}
        }
    }
}

fn error_code_parity_violations(workspace: &Path) -> Result<Vec<String>, String> {
    use std::collections::BTreeMap;

    let mut violations = Vec::new();
    let message_path = workspace.join("crates/cairn-protocol/src/message.rs");
    let message_text = fs::read_to_string(&message_path)
        .map_err(|error| format!("{}: {error}", message_path.display()))?;
    let parsed_message = syn::parse_file(&message_text)
        .map_err(|error| format!("{}: unable to parse Rust: {error}", message_path.display()))?;
    let mut codes: BTreeMap<String, u32> = BTreeMap::new();
    collect_error_code_consts(&parsed_message.items, &mut codes, &mut violations);

    let doc_path = workspace.join("docs/engineering/ipc-security.md");
    let doc_text = fs::read_to_string(&doc_path)
        .map_err(|error| format!("{}: {error}", doc_path.display()))?;
    let mut registered: BTreeMap<String, u32> = BTreeMap::new();
    let mut in_fence = false;
    for (line_idx, raw) in doc_text.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || !trimmed.starts_with('|') || !trimmed.contains("ERROR_CODE_") {
            continue;
        }
        let cells: Vec<&str> = trimmed
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cells.len() < 2 {
            violations.push(format!(
                "docs/engineering/ipc-security.md:{}: malformed ERROR_CODE_ table row",
                line_idx + 1
            ));
            continue;
        }
        let Ok(value) = cells[0].trim_matches('`').trim().parse::<u32>() else {
            violations.push(format!(
                "docs/engineering/ipc-security.md:{}: invalid numeric code `{}` in ERROR_CODE_ row",
                line_idx + 1,
                cells[0]
            ));
            continue;
        };
        let Some(name) = cells[1]
            .split('`')
            .nth(1)
            .filter(|name| name.starts_with("ERROR_CODE_"))
        else {
            violations.push(format!(
                "docs/engineering/ipc-security.md:{}: missing backticked `ERROR_CODE_*` name",
                line_idx + 1
            ));
            continue;
        };
        if registered.insert(name.to_string(), value).is_some() {
            violations.push(format!(
                "docs/engineering/ipc-security.md:{}: duplicate registration for {name}",
                line_idx + 1
            ));
        }
    }

    for (name, value) in &codes {
        match registered.get(name) {
            None => violations.push(format!(
                "{name} ({value}) is not registered in docs/engineering/ipc-security.md"
            )),
            Some(&doc_value) if doc_value != *value => violations.push(format!(
                "{name} is {value} in message.rs but {doc_value} in ipc-security.md"
            )),
            Some(_) => {}
        }
    }
    for name in registered.keys() {
        if !codes.contains_key(name) {
            violations.push(format!(
                "{name} is registered in ipc-security.md but missing from message.rs"
            ));
        }
    }
    Ok(violations)
}

#[cfg(test)]
mod tests {
    use super::{REQUIRED, check_docs_summary, links_in};

    fn seed_error_code_parity(workspace: &std::path::Path) {
        let message_path = workspace.join("crates/cairn-protocol/src/message.rs");
        std::fs::create_dir_all(message_path.parent().expect("parent")).expect("parent");
        std::fs::write(&message_path, "pub const ERROR_CODE_EXAMPLE: u32 = 400;\n")
            .expect("message");
        std::fs::write(
            workspace.join("docs/engineering/ipc-security.md"),
            "| 400 | `ERROR_CODE_EXAMPLE` |\n",
        )
        .expect("ipc security doc");
    }

    #[test]
    fn fenced_code_and_external_links_are_not_targets() {
        let text = "\
[ok](docs/SPEC.md)
```text
[ignored](missing.md)
```
[web](https://example.com)
[anchor](#section)
";
        assert_eq!(links_in(text), vec![(1, "docs/SPEC.md".to_string())]);
    }

    #[test]
    fn a_temp_workspace_reports_only_broken_relative_links() {
        let temp = tempfile::tempdir().expect("temp dir");
        for required in REQUIRED {
            let path = temp.path().join(required);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("parent");
            }
            std::fs::write(&path, "# page\n").expect("required page");
        }
        seed_error_code_parity(temp.path());
        std::fs::write(temp.path().join("README.md"), "[spec](docs/SPEC.md)\n").expect("readme");
        std::fs::write(
            temp.path().join("docs/engineering/architecture.md"),
            "[root-spec](/docs/SPEC.md)\n",
        )
        .expect("root-relative link");
        check_docs_summary(temp.path()).expect("valid relative and root-relative links");

        std::fs::write(temp.path().join("README.md"), "[gone](docs/missing.md)\n").expect("readme");
        let error = check_docs_summary(temp.path()).expect_err("the missing link must fail");
        assert!(error.contains("docs/missing.md"), "{error}");
    }

    #[test]
    fn root_relative_link_checks_from_workspace_root() {
        let temp = tempfile::tempdir().expect("temp dir");
        for required in REQUIRED {
            let path = temp.path().join(required);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("parent");
            }
            std::fs::write(&path, "# page\n").expect("required page");
        }
        seed_error_code_parity(temp.path());
        std::fs::write(
            temp.path().join("docs/engineering/architecture.md"),
            "[broken-root](/docs/engineering/not-there.md)\n",
        )
        .expect("broken root-relative link");
        let error =
            check_docs_summary(temp.path()).expect_err("broken root-relative link must fail");
        assert!(error.contains("/docs/engineering/not-there.md"), "{error}");
    }

    #[test]
    fn a_missing_required_page_fails() {
        let temp = tempfile::tempdir().expect("temp dir");
        std::fs::write(temp.path().join("README.md"), "# readme\n").expect("readme");
        let error = check_docs_summary(temp.path()).expect_err("required pages must exist");
        assert!(error.contains("docs/SPEC.md"), "{error}");
    }

    #[test]
    fn error_code_parity_parses_multiline_consts_backticked_codes_and_rejects_duplicates() {
        let temp = tempfile::tempdir().expect("temp dir");
        let message_path = temp.path().join("crates/cairn-protocol/src/message.rs");
        let doc_path = temp.path().join("docs/engineering/ipc-security.md");
        std::fs::create_dir_all(message_path.parent().expect("parent")).expect("parent");
        std::fs::create_dir_all(doc_path.parent().expect("parent")).expect("parent");

        std::fs::write(
            &message_path,
            "pub const ERROR_CODE_MULTI:\n    u32 = 400; // trailing comment\n",
        )
        .expect("write message");
        std::fs::write(&doc_path, "| `400` | `ERROR_CODE_MULTI` | desc |\n").expect("write doc");
        let violations = super::error_code_parity_violations(temp.path()).expect("parity");
        assert!(violations.is_empty(), "{violations:?}");

        std::fs::write(
            &doc_path,
            "| 400 | `ERROR_CODE_MULTI` | a |\n| 400 | `ERROR_CODE_MULTI` | b |\n",
        )
        .expect("write duplicate doc");
        let violations = super::error_code_parity_violations(temp.path()).expect("parity");
        assert!(
            violations.iter().any(|v| v.contains("duplicate")),
            "{violations:?}"
        );
    }
}

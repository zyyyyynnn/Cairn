// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::fs;
use std::path::{Component, Path};

use crate::gate_common::normalize_rel;
use xtask::versioning::{msi_version, read_toml};

const PRODUCT_VERSION_ALLOWED_PATHS: &[&str] = &[
    "CHANGELOG.md",
    "desktop/nsh.json",
    "crates/cairn-desktop/tests/fixtures/signed-latest.json",
];
const SKIPPED_DIRS: &[&str] = &[
    ".git",
    "target",
    "dist",
    ".codegraph",
    ".agents",
    "desktop/.nsh",
    "node_modules",
    "vendor",
    "docs/research",
    "scratch",
];
const TEXT_EXTENSIONS: &[&str] = &[
    "rs",
    "ts",
    "tsx",
    "toml",
    "md",
    "yml",
    "yaml",
    "json",
    "ftl",
    "txt",
    "manifest",
    "svg",
    "ps1",
    "psm1",
    "sh",
    "bat",
    "cmd",
    "xml",
    "wxs",
    "wxi",
    "props",
    "targets",
    "nuspec",
    "vsixmanifest",
];
const EXTERNAL_CONTEXT: &[&str] = &[
    "nsh",
    "tantivy",
    "wix",
    "rustsec",
    "quick-xml",
    "quick_xml",
    "lopdf",
    "serde",
    "tokio",
    "clap",
    "postcard",
    "zip",
    "semver",
    "rayon",
    "regex",
    "sha2",
    "memchr",
    "tracing",
    "thiserror",
    "crc32fast",
    "windows-service",
    "winresource",
    "chardetng",
    "encoding_rs",
    "actions/",
    "peter-evans/",
    "taiki-e/",
    "dtolnay/",
    "swatinem/",
    "dorny/",
    "actionlint",
    "zizmor",
    "tool install",
    "cargo-deny",
    "dependabot",
];

pub(crate) fn check_versions_summary(workspace: &Path) -> Result<String, String> {
    check_versions_inner(workspace).map(|(_, summary)| summary)
}

fn check_versions_inner(workspace: &Path) -> Result<(usize, String), String> {
    let path = workspace.join("desktop/nsh.json");
    let bytes = fs::read(&path)
        .map_err(|err| format!("desktop/nsh.json: cannot read updater manifest: {err}"))?;
    let manifest: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|err| format!("{}: {err}", path.display()))?;
    let version = manifest["version"]
        .as_str()
        .ok_or("desktop/nsh.json: missing product version")?;
    msi_version(version)?;
    let mut violations = Vec::new();
    let root = read_toml(&workspace.join("Cargo.toml"))?;
    if root
        .get("workspace")
        .and_then(|table| table.get("package"))
        .and_then(|package| package.get("version"))
        .is_some()
    {
        violations.push("Cargo.toml: keep the product version in desktop/nsh.json".into());
    }
    let members = check_member_manifests(workspace, &mut violations)?;
    let scanned = scan_version_literals(workspace, version, &mut violations)?;
    check_registry(workspace, &mut violations)?;
    check_updater_identity(workspace, &manifest, &mut violations)?;

    if !violations.is_empty() {
        return Err(format!(
            "{} version violation(s):\n  {}",
            violations.len(),
            violations.join("\n  ")
        ));
    }
    Ok((
        scanned,
        format!(
            "product {version}, {members} workspace members, {} files aligned",
            xtask::output::format_count(scanned)
        ),
    ))
}

fn check_member_manifests(workspace: &Path, violations: &mut Vec<String>) -> Result<usize, String> {
    let manifests = xtask::versioning::workspace_members(workspace)?;
    for manifest in &manifests {
        let rel = normalize_rel(workspace, manifest);
        if !manifest.is_file() {
            violations.push(format!("{rel}: workspace member manifest is missing"));
            continue;
        }
        let doc = read_toml(manifest)?;
        let package = doc
            .get("package")
            .ok_or_else(|| format!("{rel}: missing package"))?;
        let version = package.get("version");
        if rel.starts_with("desktop/ext/") {
            if version.and_then(toml::Value::as_str) != Some("0.0.0") {
                violations.push(format!(
                    "{rel}: NSH needs an explicit private package version of 0.0.0"
                ));
            }
        } else if version.is_some() {
            violations.push(format!("{rel}: omit the private package version"));
        }
        if package
            .get("publish")
            .and_then(|field| field.get("workspace"))
            .and_then(toml::Value::as_bool)
            != Some(true)
        {
            violations.push(format!(
                "{rel}: inherit the private workspace publish policy"
            ));
        }
    }
    Ok(manifests.len())
}

fn scan_version_literals(
    workspace: &Path,
    version: &str,
    violations: &mut Vec<String>,
) -> Result<usize, String> {
    scan_path(workspace, workspace, version, violations)
}

fn scan_path(
    workspace: &Path,
    path: &Path,
    version: &str,
    violations: &mut Vec<String>,
) -> Result<usize, String> {
    let rel = normalize_rel(workspace, path);
    let metadata =
        fs::symlink_metadata(path).map_err(|err| format!("{}: {err}", path.display()))?;
    if metadata.file_type().is_symlink() {
        return Ok(0);
    }
    if metadata.is_dir() {
        if SKIPPED_DIRS
            .iter()
            .any(|skipped| rel == *skipped || rel.starts_with(&format!("{skipped}/")))
            || path.file_name().is_some_and(|name| name == "target")
        {
            return Ok(0);
        }
        let mut scanned = 0;
        for entry in fs::read_dir(path).map_err(|err| format!("{}: {err}", path.display()))? {
            let entry = entry.map_err(|err| format!("{}: {err}", path.display()))?;
            scanned += scan_path(workspace, &entry.path(), version, violations)?;
        }
        return Ok(scanned);
    }
    if !metadata.is_file() {
        return Ok(0);
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if PRODUCT_VERSION_ALLOWED_PATHS.contains(&rel.as_str()) {
        return Ok(0);
    }
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    let text_extension = extension
        .as_deref()
        .is_some_and(|extension| TEXT_EXTENSIONS.contains(&extension));
    let version_file = matches!(name, "VERSION" | "version");
    if !text_extension && !version_file {
        return Ok(0);
    }
    let bytes = fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let text = match decode_text(&bytes) {
        Ok(text) => text,
        Err(err) if text_extension => {
            violations.push(format!("{rel}: unreadable text file: {err}"));
            return Ok(1);
        }
        Err(_) => return Ok(0),
    };
    if has_product_version(&text, version) {
        violations.push(format!(
            "{rel}: use desktop/nsh.json for product version `{version}`"
        ));
    }
    Ok(1usize)
}

fn decode_text(bytes: &[u8]) -> Result<String, String> {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        if !rest.len().is_multiple_of(2) {
            return Err("odd-length UTF-16LE input".to_string());
        }
        let units: Vec<u16> = (0..rest.len() / 2)
            .map(|index| u16::from_le_bytes([rest[index * 2], rest[index * 2 + 1]]))
            .collect();
        return String::from_utf16(&units).map_err(|err| err.to_string());
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        if !rest.len().is_multiple_of(2) {
            return Err("odd-length UTF-16BE input".to_string());
        }
        let units: Vec<u16> = (0..rest.len() / 2)
            .map(|index| u16::from_be_bytes([rest[index * 2], rest[index * 2 + 1]]))
            .collect();
        return String::from_utf16(&units).map_err(|err| err.to_string());
    }
    String::from_utf8(bytes.to_vec()).map_err(|err| err.to_string())
}

fn check_registry(workspace: &Path, violations: &mut Vec<String>) -> Result<(), String> {
    let path = workspace.join("docs/engineering/release.md");
    if !path.is_file() {
        return Ok(());
    }
    let text = fs::read_to_string(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    let mut section_level: Option<usize> = None;
    let mut found_section = false;
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if let Some((level, heading)) = parse_markdown_heading(trimmed) {
            if heading.contains("版本登记") {
                section_level = Some(level);
                found_section = true;
                continue;
            }
            if section_level.is_some_and(|active| level <= active) {
                section_level = None;
            }
            continue;
        }
        if section_level.is_none() || !trimmed.starts_with('|') {
            continue;
        }
        for token in line.split('`').skip(1).step_by(2) {
            let token = token.trim();
            if !is_registry_path(token)
                || token.contains(char::is_whitespace)
                || token.starts_with("//")
            {
                continue;
            }
            if Path::new(token)
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
            {
                violations.push(format!(
                    "{}:{}: version registry path `{token}` must stay inside the workspace",
                    path.display(),
                    index + 1
                ));
                continue;
            }
            if !workspace.join(token).exists() {
                violations.push(format!(
                    "{}:{}: version registry path `{token}` does not exist",
                    path.display(),
                    index + 1
                ));
            }
        }
    }
    if !found_section {
        violations.push(format!(
            "{}: missing `版本登记` section for version registry validation",
            path.display()
        ));
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct UpdaterIdentity {
    github: String,
    public_key: String,
    package_roots: Vec<String>,
}

fn string_literal(expr: &syn::Expr) -> Option<String> {
    match expr {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(value),
            ..
        }) => Some(value.value()),
        _ => None,
    }
}

fn string_array(expr: &syn::Expr) -> Option<Vec<String>> {
    let syn::Expr::Array(syn::ExprArray { elems, .. }) = expr else {
        return None;
    };
    elems.iter().map(string_literal).collect()
}

fn parse_updater_identity(text: &str) -> Result<UpdaterIdentity, String> {
    let file = syn::parse_file(text).map_err(|err| format!("cannot parse Rust: {err}"))?;
    let mut github = None;
    let mut public_key = None;
    let mut package_roots = None;
    for item in file.items {
        let syn::Item::Const(item) = item else {
            continue;
        };
        match item.ident.to_string().as_str() {
            "UPDATE_GITHUB_REPO" => github = string_literal(item.expr.as_ref()),
            "UPDATE_PUBLIC_KEY" => public_key = string_literal(item.expr.as_ref()),
            "UPDATE_PACKAGE_ROOTS" => package_roots = string_array(item.expr.as_ref()),
            _ => {}
        }
    }
    Ok(UpdaterIdentity {
        github: github.ok_or("UPDATE_GITHUB_REPO must be a string literal")?,
        public_key: public_key.ok_or("UPDATE_PUBLIC_KEY must be a string literal")?,
        package_roots: package_roots
            .ok_or("UPDATE_PACKAGE_ROOTS must be an array of string literals")?,
    })
}

fn check_updater_identity(
    workspace: &Path,
    manifest: &serde_json::Value,
    violations: &mut Vec<String>,
) -> Result<(), String> {
    let identity_path = workspace.join("crates/cairn-shared/identity.rs");
    if !identity_path.is_file() {
        violations.push("crates/cairn-shared/identity.rs: updater identity is missing".to_string());
        return Ok(());
    }
    let identity_text = fs::read_to_string(&identity_path)
        .map_err(|err| format!("{}: {err}", identity_path.display()))?;
    let identity = match parse_updater_identity(&identity_text) {
        Ok(identity) => identity,
        Err(reason) => {
            violations.push(format!("crates/cairn-shared/identity.rs: {reason}"));
            return Ok(());
        }
    };
    let rel = "desktop/nsh.json";
    let strings = |pointer: &str| manifest.pointer(pointer).and_then(|value| value.as_str());
    if manifest
        .pointer("/build")
        .and_then(serde_json::Value::as_u64)
        .is_none()
    {
        violations.push(format!("{rel}: updater build number is missing"));
    }
    let roots: Option<Vec<String>> = manifest
        .pointer("/updater/packages/roots")
        .and_then(|value| value.as_array())
        .and_then(|values| {
            values
                .iter()
                .map(|value| value.as_str().map(str::to_owned))
                .collect()
        });
    if roots.as_deref() != Some(identity.package_roots.as_slice()) {
        violations.push(format!(
            "{rel}: updater package roots must match UPDATE_PACKAGE_ROOTS"
        ));
    }
    for (pointer, expected, constant) in [
        (
            "/updater/github",
            identity.github.as_str(),
            "UPDATE_GITHUB_REPO",
        ),
        (
            "/updater/publicKey",
            identity.public_key.as_str(),
            "UPDATE_PUBLIC_KEY",
        ),
    ] {
        if strings(pointer) != Some(expected) {
            violations.push(format!(
                "{rel}: updater `{pointer}` must match `{constant}`"
            ));
        }
    }
    Ok(())
}

fn parse_markdown_heading(line: &str) -> Option<(usize, &str)> {
    let hashes = line.bytes().take_while(|byte| *byte == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = line[hashes..].strip_prefix(' ')?;
    Some((hashes, rest.trim()))
}

fn is_registry_path(token: &str) -> bool {
    token.contains('/')
        || [
            ".toml",
            ".lock",
            ".md",
            ".json",
            ".rs",
            ".manifest",
            ".wxs",
            ".wxi",
        ]
        .iter()
        .any(|extension| token.ends_with(extension))
}

fn has_product_version(text: &str, version: &str) -> bool {
    text.lines()
        .any(|line| contains_version_literal(line, version) && !external_context(line, version))
}

fn external_context(line: &str, version: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let mut start = 0;
    let mut found = false;
    while let Some(offset) = lower[start..].find(version) {
        found = true;
        let begin = start + offset;
        let prefix = &lower[..begin];
        let external = EXTERNAL_CONTEXT.iter().any(|term| {
            prefix.rfind(term).is_some_and(|position| {
                let between = &prefix[position + term.len()..];
                if term.ends_with('/') {
                    return true;
                }
                between.split_whitespace().all(dependency_suffix)
            })
        });
        if !external {
            return false;
        }
        start = begin + version.len();
    }
    found
}

fn dependency_suffix(word: &str) -> bool {
    let trimmed = word.trim_matches(|ch: char| {
        matches!(
            ch,
            '(' | ')' | '[' | ']' | ',' | ';' | ':' | '"' | '\'' | '`' | '=' | '.' | '/' | '\\'
        )
    });
    trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.starts_with('_')
        || trimmed.starts_with('@')
        || trimmed == "version"
        || trimmed == "v"
}

fn contains_version_literal(text: &str, version: &str) -> bool {
    let mut start = 0;
    while let Some(offset) = text[start..].find(version) {
        let begin = start + offset;
        let end = begin + version.len();
        let before = text[..begin].chars().next_back();
        let after = text[end..].chars().next();
        let before_ok = before.is_none_or(|ch| !(ch.is_ascii_digit() || ch == '.'));
        let after_ok = match after {
            None => true,
            Some(ch) if ch.is_ascii_digit() => false,
            Some('.') => text[end + 1..]
                .chars()
                .next()
                .is_none_or(|ch| !ch.is_ascii_digit()),
            Some(_) => true,
        };
        if before_ok && after_ok {
            return true;
        }
        start = end;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v() -> String {
        [1u64, 2, 3]
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(".")
    }

    const TEST_GITHUB: &str = "owner/repo";
    const TEST_PUBLIC_KEY: &str = "pubkey";
    const TEST_ROOTS: &[&str] = &["rootkey"];

    fn updater_manifest(version: &str, public_key: &str) -> String {
        serde_json::json!({
            "version": version,
            "build": 1,
            "updater": {
                "github": TEST_GITHUB,
                "publicKey": public_key,
                "packages": { "roots": TEST_ROOTS }
            }
        })
        .to_string()
    }

    fn updater_identity_source(public_key: &str, roots: &[&str]) -> String {
        let count = roots.len();
        let roots = roots
            .iter()
            .map(|root| format!("{root:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "pub const UPDATE_GITHUB_REPO: &str = {TEST_GITHUB:?};\n\
             pub const UPDATE_PUBLIC_KEY: &str = {public_key:?};\n\
             pub const UPDATE_PACKAGE_ROOTS: [&str; {count}] = [{roots}];\n"
        )
    }

    fn workspace(version: &str) -> tempfile::TempDir {
        let temp = tempfile::tempdir().expect("tempdir");
        fs::write(
            temp.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/demo\"]\n[workspace.package]\npublish = false\n",
        )
        .expect("root manifest");
        fs::create_dir_all(temp.path().join("crates/demo/src")).expect("crate dir");
        fs::write(
            temp.path().join("crates/demo/Cargo.toml"),
            "[package]\nname = \"demo\"\npublish.workspace = true\n",
        )
        .expect("member manifest");
        fs::create_dir_all(temp.path().join("desktop")).expect("desktop dir");
        fs::write(
            temp.path().join("desktop/nsh.json"),
            updater_manifest(version, TEST_PUBLIC_KEY),
        )
        .expect("nsh manifest");
        fs::create_dir_all(temp.path().join("crates/cairn-shared")).expect("shared dir");
        fs::write(
            temp.path().join("crates/cairn-shared/identity.rs"),
            updater_identity_source(TEST_PUBLIC_KEY, TEST_ROOTS),
        )
        .expect("identity");
        temp
    }

    #[test]
    fn private_library_can_omit_its_version_but_an_nsh_extension_cannot() {
        let temp = workspace("1.2.3");
        let root = temp.path();
        let private = "[package]\nname = \"helper\"\npublish.workspace = true\n";
        fs::write(root.join("crates/demo/Cargo.toml"), private).unwrap();
        check_versions_summary(root).unwrap();
        let manifest = root.join("Cargo.toml");
        let text = fs::read_to_string(&manifest).unwrap();
        fs::write(manifest, text.replace("crates/demo", "desktop/ext/demo")).unwrap();
        fs::create_dir_all(root.join("desktop/ext/demo")).unwrap();
        fs::write(root.join("desktop/ext/demo/Cargo.toml"), private).unwrap();
        let err = check_versions_summary(root).unwrap_err();
        assert!(err.contains("desktop/ext/demo/Cargo.toml"), "{err}");
    }

    #[test]
    fn only_the_application_manifest_defines_the_product_version() {
        let temp = workspace("1.2.3");
        let root = temp.path();
        for version in ["1.2.3", "1.2.4"] {
            fs::write(
                root.join("desktop/nsh.json"),
                updater_manifest(version, TEST_PUBLIC_KEY),
            )
            .unwrap();
            assert!(check_versions_summary(root).unwrap().contains(version));
        }
        let path = root.join("Cargo.toml");
        let manifest = fs::read_to_string(&path).unwrap();
        fs::write(path, format!("{manifest}version = \"1.2.3\"\n")).unwrap();
        assert!(
            check_versions_summary(root)
                .unwrap_err()
                .contains("Cargo.toml")
        );
    }

    #[test]
    fn the_product_manifest_and_changelog_can_name_the_version() {
        let temp = workspace("1.2.3");
        fs::write(temp.path().join("CHANGELOG.md"), "1.2.3\n").expect("changelog");
        check_versions_summary(temp.path()).expect("passes");
    }

    #[test]
    fn external_dependency_versions_do_not_match_product_context() {
        let temp = workspace("1.2.3");
        fs::write(
            temp.path().join("README.md"),
            "nsh-core 1.2.3\n10.2.3 and 1.2.30\n",
        )
        .expect("readme");
        check_versions_summary(temp.path()).expect("external versions pass");
    }

    #[test]
    fn sentence_period_and_longer_versions_are_handled() {
        let temp = workspace("1.2.3");
        fs::write(temp.path().join("README.md"), format!("Cairn v{}.\n", v())).expect("readme");
        let err = check_versions_summary(temp.path()).expect_err("sentence period fails");
        assert!(err.contains("README.md"), "{err}");

        let temp = workspace("1.2.3");
        fs::write(temp.path().join("README.md"), format!("Cairn v{}0\n", v())).expect("readme");
        check_versions_summary(temp.path()).expect("longer version passes");
    }

    #[test]
    fn github_templates_and_other_root_docs_are_scanned() {
        let temp = workspace("1.2.3");
        fs::create_dir_all(temp.path().join(".github/ISSUE_TEMPLATE")).expect("github");
        fs::write(
            temp.path().join(".github/ISSUE_TEMPLATE/bug_report.yml"),
            format!("placeholder: Cairn v{}\n", v()),
        )
        .expect("template");
        let err = check_versions_summary(temp.path()).expect_err("template fails");
        assert!(err.contains("bug_report.yml"), "{err}");

        let temp = workspace("1.2.3");
        fs::write(
            temp.path().join("CONTRIBUTING.md"),
            format!("Current version: {}\n", v()),
        )
        .expect("contributing");
        let err = check_versions_summary(temp.path()).expect_err("root doc fails");
        assert!(err.contains("CONTRIBUTING.md"), "{err}");
    }

    #[test]
    fn docs_research_and_scratch_are_excluded() {
        let temp = workspace("1.2.3");
        fs::create_dir_all(temp.path().join("docs/research")).expect("research");
        fs::create_dir_all(temp.path().join("scratch")).expect("scratch");
        fs::write(
            temp.path().join("docs/research/everything.md"),
            format!("Cairn v{}\n", v()),
        )
        .expect("research");
        fs::write(
            temp.path().join("scratch/notes.md"),
            format!("Cairn v{}\n", v()),
        )
        .expect("scratch");
        check_versions_summary(temp.path()).expect("research and scratch excluded");
    }

    #[test]
    fn utf16_text_is_scanned() {
        let temp = workspace("1.2.3");
        let units: Vec<u16> = format!("Cairn v{}\n", v()).encode_utf16().collect();
        let mut bytes = vec![0xFF, 0xFE];
        for unit in units {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        fs::write(temp.path().join("NOTES.md"), bytes).expect("utf16");
        let err = check_versions_summary(temp.path()).expect_err("utf16 scanned");
        assert!(err.contains("NOTES.md"), "{err}");
    }

    #[test]
    fn members_outside_crates_are_checked() {
        let temp = workspace("1.2.3");
        fs::write(
            temp.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/demo\", \"tools/tool\"]\n[workspace.package]\nversion = \"1.2.3\"\n",
        )
        .expect("root manifest");
        fs::create_dir_all(temp.path().join("tools/tool")).expect("tools");
        fs::write(
            temp.path().join("tools/tool/Cargo.toml"),
            "[package]\nname = \"tool\"\nversion = \"1.2.3\"\n",
        )
        .expect("member");
        let err = check_versions_summary(temp.path()).expect_err("outside member fails");
        assert!(err.contains("tools/tool/Cargo.toml"), "{err}");
    }

    #[test]
    fn multiline_structured_and_chinese_versions_are_detected() {
        let version = v();
        let cases = [
            (
                "release.yml",
                format!("product: Cairn\nversion: {version}\n"),
            ),
            (
                "package.json",
                format!("{{\n  \"name\": \"cairn-setup\",\n  \"version\": \"{version}\"\n}}\n"),
            ),
            ("metadata.json", format!("{{\"version\":\"{version}\"}}\n")),
            ("NOTES.md", format!("当前版本：{version}\n")),
            ("App.tsx", format!("<Text>Cairn {version}</Text>\n")),
            ("brand.ts", format!("export const version = '{version}';\n")),
            ("VERSION", format!("{version}\n")),
            ("installer.ps1", format!("# Cairn installer {version}\n")),
            ("RELEASE.md", format!("## {version}\n")),
        ];
        for (name, content) in cases {
            let temp = workspace(&version);
            fs::write(temp.path().join(name), content).expect("case file");
            let err = check_versions_summary(temp.path()).expect_err(name);
            assert!(err.contains(name), "{name}: {err}");
        }
    }

    #[test]
    fn only_an_adjacent_external_dependency_exempts_a_version() {
        let version = v();
        let temp = workspace(&version);
        for failing in [
            format!("NSH is the UI framework used by Cairn {version}\n"),
            format!("Cairn {version} uses nsh-core\n"),
            format!("Windows 11 23H2 (x64) / Cairn v{version}\n"),
        ] {
            fs::write(temp.path().join("README.md"), &failing).expect("readme");
            let err = check_versions_summary(temp.path()).expect_err("product copy must fail");
            assert!(err.contains("README.md"), "{failing}: {err}");
        }

        for passing in [
            format!("Cairn uses nsh-core {version}\n"),
            format!("Cairn uses nsh-core version {version}\n"),
        ] {
            fs::write(temp.path().join("README.md"), &passing).expect("readme");
            check_versions_summary(temp.path()).expect("adjacent external dependency");
        }
    }

    #[test]
    fn registry_paths_must_exist() {
        let temp = workspace("1.2.3");
        fs::create_dir_all(temp.path().join("docs/engineering")).expect("docs");
        fs::write(temp.path().join("crates/demo/src/lib.rs"), "").expect("lib");
        fs::write(
            temp.path().join("docs/engineering/release.md"),
            "## 1. 产物与构建\n\n| 产物 | 说明 |\n| --- | --- |\n| `SHA256SUMS.txt` | 输出至 `dist/` 与 `cairn.wxs` |\n\n\
             ## 3. 发布协调\n\n| 条件 | 动作 |\n| --- | --- |\n| 非空 | 在 `release/prepare` 维护 PR |\n\n\
             ### 4.1 版本登记\n\n| 标识 | 来源 |\n| --- | --- |\n| demo | `crates/demo/src/lib.rs` |\n",
        )
        .expect("registry");
        check_versions_summary(temp.path()).expect("registry passes without dist/ directory");

        fs::write(
            temp.path().join("docs/engineering/release.md"),
            "### 4.1 版本登记\n\n| 标识 | 来源 |\n| --- | --- |\n| demo | `crates/demo/src/missing.rs` |\n",
        )
        .expect("registry");
        let err = check_versions_summary(temp.path()).expect_err("missing registry path fails");
        assert!(err.contains("crates/demo/src/missing.rs"), "{err}");

        fs::write(
            temp.path().join("docs/engineering/release.md"),
            "### 4.1 版本登记\n\n| 标识 | 来源 |\n| --- | --- |\n| demo | `../outside.rs` |\n",
        )
        .expect("registry");
        let err = check_versions_summary(temp.path()).expect_err("escaping registry path fails");
        assert!(err.contains("must stay inside the workspace"), "{err}");

        fs::write(
            temp.path().join("docs/engineering/release.md"),
            "## 1. 产物与构建\n\n| 产物 | 说明 |\n| --- | --- |\n| `cairn.msi` | 安装包 |\n",
        )
        .expect("missing section");
        let err = check_versions_summary(temp.path()).expect_err("missing registry section fails");
        assert!(err.contains("missing `版本登记` section"), "{err}");
    }

    #[test]
    fn updater_identity_must_match_nsh_json() {
        let temp = workspace("1.2.3");
        check_versions_summary(temp.path()).expect("matching updater identity passes");

        fs::write(
            temp.path().join("desktop/nsh.json"),
            updater_manifest("1.2.3", "otherkey"),
        )
        .expect("nsh manifest");
        let err = check_versions_summary(temp.path()).expect_err("public key drift fails");
        assert!(err.contains("updater"), "{err}");

        fs::write(
            temp.path().join("desktop/nsh.json"),
            updater_manifest("1.2.invalid", TEST_PUBLIC_KEY),
        )
        .expect("nsh manifest");
        let err = check_versions_summary(temp.path()).expect_err("invalid product version fails");
        assert!(err.contains("MAJOR.MINOR.PATCH"), "{err}");

        fs::write(
            temp.path().join("desktop/nsh.json"),
            updater_manifest("1.2.3", TEST_PUBLIC_KEY),
        )
        .expect("nsh manifest");
        fs::write(
            temp.path().join("crates/cairn-shared/identity.rs"),
            updater_identity_source(TEST_PUBLIC_KEY, &["otherroot"]),
        )
        .expect("identity");
        let err = check_versions_summary(temp.path()).expect_err("root drift fails");
        assert!(err.contains("package roots"), "{err}");

        fs::write(
            temp.path().join("crates/cairn-shared/identity.rs"),
            "pub const UPDATE_PUBLIC_KEY: &str = \"pubkey\";\n",
        )
        .expect("malformed identity");
        let err = check_versions_summary(temp.path()).expect_err("malformed identity fails");
        assert!(err.contains("UPDATE_GITHUB_REPO"), "{err}");

        fs::write(
            temp.path().join("crates/cairn-shared/identity.rs"),
            updater_identity_source(TEST_PUBLIC_KEY, TEST_ROOTS),
        )
        .expect("identity");
        fs::remove_file(temp.path().join("desktop/nsh.json")).expect("remove manifest");
        let err = check_versions_summary(temp.path()).expect_err("missing manifest fails");
        assert!(err.contains("cannot read updater manifest"), "{err}");

        fs::write(
            temp.path().join("desktop/nsh.json"),
            updater_manifest("1.2.3", TEST_PUBLIC_KEY),
        )
        .expect("nsh manifest");
        fs::remove_file(temp.path().join("crates/cairn-shared/identity.rs"))
            .expect("remove identity");
        let err = check_versions_summary(temp.path()).expect_err("missing identity fails");
        assert!(err.contains("updater identity is missing"), "{err}");
    }
}

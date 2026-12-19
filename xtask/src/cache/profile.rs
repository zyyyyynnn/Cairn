// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub(crate) const R2_PREFIX: &str = "ci-cache";
pub(crate) const TARGET_PLATFORM: &str = "x86_64-pc-windows-msvc";
pub(crate) const ARCHIVE_FORMAT: &str = "tar-zstd-verified";
pub(crate) const SOURCE_ARCHIVE_SHARDS: [&str; 3] = ["meta", "src-a", "src-b"];
pub(crate) const SOURCE_SCOPE: &str = "all-features";
pub(crate) const SOURCE_SAVE_STATE: &str = "source_save";
const TARGET_LAYOUT: &str = "runner-temp-cargo";

pub(crate) const SOURCES_EXCLUDES: &[&str] = &[
    "registry/src/*/.github",
    "registry/src/*/*/.github",
    "git/checkouts/*/*/.github",
];

#[derive(Clone, Debug)]
pub(crate) struct NshProfile {
    pub(crate) generated: &'static str,
    pub(crate) host_profile: &'static str,
    pub(crate) cargo_profile: Option<&'static str>,
    pub(crate) scan_dirs: &'static [&'static str],
    pub(crate) scan_roots: &'static [&'static str],
}

#[derive(Clone, Debug)]
pub(crate) struct TargetProfile {
    pub(crate) target_dir: String,
    pub(crate) nsh: Option<NshProfile>,
    pub(crate) extra_excludes: Vec<String>,
    pub(crate) scan_roots: Vec<String>,
    pub(crate) scan_dirs: Vec<String>,
}

pub(crate) fn target_cache_profile(target_dir: &str) -> Result<TargetProfile, String> {
    let normalized = normalize_workspace_rel_path(target_dir, "target")?;
    let nsh = match normalized.as_str() {
        "desktop/target" => Some(NshProfile {
            generated: "desktop/.nsh/rust",
            host_profile: "debug",
            cargo_profile: Some(".github/nsh-fixture-cargo.toml"),
            scan_dirs: &["crates", "desktop/ext", "xtask"],
            scan_roots: &["assets/icons/cairn.ico"],
        }),
        "target/bindings" => Some(NshProfile {
            generated: "desktop/.nsh/rust-describe",
            host_profile: "describe",
            cargo_profile: None,
            scan_dirs: &["crates", "desktop/ext"],
            scan_roots: &[],
        }),
        _ => None,
    };
    let mut extra_excludes = Vec::new();
    let mut scan_roots = Vec::new();
    let scan_dirs = if let Some(profile) = &nsh {
        let host = format!("{normalized}/{}", profile.host_profile);
        extra_excludes.push(format!("{host}/build"));
        extra_excludes.push(format!("{host}/deps"));
        extra_excludes.push(format!("{host}/.fingerprint"));
        extra_excludes.push(format!("{host}/examples"));
        for other in ["release", "runner", "web", "web-dev", "describe"] {
            if other != profile.host_profile {
                extra_excludes.push(format!("{normalized}/{other}"));
            }
        }
        scan_roots.push("desktop/nsh.json".to_string());
        scan_roots.push("desktop/nsh.lock".to_string());
        scan_roots.push(format!("{}/Cargo.lock", profile.generated));
        scan_roots.extend(profile.scan_roots.iter().map(|root| (*root).to_string()));
        profile
            .scan_dirs
            .iter()
            .map(|dir| (*dir).to_string())
            .collect()
    } else {
        vec![
            "crates".to_string(),
            "xtask".to_string(),
            "assets".to_string(),
            "desktop".to_string(),
        ]
    };
    Ok(TargetProfile {
        target_dir: normalized,
        nsh,
        extra_excludes,
        scan_roots,
        scan_dirs,
    })
}

pub(crate) struct WorkspaceHashes {
    pub(crate) toolchain_hash: String,
    pub(crate) lock_hash: String,
    config_hashes: BTreeMap<String, String>,
    build_hash: String,
}

impl WorkspaceHashes {
    pub(crate) fn config_hash_for(&self, target_dir: Option<&str>) -> Option<String> {
        let normalized = normalize_workspace_rel_path(target_dir.unwrap_or(""), "target").ok()?;
        Some(
            self.config_hashes
                .get(&normalized)
                .cloned()
                .unwrap_or_else(|| self.build_hash.clone()),
        )
    }
}

pub(crate) fn compute_workspace_hashes(workspace: &Path) -> WorkspaceHashes {
    let toolchain_hash = hash_file_short(&workspace.join("rust-toolchain.toml"));
    let lock_hash = hash_file_short(&workspace.join("Cargo.lock"));
    let cargo_config_hash = hash_file_short(&workspace.join(".cargo/config.toml"));
    let config_hash = sha256_short(format!(
        "{toolchain_hash}:{cargo_config_hash}:{TARGET_LAYOUT}"
    ));
    let modules = hash_file_short(&workspace.join("desktop/nsh.lock"));
    let host = hash_file_short(&workspace.join("crates/cairn-host/Cargo.toml"));
    let compiler = hash_file_short(&workspace.join("scripts/install-forge.ps1"));
    let mut config_hashes = BTreeMap::new();
    for (dir, profile) in [
        (
            "desktop/target",
            NshProfile {
                generated: "desktop/.nsh/rust",
                host_profile: "debug",
                cargo_profile: Some(".github/nsh-fixture-cargo.toml"),
                scan_dirs: &[],
                scan_roots: &[],
            },
        ),
        (
            "target/bindings",
            NshProfile {
                generated: "desktop/.nsh/rust-describe",
                host_profile: "describe",
                cargo_profile: None,
                scan_dirs: &[],
                scan_roots: &[],
            },
        ),
    ] {
        let tuning = profile.cargo_profile.map_or_else(
            || "missing".to_string(),
            |path| hash_file_short(&workspace.join(path)),
        );
        let tuning = if profile.cargo_profile.is_some() {
            tuning
        } else {
            String::new()
        };
        let hash = sha256_short(format!(
            "{config_hash}:{modules}:{host}:{}:{}:{tuning}",
            profile.generated, profile.host_profile
        ));
        config_hashes.insert(dir.to_string(), hash);
    }
    let build_hash = sha256_short(format!("{config_hash}:{compiler}"));
    WorkspaceHashes {
        toolchain_hash,
        lock_hash,
        config_hashes,
        build_hash,
    }
}

pub(crate) fn normalize_workspace_rel_path(raw: &str, fallback: &str) -> Result<String, String> {
    let cleaned = raw.trim().replace('\\', "/");
    let cleaned = cleaned.trim_matches('/');
    if cleaned.is_empty() {
        return Ok(fallback.to_string());
    }
    if cleaned
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && cleaned.as_bytes().get(1) == Some(&b':')
        || cleaned.starts_with('/')
    {
        return Err(format!("Cache path must be workspace-relative: {raw}"));
    }
    let parts = cleaned
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>();
    if parts.is_empty() || parts.contains(&"..") {
        return Err(format!("Cache path must stay inside workspace: {raw}"));
    }
    Ok(parts.join("/"))
}

pub(crate) fn parse_workspace_rel_paths(
    raw: &str,
    primary_path: &str,
) -> Result<Vec<String>, String> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let mut seen = BTreeSet::new();
    if !primary_path.is_empty() {
        seen.insert(normalize_workspace_rel_path(primary_path, "")?);
    }
    let mut out = Vec::new();
    for token in raw.split([',', '\r', '\n']) {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        let normalized = normalize_workspace_rel_path(trimmed, "")?;
        if seen.insert(normalized.clone()) {
            out.push(normalized);
        }
    }
    Ok(out)
}

pub(crate) fn build_target_excludes(
    target_dir: &str,
    extra_target_paths: &[String],
    include_forge_tree: bool,
) -> Result<Vec<String>, String> {
    let profile = target_cache_profile(target_dir)?;
    let mut roots = vec![profile.target_dir.clone()];
    for rel in extra_target_paths {
        roots.push(normalize_workspace_rel_path(rel, "")?);
    }
    let mut seen = BTreeSet::new();
    let mut excludes = Vec::new();
    let mut push = |pattern: String| {
        if seen.insert(pattern.clone()) {
            excludes.push(pattern);
        }
    };
    push("*.pdb".to_string());
    for root in roots {
        push(format!("{root}/doc"));
        push(format!("{root}/tmp"));
        push(format!("{root}/nextest"));
        if !include_forge_tree {
            push(format!("{root}/forge"));
        }
        push(format!("{root}/incremental"));
        push(format!("{root}/*/incremental"));
        push(format!("{root}/*/*/incremental"));
        push(format!("{root}/.rustc_info.json"));
    }
    for extra in profile.extra_excludes {
        push(extra);
    }
    Ok(excludes)
}

pub(crate) fn sanitize_slot(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

pub(crate) fn parse_fallback_slots(raw: &str, primary_slot: &str) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }
    let mut seen = BTreeSet::new();
    seen.insert(primary_slot.to_string());
    let mut out = Vec::new();
    for token in raw.split(|ch: char| ch.is_whitespace() || ch == ',') {
        let slot = sanitize_slot(token);
        if !slot.is_empty() && seen.insert(slot.clone()) {
            out.push(slot);
        }
    }
    out
}

pub(crate) fn source_archive_keys(tier: &str) -> [String; 3] {
    SOURCE_ARCHIVE_SHARDS
        .map(|shard| format!("{R2_PREFIX}/sources/{tier}/windows-x64-{shard}.tar.zst"))
}

pub(crate) fn parse_toolchain_channel(workspace: &Path) -> Result<String, String> {
    let path = workspace.join("rust-toolchain.toml");
    let content = fs::read_to_string(&path)
        .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
    for line in content.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("channel") {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('=') {
                let rest = rest.trim_start();
                if let Some(rest) = rest.strip_prefix('"')
                    && let Some(end) = rest.find('"')
                {
                    return Ok(rest[..end].to_string());
                }
            }
        }
    }
    Err(format!(
        "Could not resolve toolchain channel from {}",
        path.display()
    ))
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    hex_lower(&digest)
}

pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

pub(crate) fn sha256_short(data: impl AsRef<[u8]>) -> String {
    let mut hash = sha256_hex(data.as_ref());
    hash.truncate(16);
    hash
}

pub(crate) fn hash_file_short(path: &Path) -> String {
    match fs::read(path) {
        Ok(bytes) => sha256_short(bytes),
        Err(_) => "missing".to_string(),
    }
}

pub(crate) fn resolve_rust_paths(
    workspace: &Path,
    runtime: &super::env::Runtime,
) -> Result<(std::path::PathBuf, std::path::PathBuf, String, String), String> {
    let home = runtime
        .get("USERPROFILE")
        .map(std::path::PathBuf::from)
        .or_else(|| runtime.get("HOME").map(std::path::PathBuf::from))
        .or_else(|| std::env::var_os("USERPROFILE").map(std::path::PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(std::path::PathBuf::from))
        .or_else(|| {
            std::env::var_os("HOMEDRIVE").and_then(|drive| {
                std::env::var_os("HOMEPATH").map(|path| std::path::PathBuf::from(drive).join(path))
            })
        })
        .ok_or_else(|| "Could not resolve home directory".to_string())?;
    let cargo_home = runtime
        .trimmed("CARGO_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".cargo"));
    let rustup_home = runtime
        .trimmed("RUSTUP_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".rustup"));
    let channel = parse_toolchain_channel(workspace)?;
    let toolchain_dir_name = format!("{channel}-{TARGET_PLATFORM}");
    Ok((cargo_home, rustup_home, channel, toolchain_dir_name))
}

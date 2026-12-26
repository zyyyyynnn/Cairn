// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::path::{Path, PathBuf};


pub fn workspace_root() -> PathBuf {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")
        .expect("CARGO_MANIFEST_DIR must be set when resolving workspace root");
    let mut dir = Path::new(&manifest_dir).to_path_buf();
    loop {
        let manifest = dir.join("Cargo.toml");
        if manifest.is_file()
            && std::fs::read_to_string(&manifest)
                .is_ok_and(|text| text.lines().any(|line| line.trim() == "[workspace]"))
        {
            return dir;
        }
        match dir.parent() {
            Some(parent) => dir = parent.to_path_buf(),
            None => panic!(
                "could not find a Cargo.toml containing [workspace] above CARGO_MANIFEST_DIR={manifest_dir}"
            ),
        }
    }
}

pub fn icon_path(root: &Path) -> PathBuf {
    root.join("assets").join("icons").join("cairn.ico")
}

pub fn configure_program(icon: &Path, helper: &Path) {
    if std::env::var("PROFILE").as_deref() == Ok("release")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo::rustc-link-arg-bins=/DEBUG:FULL");
        println!("cargo::rustc-link-arg-bins=/PDBALTPATH:%_PDB%");
    }
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", helper.display());
    println!("cargo:rerun-if-env-changed=CAIRN_EMBED_WINRES");
}

#[cfg(windows)]
pub fn should_embed_winres() -> bool {
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        return true;
    }
    std::env::var("CAIRN_EMBED_WINRES").ok().is_some_and(|v| {
        let trimmed = v.trim();
        !trimmed.is_empty() && trimmed != "0" && !trimmed.eq_ignore_ascii_case("false")
    })
}

#[cfg(windows)]
pub fn build_resource(
    icon: &Path,
    file_description: &str,
    original_filename: Option<&str>,
    company_name: Option<&str>,
) -> winresource::WindowsResource {
    let mut res = winresource::WindowsResource::new();
    assert!(icon.exists(), "missing application icon: {}", icon.display());
    let version = cairn_product::version();
    let numeric = version.split('.').fold(0u64, |value, part| {
        (value << 16) | u64::from(part.parse::<u16>().expect("numeric product version"))
    }) << 16;
    res.set("FileVersion", version);
    res.set("ProductVersion", version);
    res.set_version_info(winresource::VersionInfo::FILEVERSION, numeric);
    res.set_version_info(winresource::VersionInfo::PRODUCTVERSION, numeric);
    res.set_icon(icon.to_str().unwrap());
    res.set("FileDescription", file_description);
    res.set("ProductName", "Cairn");
    if let Some(company_name) = company_name {
        res.set("CompanyName", company_name);
    }
    if let Some(original_filename) = original_filename {
        res.set("OriginalFilename", original_filename);
    }
    res.set("LegalCopyright", "Copyright (c) 2026 Cairn Contributors");
    res
}

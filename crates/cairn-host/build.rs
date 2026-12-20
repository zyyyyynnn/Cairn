// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

include!("../../crates/cairn-shared/identity.rs");

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

const ENTRIES: &[&str] = &[
    #[cfg(feature = "app")]
    "App",
    #[cfg(feature = "setup")]
    "Setup",
];

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") || ENTRIES.is_empty() {
        return;
    }
    let desktop = Path::new("../../desktop");
    for input in [
        "src",
        "components",
        "lib",
        "ext",
        "theme.json",
        "nsh.json",
        "nsh.lock",
        "themes",
    ] {
        println!("cargo:rerun-if-changed={}", desktop.join(input).display());
    }
    println!("cargo:rerun-if-changed=../../crates/cairn-shared/identity.rs");
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(desktop.join("nsh.json")).expect("read desktop/nsh.json"),
    )
    .expect("parse desktop/nsh.json");
    assert_eq!(
        manifest["id"].as_str().expect("desktop application id"),
        APP_ID,
        "desktop/nsh.json and crates/cairn-shared/identity.rs must name the same application"
    );
    let version = env::var("CARGO_PKG_VERSION").expect("package version");
    assert_eq!(
        manifest["version"]
            .as_str()
            .expect("desktop application version"),
        version,
        "desktop/nsh.json version must match the workspace version"
    );
    assert!(
        manifest["build"].is_number(),
        "desktop/nsh.json must declare the shipped build number"
    );
    let updater = manifest["updater"].as_object().expect("updater config");
    let mut config = serde_json::Map::new();
    config.insert("id".into(), manifest["id"].clone());
    config.insert("version".into(), manifest["version"].clone());
    for key in ["name", "build"] {
        config.insert(key.into(), manifest[key].clone());
    }
    for key in ["github", "publicKey", "channels"] {
        if let Some(value) = updater.get(key) {
            config.insert(key.into(), value.clone());
        }
    }
    if let Some(packages) = updater.get("packages") {
        config.insert("packages".into(), packages.clone());
    }
    println!("cargo:rustc-env=CAIRN_APP_ID={APP_ID}");
    println!("cargo:rustc-env=CAIRN_SETUP_APP_ID={SETUP_APP_ID}");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    std::fs::write(
        out.join("nsh-updater.json"),
        serde_json::to_vec(&config).expect("serialize updater config"),
    )
    .expect("write nsh-updater.json");

    let cli = Command::new("nsh")
        .arg("--version")
        .output()
        .expect("install NSH 0.10.1 and add nsh to PATH");
    assert_eq!(
        String::from_utf8_lossy(&cli.stdout)
            .split_whitespace()
            .nth(1),
        Some("0.10.1"),
        "the NSH compiler and embedded QuickJS runtime must match"
    );
    for entry in ENTRIES {
        let source = format!("{entry}.tsx");
        println!("cargo:rerun-if-changed={}", desktop.join(&source).display());
        let status = Command::new("nsh")
            .env("CARGO", "forge")
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("FORGE_LTO")
            .env_remove("FORGE_LAZY_LIBS")
            .env_remove("RUSTC_WRAPPER")
            .env_remove("RUSTC_WORKSPACE_WRAPPER")
            .current_dir(desktop)
            .arg("build")
            .arg(&source)
            .arg("--release")
            .arg("--out")
            .arg(out.join(entry))
            .status()
            .expect("run nsh build");
        assert!(status.success(), "NSH failed to build {entry}.tsx");
    }
}

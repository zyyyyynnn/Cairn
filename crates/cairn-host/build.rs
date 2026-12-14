// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

include!("../../crates/cairn-shared/identity.rs");

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let desktop = Path::new("../../desktop");
    for input in [
        "App.tsx",
        "Setup.tsx",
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
    println!("cargo:rustc-env=CAIRN_APP_ID={APP_ID}");
    println!("cargo:rustc-env=CAIRN_SETUP_APP_ID={SETUP_APP_ID}");

    let cli = Command::new("nsh")
        .arg("--version")
        .output()
        .expect("install NSH 0.9.0 and add nsh to PATH");
    assert_eq!(
        String::from_utf8_lossy(&cli.stdout)
            .split_whitespace()
            .nth(1),
        Some("0.9.0"),
        "the NSH compiler and embedded QuickJS runtime must match"
    );
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for entry in ["App", "Setup"] {
        let status = Command::new("nsh")
            .current_dir(desktop)
            .arg("build")
            .arg(format!("{entry}.tsx"))
            .arg("--release")
            .arg("--out")
            .arg(out.join(entry))
            .status()
            .expect("run nsh build");
        assert!(status.success(), "NSH failed to build {entry}.tsx");
    }
}

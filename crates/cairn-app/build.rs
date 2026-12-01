// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::path::Path;

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let root = Path::new(&manifest_dir).parent().unwrap().parent().unwrap();
    let icon_path = root.join("assets").join("icons").join("cairn.ico");
    println!("cargo:rerun-if-changed={}", icon_path.display());
    println!("cargo:rerun-if-changed=build.rs");

    if std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows" {
        assert!(
            icon_path.exists(),
            "missing application icon: {}",
            icon_path.display()
        );
        let mut res = winresource::WindowsResource::new();
        res.set_icon(icon_path.to_str().unwrap());
        res.set("FileDescription", "Cairn");
        res.set("ProductName", "Cairn");
        res.set("CompanyName", "Cairn Contributors");
        res.set("OriginalFilename", "Cairn.exe");
        res.set("LegalCopyright", "Copyright (c) 2026 Cairn Contributors");
        if let Err(e) = res.compile() {
            eprintln!("cargo:warning=Failed to compile Windows resource: {e}");
        }
    }
}

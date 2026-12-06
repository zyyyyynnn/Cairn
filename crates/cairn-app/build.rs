// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::path::Path;

#[cfg(windows)]
fn should_embed_winres() -> bool {
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        return true;
    }
    std::env::var("CAIRN_EMBED_WINRES").ok().is_some_and(|v| {
        let trimmed = v.trim();
        !trimmed.is_empty() && trimmed != "0" && !trimmed.eq_ignore_ascii_case("false")
    })
}

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let root = Path::new(&manifest_dir).parent().unwrap().parent().unwrap();
    let icon_path = root.join("assets").join("icons").join("cairn.ico");
    println!("cargo:rerun-if-changed={}", icon_path.display());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CAIRN_EMBED_WINRES");

    #[cfg(windows)]
    if should_embed_winres()
        && std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows"
    {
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
            panic!("failed to compile the Windows resource: {e}");
        }
    }
}

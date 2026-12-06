// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::env;
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;
#[cfg(windows)]
use std::process::Command;

#[cfg(windows)]
fn should_embed_winres() -> bool {
    if env::var("PROFILE").as_deref() == Ok("release") {
        return true;
    }
    env::var("CAIRN_EMBED_WINRES").ok().is_some_and(|v| {
        let trimmed = v.trim();
        !trimmed.is_empty() && trimmed != "0" && !trimmed.eq_ignore_ascii_case("false")
    })
}

fn main() {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let root_dir = Path::new(&manifest_dir).parent().unwrap().parent().unwrap();
    let icon_path = root_dir.join("assets").join("icons").join("cairn.ico");
    println!("cargo:rerun-if-changed={}", icon_path.display());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CAIRN_EMBED_WINRES");

    #[cfg(windows)]
    if should_embed_winres() && env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows" {
        let out_dir = env::var("OUT_DIR").unwrap_or_default();
        let rc_path = Path::new(&out_dir).join("CairnService.rc");
        let res_path = Path::new(&out_dir).join("CairnService.res");

        let mut res = winresource::WindowsResource::new();
        if icon_path.exists() {
            res.set_icon(icon_path.to_str().unwrap());
        }
        res.set("FileDescription", "Cairn Service");
        res.set("ProductName", "Cairn");
        res.set("CompanyName", "Cairn Contributors");
        res.set("OriginalFilename", "CairnService.exe");
        res.set("LegalCopyright", "Copyright (c) 2026 Cairn Contributors");

        if let Err(e) = res.write_resource_file(&rc_path) {
            panic!("failed to write the CairnService resource file: {e}");
        }

        let rc_exe = find_rc_exe().unwrap_or_else(|| PathBuf::from("rc.exe"));
        let status = Command::new(&rc_exe)
            .arg(format!("/fo{}", res_path.display()))
            .arg(&rc_path)
            .status();

        match status {
            Ok(s) if s.success() => {
                println!(
                    "cargo:rustc-link-arg-bin=CairnService={}",
                    res_path.display()
                );
            }
            Ok(s) => {
                panic!("rc.exe failed with exit code: {:?}", s.code());
            }
            Err(e) => {
                panic!("failed to run rc.exe: {e}");
            }
        }
    }
}

#[cfg(windows)]
fn find_rc_exe() -> Option<PathBuf> {
    let roots = [
        r"C:\Program Files (x86)\Windows Kits\10\bin",
        r"C:\Program Files\Windows Kits\10\bin",
    ];
    for root in &roots {
        if let Ok(entries) = std::fs::read_dir(root) {
            let mut versions: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_dir() && p.join("x64").join("rc.exe").exists())
                .collect();
            versions.sort();
            if let Some(latest) = versions.pop() {
                return Some(latest.join("x64").join("rc.exe"));
            }
        }
    }
    None
}

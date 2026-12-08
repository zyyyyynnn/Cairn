// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

include!("../../crates/shared/build_winres.rs");
include!("../../crates/shared/identity.rs");

fn main() {
    let root = workspace_root();
    let icon = icon_path(&root);
    emit_rerun_directives(&icon, &root.join("crates/shared/build_winres.rs"));
    println!(
        "cargo:rerun-if-changed={}",
        root.join("crates/shared/identity.rs").display()
    );

    #[cfg(windows)]
    if should_embed_winres()
        && std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows"
    {
        let out_dir = std::env::var("OUT_DIR").unwrap_or_default();
        let rc_path = Path::new(&out_dir).join("CairnService.rc");
        let res_path = Path::new(&out_dir).join("CairnService.res");

        let res = build_resource(
            &icon,
            "Cairn Service",
            Some(SERVICE_EXE_NAME),
            Some("Cairn Contributors"),
        );
        if let Err(e) = res.write_resource_file(&rc_path) {
            panic!("failed to write the CairnService resource file: {e}");
        }

        let rc_exe = find_rc_exe().unwrap_or_else(|| PathBuf::from("rc.exe"));
        let status = std::process::Command::new(&rc_exe)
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

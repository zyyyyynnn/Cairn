// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

include!("../../crates/cairn-shared/build_winres.rs");
include!("../../crates/cairn-shared/identity.rs");

fn main() {
    let root = workspace_root();
    let icon = icon_path(&root);
    emit_rerun_directives(&icon, &root.join("crates/cairn-shared/build_winres.rs"));
    println!(
        "cargo:rerun-if-changed={}",
        root.join("crates/cairn-shared/identity.rs").display()
    );
    println!("cargo:rerun-if-env-changed=RC");
    println!("cargo:rerun-if-env-changed=WindowsSdkVerBinPath");
    println!("cargo:rerun-if-env-changed=WindowsSdkDir");

    #[cfg(windows)]
    if should_embed_winres()
        && std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows"
    {
        let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR must be set by Cargo");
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
    if let Ok(rc) = std::env::var("RC")
        && !rc.is_empty()
    {
        return Some(PathBuf::from(rc));
    }
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => "x64",
    };
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(path) = std::env::var("WindowsSdkVerBinPath")
        && !path.is_empty()
    {
        roots.push(PathBuf::from(path));
    }
    if let Ok(path) = std::env::var("WindowsSdkDir")
        && !path.is_empty()
    {
        roots.push(PathBuf::from(path).join("bin"));
    }
    roots.push(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"));
    roots.push(PathBuf::from(r"C:\Program Files\Windows Kits\10\bin"));
    for root in &roots {
        let direct = root.join(arch).join("rc.exe");
        if direct.exists() {
            return Some(direct);
        }
        if let Ok(entries) = std::fs::read_dir(root) {
            let mut versions: Vec<(Vec<u64>, PathBuf)> = entries
                .filter_map(std::result::Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.is_dir() && path.join(arch).join("rc.exe").exists())
                .filter_map(|path| {
                    let key = path
                        .file_name()?
                        .to_string_lossy()
                        .split('.')
                        .map(str::parse::<u64>)
                        .collect::<Result<Vec<u64>, _>>()
                        .ok()?;
                    Some((key, path))
                })
                .collect();
            versions.sort_by(|a, b| a.0.cmp(&b.0));
            if let Some((_, latest)) = versions.pop() {
                return Some(latest.join(arch).join("rc.exe"));
            }
        }
    }
    None
}

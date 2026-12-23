// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;

pub(super) fn staging_entries(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .expect("read output directory")
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with(".cairn-package-"))
        .collect()
}

fn msi_summary_template(msi: &Path) -> String {
    const SCRIPT: &str = "$installer = New-Object -ComObject WindowsInstaller.Installer; \
            $si = $installer.GetType().InvokeMember('SummaryInformation','GetProperty',$null,$installer,@($env:CAIRN_MSI,0)); \
            $si.GetType().InvokeMember('Property','GetProperty',$null,$si,@(7))";
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("CAIRN_MSI", msi)
        .output()
        .expect("start PowerShell to read the MSI summary");
    assert!(
        output.status.success(),
        "reading the MSI summary failed:\n{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

pub(super) fn sha256_digest(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    cairn_setup::encode_lower_hex(&Sha256::digest(data))
}

pub(super) fn check(dist: &Path, bin_dir: &Path) {
    let temp_dir = tempfile::tempdir().expect("verification directory");
    for name in RELEASE_ARTIFACTS {
        assert!(
            dist.join(name).is_file(),
            "packaging did not produce {name}"
        );
    }
    assert!(
        staging_entries(dist).is_empty(),
        "staging directories were left behind: {:?}",
        staging_entries(dist)
    );
    let msi_path = dist.join(MSI_NAME);
    let setup_path = dist.join(SETUP_EXE_NAME);
    let sums = fs::read_to_string(dist.join(SHA256SUMS_NAME)).expect("read checksums");
    assert_eq!(sums.lines().count(), RELEASE_ARTIFACTS.len() - 1);
    for name in RELEASE_ARTIFACTS {
        if name != SHA256SUMS_NAME {
            assert!(
                sums.lines()
                    .any(|line| line.ends_with(&format!("  {name}"))),
                "checksum manifest is missing {name}"
            );
        }
    }

    let wix = wix_executable();

    let mut validate = Command::new(&wix);
    validate
        .args(["msi", "validate", "-acceptEula", "wix7"])
        .arg(&msi_path);
    run_command(&mut validate, "WiX MSI validation").expect("MSI must pass `wix msi validate`");

    let extracted_msi = temp_dir.path().join("payload.msi");
    cairn_setup::payload::extract_payload(&setup_path, &extracted_msi)
        .expect("extract setup payload");
    assert_eq!(
        sha256_digest(&fs::read(&extracted_msi).expect("read extracted MSI")),
        sha256_digest(&fs::read(&msi_path).expect("read built MSI")),
        "the MSI inside CairnSetup.exe differs from cairn.msi"
    );

    let guard = bin_dir.join(GUARD_NAME);
    let bad = Command::new(&guard)
        .args([
            "--install-dir",
            r"C:\Users\Public\Cairn",
            "--program-files",
            r"C:\Program Files",
        ])
        .output()
        .expect("run install guard");
    assert!(
        !bad.status.success(),
        "the guard accepted a user-writable folder"
    );
    let bad_stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(
        bad_stderr.contains("path_outside_program_files"),
        "unexpected guard stderr for rejected path: {bad_stderr}"
    );
    let program_files =
        std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into());
    let good = Command::new(&guard)
        .arg("--install-dir")
        .arg(Path::new(&program_files).join("Cairn"))
        .arg("--program-files")
        .arg(&program_files)
        .output()
        .expect("run install guard");
    assert!(
        good.status.success(),
        "the guard rejected Program Files: {}",
        String::from_utf8_lossy(&good.stderr)
    );

    let setup_bytes = fs::read(&setup_path).expect("read setup executable");
    let setup_text = String::from_utf8_lossy(&setup_bytes);
    assert!(
        setup_text.contains("requireAdministrator"),
        "CairnSetup.exe does not request elevation"
    );
    assert!(
        setup_text.contains("PerMonitorV2"),
        "CairnSetup.exe does not declare per-monitor DPI awareness"
    );
    let guard_bytes = fs::read(&guard).expect("read install guard executable");
    assert!(
        !String::from_utf8_lossy(&guard_bytes).contains("requireAdministrator"),
        "CairnInstallGuard.exe must not embed requireAdministrator"
    );

    let decompiled_path = temp_dir.path().join("decompiled.wxs");
    let mut decompile = Command::new(&wix);
    decompile
        .args(["msi", "decompile", "-acceptEula", "wix7"])
        .arg(&msi_path)
        .arg("-o")
        .arg(&decompiled_path);
    run_command(&mut decompile, "WiX MSI decompilation")
        .expect("MSI must be decompilable with `wix msi decompile`");
    let decompiled = fs::read_to_string(&decompiled_path).expect("read decompiled MSI");

    assert!(decompiled.contains("<ServiceInstall"));
    assert!(decompiled.contains("<ServiceControl"));
    assert!(decompiled.contains("Start=\"auto\""));
    assert!(
        decompiled.contains("Start=\"install\"") && decompiled.contains("Account=\"LocalSystem\"")
    );
    assert!(decompiled.contains("GrantInteractiveServiceStart"));
    assert!(decompiled.contains("ValidateInstallFolder"));
    assert!(decompiled.contains("CairnInstallGuard"));
    assert!(decompiled.contains("Wix4ServiceConfig"));
    assert!(decompiled.contains("Directory=\"DesktopFolder\""));
    assert!(decompiled.contains("Directory=\"ApplicationProgramsFolder\""));
    assert!(decompiled.contains("ARPSYSTEMCOMPONENT"));
    assert!(decompiled.contains("CairnUninstall.exe"));
    assert!(decompiled.contains("UninstallString"));
    assert!(decompiled.contains("QuietUninstallString"));
    assert!(decompiled.contains("<Environment"));
    assert!(
        decompiled.contains("ForceDeleteOnUninstall") || decompiled.contains("RemoveRegistryKey")
    );
    assert!(decompiled.contains("Root=\"HKLM\""));
    assert!(!decompiled.contains("Root=\"HKCU\""));
    let x64_components = decompiled.matches("Bitness=\"always64\"").count();
    assert!(
        x64_components >= 7,
        "expected every component to be x64, found {x64_components} always64 components"
    );

    let summary = msi_summary_template(&msi_path);
    assert!(
        summary.starts_with("x64"),
        "MSI summary template must target x64, got {summary:?}"
    );
}

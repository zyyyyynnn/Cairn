// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;

#[test]
fn the_install_guard_command_keeps_quoted_paths_parseable() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("cairn.wxs");
    generate_wix_template(&path).expect("generate WXS");
    let wxs = fs::read_to_string(&path).expect("read WXS");
    assert!(wxs.contains(r#"--install-dir &quot;[INSTALLFOLDER]/&quot;"#));
    assert!(wxs.contains(r#"--program-files &quot;[ProgramFiles64Folder]/&quot;"#));
}

#[test]
fn the_msi_replaces_an_equal_version() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("cairn.wxs");
    generate_wix_template(&path).expect("generate WXS");
    let wxs = fs::read_to_string(&path).expect("read WXS");
    assert!(wxs.contains(r#"AllowSameVersionUpgrades="yes""#));
}

fn generated_wxs() -> String {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("cairn.wxs");
    generate_wix_template(&path).expect("generate WXS");
    fs::read_to_string(&path).expect("read WXS")
}

fn attribute_values<'a>(wxs: &'a str, element: &str, attribute: &str) -> Vec<&'a str> {
    let prefix = format!("<{element} ");
    let marker = format!("{attribute}=\"");
    wxs.lines()
        .filter_map(|line| {
            let line = line.trim();
            if !line.starts_with(&prefix) {
                return None;
            }
            let start = line.find(&marker)? + marker.len();
            let rest = &line[start..];
            let end = rest.find('"')?;
            Some(&rest[..end])
        })
        .collect()
}

#[test]
fn the_msi_file_set_is_the_product_manifest_without_the_setup_bootstrap() {
    let wxs = generated_wxs();
    let mut sources = attribute_values(&wxs, "File", "Source");
    sources.sort_unstable();

    let mut expected: Vec<&str> = cairn_setup::PRODUCT_FILES.to_vec();
    expected.retain(|name| *name != SETUP_EXE_NAME);
    expected.sort_unstable();

    assert_eq!(
        sources, expected,
        "a product binary must not be packaged without its MSI file entry"
    );
}

#[test]
fn every_generated_component_is_referenced_by_the_feature() {
    let wxs = generated_wxs();
    let components = attribute_values(&wxs, "Component", "Id");
    let refs = attribute_values(&wxs, "ComponentRef", "Id");
    for component in &components {
        assert!(
            refs.contains(component),
            "component {component} is not referenced by the feature"
        );
    }
    assert!(
        components.contains(&"CairnUninstallerComponent"),
        "the Apps & features component must be generated from the manifest"
    );
}

#[test]
fn the_msi_writes_the_registration_keys_the_setup_reads() {
    let wxs = generated_wxs();
    for key in [
        cairn_setup::ARP_REGISTRY_KEY,
        cairn_setup::PRODUCT_REGISTRY_KEY,
    ] {
        assert!(
            wxs.contains(&format!("Key=\"{key}\"")),
            "the MSI must register `{key}`"
        );
    }
}

#[test]
fn a_product_file_without_a_component_cannot_be_packaged() {
    for name in cairn_setup::PRODUCT_FILES {
        let placement = msi_placement(name, "CairnService");
        assert!(
            placement.is_ok(),
            "every manifest entry must have an MSI placement: {name}"
        );
    }
    match msi_placement("CairnSidecar.exe", "CairnService") {
        Err(error) => assert!(
            error.contains("CairnSidecar.exe"),
            "the refusal must name the file: {error}"
        ),
        Ok(_) => panic!("an unknown product file must not be packaged"),
    }
}

fn write_fake_binaries(bin_dir: &Path) {
    fs::create_dir_all(bin_dir).expect("create bin dir");
    for name in package_binaries() {
        fs::write(bin_dir.join(name), b"MZ fake binary").expect("write fake binary");
    }
}

fn fake_mt(dir: &Path) -> PathBuf {
    let path = dir.join("fake-mt.cmd");
    let script = ["@echo off", "exit /b 0", ""].join("\r\n");
    fs::write(&path, script).expect("write fake mt");
    path
}

fn staging_entries(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .expect("read output directory")
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with(".cairn-package-"))
        .collect()
}

fn write_old_release(dist: &Path) -> (Vec<u8>, Vec<u8>) {
    fs::create_dir_all(dist).expect("create dist");
    let old_msi = b"previous MSI".to_vec();
    let old_setup = b"previous CairnSetup.exe".to_vec();
    fs::write(dist.join(MSI_NAME), &old_msi).expect("write old MSI");
    fs::write(dist.join(SETUP_EXE_NAME), &old_setup).expect("write old setup");
    (old_msi, old_setup)
}

fn assert_old_release(dist: &Path, old_msi: &[u8], old_setup: &[u8]) {
    assert_eq!(
        fs::read(dist.join(MSI_NAME)).expect("old MSI must still exist"),
        old_msi,
        "a failed package run must not delete or replace the previous MSI"
    );
    assert_eq!(
        fs::read(dist.join(SETUP_EXE_NAME)).expect("old setup must still exist"),
        old_setup,
        "a failed package run must not delete or replace the previous setup"
    );
    assert!(
        staging_entries(dist).is_empty(),
        "staging directories must be removed after a failure: {:?}",
        staging_entries(dist)
    );
}

#[test]
fn missing_wix_returns_error_and_preserves_the_previous_release() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let bin_dir = temp_dir.path().join("bin");
    write_fake_binaries(&bin_dir);

    let dist = temp_dir.path().join("dist");
    let (old_msi, old_setup) = write_old_release(&dist);

    let err = run_package_with(
        &dist,
        &bin_dir,
        Path::new("cairn-wix-does-not-exist.exe"),
        Path::new("mt.exe"),
        None,
        &signing::SigningConfig::off(),
    )
    .expect_err("packaging must fail when WiX is unavailable");

    assert!(err.to_string().contains("WiX"), "unexpected error: {err}");
    assert_old_release(&dist, &old_msi, &old_setup);
}

#[test]
fn failed_builds_preserve_the_previous_release() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let bin_dir = temp_dir.path().join("bin");
    write_fake_binaries(&bin_dir);

    let args_log = temp_dir.path().join("wix-args.txt");
    let fake_wix = temp_dir.path().join("fake-wix.cmd");
    let mut lines = wix_probe("7.0.1", "WixToolset.Util.wixext 7.0.1", 0);
    lines.push(format!("echo %* > \"{}\"", args_log.display()));
    lines.push("echo simulated WiX build failure 1>&2".to_string());
    lines.push("exit /b 1".to_string());
    fs::write(&fake_wix, lines.join("\r\n")).expect("write fake WiX");

    let dist = temp_dir.path().join("dist");
    let (old_msi, old_setup) = write_old_release(&dist);

    let err = run_package_with(
        &dist,
        &bin_dir,
        &fake_wix,
        &fake_mt(temp_dir.path()),
        Some("none"),
        &signing::SigningConfig::off(),
    )
    .expect_err("a failing WiX build must fail packaging");

    assert!(
        err.to_string().contains("WiX MSI build"),
        "unexpected error: {err}"
    );
    let recorded_args = fs::read_to_string(&args_log).expect("read recorded wix args");
    assert!(
        recorded_args.contains("-acceptEula wix7"),
        "expected `-acceptEula wix7` in WiX args, got: {recorded_args}"
    );
    assert!(
        recorded_args.contains("-ext WixToolset.Util.wixext/7.0.1"),
        "expected versioned -ext WixToolset.Util.wixext/7.0.1 in WiX args, got: {recorded_args}"
    );
    assert!(
        recorded_args.contains("-dcl none"),
        "expected `-dcl none` in WiX args, got: {recorded_args}"
    );
    assert_old_release(&dist, &old_msi, &old_setup);
}

#[test]
fn msi_compression_level_accepts_known_levels_and_rejects_unknown() {
    assert_eq!(msi_compression_level(None).expect("unset"), None);
    assert_eq!(msi_compression_level(Some("   ")).expect("blank"), None);
    assert_eq!(
        msi_compression_level(Some("NONE")).expect("case-insensitive"),
        Some("none")
    );
    assert_eq!(
        msi_compression_level(Some("mszip")).expect("mszip"),
        Some("mszip")
    );
    let err = msi_compression_level(Some("ultra")).expect_err("reject invalid level");
    assert!(
        err.to_string().contains("CAIRN_MSI_COMPRESSION"),
        "unexpected error: {err}"
    );
}

#[test]
fn failing_wix_version_check_returns_error() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let bin_dir = temp_dir.path().join("bin");
    write_fake_binaries(&bin_dir);
    let failing_exe = temp_dir.path().join("fake-wix.cmd");
    let script = ["@echo off", "exit /b 1", ""].join("\r\n");
    fs::write(&failing_exe, script).expect("write failing wix");

    let err = run_package_with(
        &temp_dir.path().join("dist"),
        &bin_dir,
        &failing_exe,
        Path::new("mt.exe"),
        None,
        &signing::SigningConfig::off(),
    )
    .expect_err("a failing WiX process must fail packaging");

    assert!(err.to_string().contains("WiX"), "unexpected error: {err}");
}

#[test]
fn wix_requires_a_stable_toolset_and_matching_healthy_extension() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("wix.cmd");
    let probe = |version, extension, code| {
        fs::write(&path, wix_probe(version, extension, code).join("\r\n"))
            .expect("write WiX probe");
        check_wix(&path)
    };
    let valid = "WixToolset.Util.wixext 7.0.1";
    for version in ["5.0.2", "7.0.0", "7.1.0-beta.1", "8.0.0", "invalid"] {
        let err = probe(version, valid, 0).unwrap_err();
        assert!(err.to_string().contains(version), "{version}: {err}");
    }
    for (output, code) in [
        ("WixToolset.Util.wixext 7.0.0", 0),
        ("WixToolset.Util.wixext 7.0.1 (damaged)", 0),
        ("warning: WixToolset.Util.wixext 7.0.1", 0),
        (valid, 1),
    ] {
        let err = probe("7.0.1", output, code).unwrap_err();
        assert!(
            err.to_string().contains("WixToolset.Util.wixext/7.0.1"),
            "{err}"
        );
    }
    let wix = probe("7.0.1+642f1a0", valid, 0).expect("WiX build metadata");
    assert_eq!(wix.util_extension, "WixToolset.Util.wixext/7.0.1");
}

#[test]
fn missing_binaries_return_error() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let err = run_package_with(
        &temp_dir.path().join("dist"),
        &temp_dir.path().join("empty-bin"),
        Path::new("wix"),
        Path::new("mt.exe"),
        None,
        &signing::SigningConfig::off(),
    )
    .expect_err("packaging must fail when release binaries are missing");

    assert!(
        err.to_string().contains("release binary directory"),
        "unexpected error: {err}"
    );
}

#[test]
fn checksums_cover_exactly_the_release_artifacts_by_final_name() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let staging = temp_dir.path().join("staging");
    fs::create_dir_all(&staging).expect("create staging");

    for name in RELEASE_ARTIFACTS {
        if name != SHA256SUMS_NAME {
            fs::write(staging.join(name), format!("content of {name}")).expect("write artifact");
        }
    }
    fs::write(staging.join("unrelated.txt"), b"not part of the release").expect("write stray");

    let sums_path = staging.join(SHA256SUMS_NAME);
    generate_sha256sums(&staging, &sums_path).expect("generate checksums");
    let sums = fs::read_to_string(&sums_path).expect("read checksums");

    let lines: Vec<&str> = sums.lines().collect();
    assert_eq!(lines.len(), RELEASE_ARTIFACTS.len() - 1);
    for name in RELEASE_ARTIFACTS {
        if name == SHA256SUMS_NAME {
            continue;
        }
        let digest = sha256_digest(format!("content of {name}").as_bytes());
        assert!(
            lines.contains(&format!("{digest}  {name}").as_str()),
            "missing checksum for final file name {name}: {sums}"
        );
    }
    assert!(!sums.contains("unrelated.txt"));
}

#[test]
fn publishing_replaces_old_artifacts_with_the_complete_new_set() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let staging = temp_dir.path().join("staging");
    let dist = temp_dir.path().join("dist");
    fs::create_dir_all(&staging).expect("create staging");
    fs::create_dir_all(&dist).expect("create dist");

    let (old_msi, old_setup) = write_old_release(&dist);
    for name in RELEASE_ARTIFACTS {
        fs::write(staging.join(name), format!("new {name}")).expect("write new artifact");
    }

    publish_package(&staging, &dist).expect("publish");

    assert_eq!(
        fs::read(dist.join(MSI_NAME)).expect("new MSI"),
        b"new cairn.msi".to_vec()
    );
    assert_eq!(
        fs::read(dist.join(SETUP_EXE_NAME)).expect("new setup"),
        b"new CairnSetup.exe".to_vec()
    );
    assert_ne!(
        fs::read(dist.join(MSI_NAME)).expect("new MSI"),
        old_msi,
        "the previous MSI must be replaced"
    );
    assert_ne!(
        fs::read(dist.join(SETUP_EXE_NAME)).expect("new setup"),
        old_setup,
        "the previous setup must be replaced"
    );
    for name in RELEASE_ARTIFACTS {
        assert!(
            dist.join(name).is_file(),
            "published artifact {name} is missing"
        );
    }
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

fn fake_signer(dir: &Path, log: &Path, fail_sign: bool) -> PathBuf {
    let path = dir.join("fake-signtool.cmd");
    let mut lines: Vec<String> = vec![
        "@echo off".to_string(),
        format!("echo SIGN %* >> \"{}\"", log.display()),
        "if \"%~1\"==\"verify\" exit /b 0".to_string(),
        "if not \"%~1\"==\"sign\" exit /b 0".to_string(),
    ];
    if fail_sign {
        lines.push("exit /b 1".to_string());
    } else {
        lines.push("for %%a in (%*) do set \"last=%%a\"".to_string());
        lines.push(">> \"%last%\" echo SIGNED".to_string());
        lines.push("exit /b 0".to_string());
    }
    lines.push("exit /b 0".to_string());
    fs::write(&path, lines.join("\r\n")).expect("write fake signtool");
    path
}

fn wix_probe(version: &str, extension: &str, code: u8) -> Vec<String> {
    vec![
        "@echo off".into(),
        "if \"%~1\"==\"--version\" (".into(),
        format!("  echo {version}"),
        "  exit /b 0".into(),
        ")".into(),
        "if not \"%~1\"==\"extension\" goto build".into(),
        "if not \"%~2 %~3 %~4 %~5 %~6\"==\"list -g WixToolset.Util.wixext/7.0.1 -acceptEula wix7\" exit /b 1".into(),
        format!("echo {extension}"),
        format!("exit /b {code}"),
        ":build".into(),
    ]
}

fn fake_wix_success(dir: &Path, log: &Path) -> PathBuf {
    let path = dir.join("fake-wix-success.cmd");
    let mut lines = wix_probe("7.0.1", "WixToolset.Util.wixext 7.0.1", 0);
    lines.insert(1, format!("echo WIX %* >> \"{}\"", log.display()));
    lines.extend([
        "set \"out=\"".to_string(),
        "set \"prev=\"".to_string(),
        "for %%a in (%*) do (".to_string(),
        "  if defined prev (".to_string(),
        "    set \"out=%%a\"".to_string(),
        "  )".to_string(),
        "  if \"%%~a\"==\"-o\" (".to_string(),
        "    set \"prev=1\"".to_string(),
        "  ) else (".to_string(),
        "    set \"prev=\"".to_string(),
        "  )".to_string(),
        ")".to_string(),
        "> \"%out%\" echo fake MSI".to_string(),
        "for %%f in (Cairn.exe CairnService.exe CairnCli.exe CairnWorker.exe CairnUninstall.exe CairnInstallGuard.exe) do type \"%%f\" >> \"%out%\"".to_string(),
        "exit /b 0".to_string(),
    ]);
    fs::write(&path, lines.join("\r\n")).expect("write fake wix");
    path
}

fn fake_mt_logging(dir: &Path, mt_log_dir: &Path, signing_log: &Path) -> PathBuf {
    assert!(!signing_log.to_string_lossy().contains('%'));
    assert!(!mt_log_dir.to_string_lossy().contains('%'));
    fs::create_dir_all(mt_log_dir).expect("create mt log dir");
    let path = dir.join("fake-mt-logging.cmd");
    let lines = [
        "@echo off".to_string(),
        "set \"last=\"".to_string(),
        ":next".to_string(),
        "if \"%~1\"==\"\" goto done".to_string(),
        "set \"last=%~1\"".to_string(),
        "shift".to_string(),
        "goto next".to_string(),
        ":done".to_string(),
        "set \"target=%last:-outputresource:=%\"".to_string(),
        "set \"target=%target:;#1=%\"".to_string(),
        format!(
            "if exist \"{}\" (findstr /B /C:\"SIGN \" \"{}\" >nul 2>&1 && exit /b 1)",
            signing_log.display(),
            signing_log.display()
        ),
        format!(
            "for %%f in (\"%target%\") do >\"{}\\%%~nxf.log\" echo MT \"%target%\"",
            mt_log_dir.display()
        ),
        ">> \"%target%\" echo MTINJECTED".to_string(),
        "exit /b 0".to_string(),
    ];
    fs::write(&path, lines.join("\r\n")).expect("write fake mt");
    path
}

fn required_signing_config(signtool: PathBuf) -> signing::SigningConfig {
    signing::SigningConfig {
        mode: signing::SigningMode::Required,
        signtool,
        timestamp_url: signing::DEFAULT_TIMESTAMP_URL.to_string(),
        thumbprint: Some("0123456789ABCDEF0123456789ABCDEF01234567".to_string()),
    }
}

fn authenticode_signature(path: &Path) -> (String, String) {
    let literal = path.display().to_string().replace('\'', "''");
    let script = format!(
        "$sig = Get-AuthenticodeSignature -LiteralPath '{literal}'; $sig.Status; if ($sig.SignerCertificate) {{ $sig.SignerCertificate.Thumbprint }}"
    );
    let output = Command::new("pwsh.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .expect("start pwsh for Authenticode status");
    assert!(
        output.status.success(),
        "Authenticode status query failed for {}:\n{}",
        path.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    (
        lines.first().copied().unwrap_or_default().to_string(),
        lines.get(1).copied().unwrap_or_default().to_string(),
    )
}

fn assert_self_signed_signature(path: &Path, expected_thumbprint: &str) {
    let (status, thumbprint) = authenticode_signature(path);
    assert!(
        matches!(status.as_str(), "Valid" | "UnknownError"),
        "unexpected Authenticode status for {}: {status}",
        path.display()
    );
    assert_eq!(
        thumbprint,
        expected_thumbprint,
        "unexpected signer for {}",
        path.display()
    );
}

fn find_named_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in fs::read_dir(&current).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.file_name().is_some_and(|found| found == name) {
                return Some(path);
            }
        }
    }
    None
}

#[test]
fn inner_sign_files_exclude_the_setup_and_include_the_guard() {
    let files = inner_sign_files();
    assert_eq!(files.len(), 6);
    assert!(!files.contains(&SETUP_EXE_NAME));
    assert!(files.contains(&GUARD_NAME));
    for name in cairn_setup::PRODUCT_FILES {
        if name != SETUP_EXE_NAME {
            assert!(files.contains(&name), "missing inner file {name}");
        }
    }
}

#[test]
fn signing_signs_inner_files_before_wix_and_each_outer_file_at_its_stage() {
    let expected = [
        "Cairn.exe",
        "CairnService.exe",
        "CairnCli.exe",
        "CairnWorker.exe",
        "CairnUninstall.exe",
        "CairnInstallGuard.exe",
        "cairn.msi",
        "CairnSetup.exe",
    ];
    assert_eq!(inner_sign_files(), expected[..6]);
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let bin_dir = temp_dir.path().join("bin");
    write_fake_binaries(&bin_dir);
    let source_snapshot: Vec<(&str, Vec<u8>)> = package_binaries()
        .map(|name| {
            (
                name,
                fs::read(bin_dir.join(name)).expect("read source binary"),
            )
        })
        .collect();

    let log = temp_dir.path().join("signing.log");
    let fake_signtool = fake_signer(temp_dir.path(), &log, false);
    let fake_wix = fake_wix_success(temp_dir.path(), &log);
    let mt_log_dir = temp_dir.path().join("mt-logs");
    let fake_mt = fake_mt_logging(temp_dir.path(), &mt_log_dir, &log);
    let config = required_signing_config(fake_signtool);

    let dist = temp_dir.path().join("dist");
    let _ = write_old_release(&dist);
    run_package_with(&dist, &bin_dir, &fake_wix, &fake_mt, Some("none"), &config)
        .expect("signed packaging");

    let recorded = fs::read_to_string(&log).expect("read signing log");
    let lines: Vec<&str> = recorded.lines().collect();
    let target_name = |line: &str| {
        line.split_whitespace().next_back().map(|token| {
            Path::new(token.trim_matches('"'))
                .file_name()
                .expect("target file name")
                .to_string_lossy()
                .to_string()
        })
    };
    let signed_targets: Vec<String> = lines
        .iter()
        .filter(|line| line.starts_with("SIGN sign "))
        .filter_map(|line| target_name(line))
        .collect();
    assert_eq!(
        signed_targets, expected,
        "signed files out of order:\n{recorded}"
    );

    let position = |needle: &str| {
        lines
            .iter()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("log is missing {needle}:\n{recorded}"))
    };
    let wix_position = position("WIX build");
    assert!(
        lines
            .iter()
            .filter(|line| line.starts_with("SIGN sign "))
            .all(|line| line.contains(".cairn-package-")),
        "every signed target must be a staging copy:\n{recorded}"
    );
    let first_sign_position = lines
        .iter()
        .position(|line| line.starts_with("SIGN sign "))
        .expect("first sign line");
    assert!(
        first_sign_position < wix_position,
        "inner signing must run before the WiX build:\n{recorded}"
    );
    let mut mt_targets: Vec<String> = fs::read_dir(&mt_log_dir)
        .expect("read mt log dir")
        .map(|entry| entry.expect("read mt log dir entry"))
        .map(|entry| {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            assert!(
                file_name.ends_with(".log"),
                "unexpected mt log entry {file_name}"
            );
            file_name
                .strip_suffix(".log")
                .expect("log suffix")
                .to_string()
        })
        .collect();
    mt_targets.sort();
    assert_eq!(
        mt_targets,
        ["CairnSetup.exe", "CairnUninstall.exe"],
        "manifest injection targets must be the setup and uninstaller:\n{recorded}"
    );
    for name in ["CairnUninstall.exe", "CairnSetup.exe"] {
        let mt_record = fs::read_to_string(mt_log_dir.join(format!("{name}.log")))
            .unwrap_or_else(|err| panic!("log is missing the MT marker for {name}: {err}"));
        assert!(
            mt_record
                .lines()
                .next()
                .is_some_and(|first| first.starts_with("MT ") && first.contains(name)),
            "mt log for {name} must name its target:\n{mt_record}"
        );
        assert!(
            lines.iter().any(|line| {
                line.starts_with("SIGN sign ") && target_name(line).as_deref() == Some(name)
            }),
            "log is missing the SIGN marker for {name}:\n{recorded}"
        );
    }
    assert!(
        lines
            .iter()
            .filter(|line| line.starts_with("SIGN verify "))
            .count()
            == 8,
        "expected eight verify calls:\n{recorded}"
    );
    assert!(
        lines
            .iter()
            .filter(|line| line.starts_with("SIGN verify ") && line.contains("/pa"))
            .count()
            == 8,
        "required mode verification must use /pa:\n{recorded}"
    );
    assert!(
        lines
            .iter()
            .filter(|line| line.starts_with("SIGN sign ") && line.contains("/fd SHA256"))
            .count()
            == 8,
        "expected SHA256 signing for every file:\n{recorded}"
    );

    let msi_text = fs::read_to_string(dist.join(MSI_NAME)).expect("read signed MSI");
    assert_eq!(
        msi_text.matches("MZ fake binary").count(),
        6,
        "the MSI built by WiX must contain the six signed inner files: {msi_text}"
    );
    assert_eq!(
        msi_text.matches("MTINJECTED").count(),
        1,
        "only the uninstaller segment carries a manifest marker: {msi_text}"
    );
    assert!(
        msi_text.contains("MTINJECTED\r\nSIGNED"),
        "the manifest marker must be appended before signing for CairnUninstall.exe: {msi_text}"
    );
    let setup_bytes = fs::read(dist.join(SETUP_EXE_NAME)).expect("read signed setup");
    assert!(
        setup_bytes.starts_with(b"MZ fake binaryMTINJECTED\r\n"),
        "the manifest marker must be appended to the setup binary before payload embedding and signing"
    );
    assert!(
        setup_bytes.windows(8).any(|part| part == b"CAIRNMSI"),
        "signed setup lost its payload footer"
    );
    assert!(
        String::from_utf8_lossy(&setup_bytes).contains("fake MSI"),
        "signed setup did not embed the signed MSI"
    );

    for (name, original) in source_snapshot {
        assert_eq!(
            fs::read(bin_dir.join(name)).expect("reread source binary"),
            original,
            "signing modified the source binary {name}"
        );
    }

    let sums = fs::read_to_string(dist.join(SHA256SUMS_NAME)).expect("read checksums");
    for name in RELEASE_ARTIFACTS {
        if name == SHA256SUMS_NAME {
            continue;
        }
        let digest = sha256_digest(&fs::read(dist.join(name)).expect("read artifact"));
        assert!(
            sums.lines().any(|line| line == format!("{digest}  {name}")),
            "checksum for {name} does not match the signed bytes:\n{sums}"
        );
    }
}

#[test]
fn signing_failure_before_wix_preserves_the_previous_release() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let bin_dir = temp_dir.path().join("bin");
    write_fake_binaries(&bin_dir);
    let log = temp_dir.path().join("signing-failure.log");
    let fake_signtool = fake_signer(temp_dir.path(), &log, true);
    let fake_wix = fake_wix_success(temp_dir.path(), &log);
    let mt_log_dir = temp_dir.path().join("mt-logs");
    let fake_mt = fake_mt_logging(temp_dir.path(), &mt_log_dir, &log);
    let config = required_signing_config(fake_signtool);

    let dist = temp_dir.path().join("dist");
    let (old_msi, old_setup) = write_old_release(&dist);
    let err = run_package_with(&dist, &bin_dir, &fake_wix, &fake_mt, Some("none"), &config)
        .expect_err("a failing signer must fail packaging");
    assert!(err.to_string().contains("sign"), "unexpected error: {err}");
    let recorded = fs::read_to_string(&log).expect("read signing log");
    assert!(
        !recorded.contains("WIX build"),
        "WiX must not run after inner signing fails:\n{recorded}"
    );
    for name in ["CairnSetup.exe", "CairnUninstall.exe"] {
        assert!(
            mt_log_dir.join(format!("{name}.log")).is_file(),
            "manifest injection for {name} must precede the failing signer"
        );
    }
    assert_old_release(&dist, &old_msi, &old_setup);
}

#[test]
fn required_signing_without_credentials_fails_before_wix() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let bin_dir = temp_dir.path().join("bin");
    write_fake_binaries(&bin_dir);
    let log = temp_dir.path().join("signing-missing.log");
    let fake_signtool = fake_signer(temp_dir.path(), &log, false);
    let fake_wix = fake_wix_success(temp_dir.path(), &log);
    let mut config = required_signing_config(fake_signtool);
    config.thumbprint = None;

    let dist = temp_dir.path().join("dist");
    let (old_msi, old_setup) = write_old_release(&dist);
    let err = run_package_with(
        &dist,
        &bin_dir,
        &fake_wix,
        Path::new("mt.exe"),
        Some("none"),
        &config,
    )
    .expect_err("required signing without credentials must fail");
    assert!(
        err.to_string().contains("CAIRN_SIGN_THUMBPRINT"),
        "unexpected error: {err}"
    );
    assert!(
        !log.exists(),
        "no tool must run when credentials are missing"
    );
    assert_old_release(&dist, &old_msi, &old_setup);
}

#[test]
#[ignore = "requires WiX 7, mt.exe, signtool.exe, pwsh, a reachable RFC3161 timestamp service, and release binaries in target/release"]
fn real_signed_package_builds_signed_msi_and_setup() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let dist = temp_dir.path().join("dist");
    fs::create_dir_all(&dist).expect("create dist");
    let bin_dir = std::env::var_os("CAIRN_BIN_DIR").map_or_else(
        || workspace_root().join("target").join("release"),
        PathBuf::from,
    );
    let config = signing::SigningConfig {
        mode: signing::SigningMode::Test,
        signtool: signing::signtool_path().expect("signtool path"),
        timestamp_url: signing::DEFAULT_TIMESTAMP_URL.to_string(),
        thumbprint: None,
    };

    run_package_with(
        &dist,
        &bin_dir,
        &wix_executable(),
        &mt_executable(),
        None,
        &config,
    )
    .expect("signed real packaging");

    let msi_path = dist.join(MSI_NAME);
    let setup_path = dist.join(SETUP_EXE_NAME);
    let (msi_status, msi_thumbprint) = authenticode_signature(&msi_path);
    assert!(
        matches!(msi_status.as_str(), "Valid" | "UnknownError") && !msi_thumbprint.is_empty(),
        "MSI was not self-signed: {msi_status}"
    );
    assert_self_signed_signature(&setup_path, &msi_thumbprint);

    let extracted_msi = temp_dir.path().join("payload.msi");
    cairn_setup::payload::extract_payload(&setup_path, &extracted_msi)
        .expect("extract setup payload");
    assert_eq!(
        fs::read(&extracted_msi).expect("read extracted MSI"),
        fs::read(&msi_path).expect("read signed MSI")
    );

    let admin_dir = temp_dir.path().join("admin");
    let admin_output = Command::new("msiexec.exe")
        .arg("/a")
        .arg(&msi_path)
        .arg("/qn")
        .arg(format!("TARGETDIR={}", admin_dir.display()))
        .output()
        .expect("start msiexec administrative install");
    assert!(
        admin_output.status.success(),
        "msiexec administrative install failed:\n{}",
        String::from_utf8_lossy(&admin_output.stderr).trim()
    );
    let inner = find_named_file(&admin_dir, cairn_setup::PRODUCT_APP)
        .expect("installed application from the signed MSI");
    assert_self_signed_signature(&inner, &msi_thumbprint);

    let tampered = temp_dir.path().join("tampered.exe");
    let mut tampered_bytes = fs::read(&setup_path).expect("read signed setup");
    tampered_bytes[100] ^= 0xff;
    fs::write(&tampered, &tampered_bytes).expect("write tampered setup");
    assert_eq!(authenticode_signature(&tampered).0, "HashMismatch");
}
#[test]
#[ignore = "requires WiX 7, mt.exe, and release binaries in target/release"]
fn real_package_builds_msi_and_setup() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let dist = temp_dir.path().join("dist");
    fs::create_dir_all(&dist).expect("create dist");
    run_package(&dist).expect("real packaging");

    for name in RELEASE_ARTIFACTS {
        assert!(
            dist.join(name).is_file(),
            "packaging did not produce {name}"
        );
    }
    assert!(
        staging_entries(&dist).is_empty(),
        "staging directories were left behind: {:?}",
        staging_entries(&dist)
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

    let bin_dir = std::env::var_os("CAIRN_BIN_DIR").map_or_else(
        || workspace_root().join("target").join("release"),
        PathBuf::from,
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

fn sha256_digest(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    cairn_setup::encode_lower_hex(&Sha256::digest(data))
}

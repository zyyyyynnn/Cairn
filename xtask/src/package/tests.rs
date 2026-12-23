// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::verify::{sha256_digest, staging_entries};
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
    assert!(wxs.contains(r#"AllowSameVersionUpgrades="yes""#));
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
        &workspace_root(),
        &dist,
        &bin_dir,
        Path::new("cairn-wix-does-not-exist.exe"),
        Path::new("mt.exe"),
        None,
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
        &workspace_root(),
        &dist,
        &bin_dir,
        &fake_wix,
        &fake_mt(temp_dir.path()),
        Some("none"),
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
        &workspace_root(),
        &temp_dir.path().join("dist"),
        &temp_dir.path().join("empty-bin"),
        Path::new("wix"),
        Path::new("mt.exe"),
        None,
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

#[test]
#[ignore = "requires WiX 7, mt.exe, and release binaries in the release directory"]
fn real_package_builds_msi_and_setup() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let dist = std::env::var_os("CAIRN_PACKAGE_TEST_OUTPUT")
        .map_or_else(|| temp_dir.path().join("dist"), PathBuf::from);
    fs::create_dir_all(&dist).expect("create dist");
    let root = workspace_root();
    run_package_from(&root, &dist, &package_input(&root), true).expect("real packaging");
}

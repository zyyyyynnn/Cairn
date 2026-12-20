// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Cairn release packaging automation.
//! Builds a WiX MSI and appends it to the NSH setup executable.
//! Both maintenance binaries receive their elevation manifests before signing.

use crate::output::{
    Cell, KeyValues, OutputMode, Table, clean_path, format_bytes, format_duration, print_section,
    print_title, print_verdict, print_warning,
};
use std::error::Error;
use std::fs;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[path = "signing.rs"]
pub(crate) mod signing;

pub const CAIRN_VERSION: &str = env!("CARGO_PKG_VERSION");

fn validate_package_version() -> Result<(), Box<dyn Error>> {
    crate::versioning::msi_version(CAIRN_VERSION)
        .map_err(|err| -> Box<dyn Error> { err.into() })?;
    let tag = crate::versioning::release_tag_from_env()
        .map_err(|err| -> Box<dyn Error> { err.into() })?;
    crate::versioning::validate_release_tag(tag.as_deref(), CAIRN_VERSION)
        .map_err(|err| -> Box<dyn Error> { err.into() })
}

pub const SETUP_EXE_NAME: &str = cairn_setup::PRODUCT_SETUP;
pub const UNINSTALLER_NAME: &str = cairn_setup::PRODUCT_UNINSTALLER;
pub const MSI_NAME: &str = cairn_setup::MSI_ARTIFACT_NAME;
pub const WIX_TEMPLATE_NAME: &str = "cairn.wxs";
pub const SHA256SUMS_NAME: &str = cairn_setup::SHA256SUMS_NAME;
pub const INSTALLER_MANIFEST_NAME: &str = "cairn-setup.manifest";

const RELEASE_ARTIFACTS: [&str; 6] = [
    MSI_NAME,
    SETUP_EXE_NAME,
    WIX_TEMPLATE_NAME,
    ICON_NAME,
    LOGO_NAME,
    SHA256SUMS_NAME,
];

/// The MSI custom action that rejects an install folder outside Program Files. It is embedded in
/// the MSI, not installed, so it is not part of the release surface.
pub const GUARD_NAME: &str = "CairnInstallGuard.exe";

fn package_binaries() -> impl Iterator<Item = &'static str> {
    cairn_setup::PRODUCT_FILES
        .into_iter()
        .chain(std::iter::once(GUARD_NAME))
}

fn inner_sign_files() -> Vec<&'static str> {
    package_binaries()
        .filter(|name| *name != SETUP_EXE_NAME)
        .collect()
}

const ICON_NAME: &str = "cairn.ico";
pub const LOGO_NAME: &str = "cairn-64.png";

/// Executes the full packaging workflow into `out_dir`.
///
/// Binaries are read from `CAIRN_BIN_DIR` when set, otherwise from the release directory of the
/// workspace. The WiX executable is taken from `CAIRN_WIX` when set, otherwise from `PATH`.
pub fn run_package<P: AsRef<Path>>(out_dir: P) -> Result<(), Box<dyn Error>> {
    validate_package_version()?;
    let compression = msi_compression_from_env()?;
    let signing_config = signing::config_from_env()?;
    let workspace_root = workspace_root();
    let bin_dir = std::env::var_os("CAIRN_BIN_DIR").map_or_else(
        || crate::target_dir(&workspace_root).join("release"),
        PathBuf::from,
    );

    run_package_with(
        out_dir.as_ref(),
        &bin_dir,
        &wix_executable(),
        &mt_executable(),
        compression,
        &signing_config,
    )
}

fn wix_executable() -> PathBuf {
    std::env::var_os("CAIRN_WIX").map_or_else(|| PathBuf::from("wix"), PathBuf::from)
}

fn mt_executable() -> PathBuf {
    if let Some(path) = std::env::var_os("CAIRN_MT") {
        return PathBuf::from(path);
    }
    if let Ok(output) = Command::new("where.exe").arg("mt.exe").output()
        && output.status.success()
        && let Some(line) = String::from_utf8_lossy(&output.stdout).lines().next()
    {
        let candidate = PathBuf::from(line.trim());
        if candidate.is_file() {
            return candidate;
        }
    }
    if let Some(kits) = std::env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .map(|root| root.join("Windows Kits").join("10").join("bin"))
    {
        let mut versions: Vec<PathBuf> = fs::read_dir(&kits)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        versions.sort();
        for version in versions.iter().rev() {
            let candidate = version.join("x64").join("mt.exe");
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from("mt.exe")
}

fn msi_compression_level(raw: Option<&str>) -> Result<Option<&'static str>, Box<dyn Error>> {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    match raw.to_ascii_lowercase().as_str() {
        "none" => Ok(Some("none")),
        "low" => Ok(Some("low")),
        "medium" => Ok(Some("medium")),
        "high" => Ok(Some("high")),
        "mszip" => Ok(Some("mszip")),
        _ => Err(format!(
            "invalid CAIRN_MSI_COMPRESSION value `{raw}` (expected none, low, medium, high, or mszip)"
        )
        .into()),
    }
}

fn msi_compression_from_env() -> Result<Option<&'static str>, Box<dyn Error>> {
    let Some(raw) = std::env::var_os("CAIRN_MSI_COMPRESSION") else {
        return Ok(None);
    };
    let text = raw
        .into_string()
        .map_err(|_| "CAIRN_MSI_COMPRESSION must be valid UTF-8")?;
    msi_compression_level(Some(&text))
}

struct BuildMetrics {
    manifest_elapsed: Duration,
    msi_elapsed: Duration,
    setup_elapsed: Duration,
    sums_elapsed: Duration,
}

fn run_package_with(
    out_dir: &Path,
    bin_dir: &Path,
    wix: &Path,
    mt: &Path,
    msi_compression: Option<&str>,
    signing_config: &signing::SigningConfig,
) -> Result<(), Box<dyn Error>> {
    let mut signer = signing::Signer::new(signing_config.clone());
    signer.validate()?;
    let mode = OutputMode::from_env();
    let started = Instant::now();
    fs::create_dir_all(out_dir)?;
    let out_dir = absolute_path(out_dir)?;
    let bin_dir = absolute_path(bin_dir)?;

    print_title(mode, "Cairn Package", Some(&format!("v{CAIRN_VERSION}")));
    let mut cfg = KeyValues::new();
    cfg.push("Output", clean_path(&out_dir));
    cfg.push("Binaries", clean_path(&bin_dir));
    cfg.push(
        "WiX",
        format!(
            "{} (compression={})",
            clean_path(wix),
            msi_compression.unwrap_or("default")
        ),
    );
    for (key, value) in signer.summary() {
        cfg.push(key, value);
    }
    print!("{}", cfg.render(mode, 2));

    check_binaries(&bin_dir)?;
    let wix = check_wix(wix)?;
    signer.prepare()?;

    let staging_dir = create_staging_dir(&out_dir)?;
    let outcome = build_package(&staging_dir, &bin_dir, &wix, mt, msi_compression, &signer)
        .and_then(|metrics| publish_package(&staging_dir, &out_dir).map(|()| metrics));
    let succeeded = outcome.is_ok();
    let backup_remaining = staging_dir
        .join(".previous")
        .read_dir()
        .is_ok_and(|mut entries| entries.next().is_some());
    if succeeded || !backup_remaining {
        let _ = fs::remove_dir_all(&staging_dir);
    } else {
        print_warning(
            mode,
            &format!(
                "the previous release was not fully restored; kept {} for recovery",
                clean_path(&staging_dir)
            ),
        );
    }

    match outcome {
        Ok(metrics) => {
            let msi_final = out_dir.join(MSI_NAME);
            let setup_final = out_dir.join(SETUP_EXE_NAME);
            let sums_final = out_dir.join(SHA256SUMS_NAME);

            let mut table = Table::new(&["ARTIFACT", "SIZE", "ELAPSED", "PATH"]);
            table.push_row(vec![
                Cell::plain(MSI_NAME),
                Cell::plain(format_bytes(fs::metadata(&msi_final)?.len())),
                Cell::plain(format_duration(metrics.msi_elapsed)),
                Cell::plain(clean_path(&msi_final)),
            ]);
            table.push_row(vec![
                Cell::plain(SETUP_EXE_NAME),
                Cell::plain(format_bytes(fs::metadata(&setup_final)?.len())),
                Cell::plain(format_duration(
                    metrics.manifest_elapsed + metrics.setup_elapsed,
                )),
                Cell::plain(clean_path(&setup_final)),
            ]);
            table.push_row(vec![
                Cell::plain(SHA256SUMS_NAME),
                Cell::plain(format_bytes(fs::metadata(&sums_final)?.len())),
                Cell::plain(format_duration(metrics.sums_elapsed)),
                Cell::plain(clean_path(&sums_final)),
            ]);
            print_section(mode, "Artifacts");
            print!("{}", table.render(mode, 2));
            print_verdict(
                mode,
                true,
                &format!(
                    "3 artifacts published ({} wall)",
                    format_duration(started.elapsed())
                ),
            );
            Ok(())
        }
        Err(err) => Err(err),
    }
}

fn build_package(
    staging_dir: &Path,
    bin_dir: &Path,
    wix: &WixToolset<'_>,
    mt: &Path,
    msi_compression: Option<&str>,
    signer: &signing::Signer,
) -> Result<BuildMetrics, Box<dyn Error>> {
    let wxs_path = staging_dir.join(WIX_TEMPLATE_NAME);
    generate_wix_template(&wxs_path)?;

    let icon_source = workspace_root()
        .join("assets")
        .join("icons")
        .join(ICON_NAME);
    if !icon_source.is_file() {
        return Err(format!("installer icon not found: {}", icon_source.display()).into());
    }
    fs::copy(&icon_source, staging_dir.join(ICON_NAME))?;

    let logo_source = workspace_root()
        .join("assets")
        .join("icons")
        .join(LOGO_NAME);
    if !logo_source.is_file() {
        return Err(format!("installer logo not found: {}", logo_source.display()).into());
    }
    fs::copy(&logo_source, staging_dir.join(LOGO_NAME))?;

    copy_binaries(bin_dir, staging_dir, signer)?;

    let manifest_source = workspace_root()
        .join("crates")
        .join("cairn-setup-bin")
        .join("installer.manifest");
    if !manifest_source.is_file() {
        return Err(format!(
            "installer manifest not found: {}",
            manifest_source.display()
        )
        .into());
    }
    let manifest_path = staging_dir.join(INSTALLER_MANIFEST_NAME);
    fs::copy(&manifest_source, &manifest_path)?;

    let manifest_started = Instant::now();
    inject_manifests_parallel(staging_dir, mt, &manifest_path)?;
    let manifest_elapsed = manifest_started.elapsed();

    for name in inner_sign_files() {
        signer.sign(&staging_dir.join(name))?;
    }

    let msi_started = Instant::now();
    let msi_path = staging_dir.join(MSI_NAME);
    let mut msi_cmd = Command::new(wix.executable);
    msi_cmd
        .current_dir(staging_dir)
        .arg("build")
        .args(["-acceptEula", "wix7"])
        .args(["-arch", "x64"])
        .args(["-pdbtype", "none"]);
    if let Some(level) = msi_compression {
        msi_cmd.args(["-dcl", level]);
    }
    if msi_compression != Some("none") {
        let threads = wix_cab_threads();
        msi_cmd.args(["-ct", &threads.to_string()]);
    }
    msi_cmd
        .arg("-ext")
        .arg(&wix.util_extension)
        .arg("-bindpath")
        .arg(staging_dir)
        .arg("-o")
        .arg(&msi_path)
        .arg(&wxs_path);
    run_command(&mut msi_cmd, "WiX MSI build")?;
    require_artifact(&msi_path, "WiX MSI build")?;
    signer.sign(&msi_path)?;
    let msi_elapsed = msi_started.elapsed();

    let setup_started = Instant::now();
    let setup_path = staging_dir.join(SETUP_EXE_NAME);
    cairn_setup::payload::append_payload(&setup_path, &msi_path)
        .map_err(|error| format!("embed the MSI into {}: {error}", setup_path.display()))?;
    signer.sign(&setup_path)?;
    let setup_elapsed = setup_started.elapsed();

    let sums_started = Instant::now();
    let sums_path = staging_dir.join(SHA256SUMS_NAME);
    generate_sha256sums(staging_dir, &sums_path)?;
    let sums_elapsed = sums_started.elapsed();

    Ok(BuildMetrics {
        manifest_elapsed,
        msi_elapsed,
        setup_elapsed,
        sums_elapsed,
    })
}

fn wix_cab_threads() -> usize {
    std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(2)
        .clamp(1, 8)
}

fn stage_binary(source: &Path, dest: &Path, mutable: bool) -> Result<(), String> {
    if !source.is_file() {
        return Err(format!("missing release binary: {}", source.display()));
    }
    if !mutable && fs::hard_link(source, dest).is_ok() {
        return Ok(());
    }
    fs::copy(source, dest)
        .map(|_| ())
        .map_err(|err| format!("failed to copy {}: {err}", source.display()))
}

fn copy_binaries(
    bin_dir: &Path,
    staging_dir: &Path,
    signer: &signing::Signer,
) -> Result<(), Box<dyn Error>> {
    let names: Vec<&'static str> = package_binaries().collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = names
            .into_iter()
            .map(|name| {
                let source = bin_dir.join(name);
                let dest = staging_dir.join(name);
                let mutable = matches!(name, SETUP_EXE_NAME | UNINSTALLER_NAME) || signer.enabled();
                scope.spawn(move || stage_binary(&source, &dest, mutable))
            })
            .collect();
        for handle in handles {
            match handle.join() {
                Ok(Ok(())) => {}
                Ok(Err(err)) => return Err(err.into()),
                Err(_) => return Err("binary staging thread panicked".into()),
            }
        }
        Ok(())
    })
}

fn inject_manifests_parallel(
    staging_dir: &Path,
    mt: &Path,
    manifest: &Path,
) -> Result<(), Box<dyn Error>> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = [UNINSTALLER_NAME, SETUP_EXE_NAME]
            .into_iter()
            .map(|name| {
                let exe = staging_dir.join(name);
                scope.spawn(move || {
                    inject_manifest(&exe, mt, manifest).map_err(|err| err.to_string())
                })
            })
            .collect();
        for handle in handles {
            match handle.join() {
                Ok(Ok(())) => {}
                Ok(Err(err)) => return Err(err.into()),
                Err(_) => return Err("manifest injection thread panicked".into()),
            }
        }
        Ok(())
    })
}

fn inject_manifest(exe: &Path, mt: &Path, manifest: &Path) -> Result<(), Box<dyn Error>> {
    let mut command = Command::new(mt);
    command
        .current_dir(exe.parent().unwrap_or(Path::new(".")))
        .arg("-nologo")
        .arg("-manifest")
        .arg(manifest)
        .arg(format!("-outputresource:{};#1", exe.display()));
    run_command(&mut command, "installer manifest injection")
}

fn create_staging_dir(out_dir: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let staging_dir = out_dir.join(format!(".cairn-package-{}-{unique}", std::process::id()));
    fs::create_dir(&staging_dir).map_err(|err| {
        format!(
            "could not create staging directory {}: {err}",
            staging_dir.display()
        )
    })?;
    Ok(staging_dir)
}

fn publish_package(staging_dir: &Path, out_dir: &Path) -> Result<(), Box<dyn Error>> {
    for name in RELEASE_ARTIFACTS {
        require_artifact(&staging_dir.join(name), "packaging")?;
    }

    let backup_dir = staging_dir.join(".previous");
    fs::create_dir(&backup_dir)?;

    let mut previous: Vec<&str> = Vec::new();
    for name in RELEASE_ARTIFACTS {
        let target = out_dir.join(name);
        if !target.exists() {
            continue;
        }
        if let Err(err) = fs::rename(&target, backup_dir.join(name)) {
            restore_previous(&backup_dir, out_dir, &previous);
            return Err(format!(
                "could not move the previous {} out of the way: {err}",
                target.display()
            )
            .into());
        }
        previous.push(name);
    }

    let mut published: Vec<&str> = Vec::new();
    for name in RELEASE_ARTIFACTS {
        let target = out_dir.join(name);
        if let Err(err) = fs::rename(staging_dir.join(name), &target) {
            for published_name in published.iter().rev() {
                let _ = fs::remove_file(out_dir.join(*published_name));
            }
            restore_previous(&backup_dir, out_dir, &previous);
            return Err(format!(
                "could not publish {}: {err}; the previous release was restored",
                target.display()
            )
            .into());
        }
        published.push(name);
    }

    Ok(())
}

fn restore_previous(backup_dir: &Path, out_dir: &Path, names: &[&str]) {
    let mode = OutputMode::from_env();
    for name in names.iter().rev() {
        if let Err(err) = fs::rename(backup_dir.join(*name), out_dir.join(*name)) {
            print_warning(
                mode,
                &format!("could not restore the previous {name}: {err}"),
            );
        }
    }
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask must live inside the workspace")
        .to_path_buf()
}

fn absolute_path(path: &Path) -> Result<PathBuf, Box<dyn Error>> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(std::env::current_dir()?.join(path))
    }
}

fn check_binaries(bin_dir: &Path) -> Result<(), Box<dyn Error>> {
    if !bin_dir.is_dir() {
        return Err(format!(
            "release binary directory not found: {} (build with `cargo build --release`)",
            bin_dir.display()
        )
        .into());
    }

    let missing: Vec<&str> = package_binaries()
        .filter(|name| !bin_dir.join(name).is_file())
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "missing release binaries in {}: {} (build with `cargo build --release`)",
            bin_dir.display(),
            missing.join(", ")
        )
        .into());
    }

    Ok(())
}

#[derive(Debug)]
struct WixToolset<'a> {
    executable: &'a Path,
    util_extension: String,
}

fn check_wix(wix: &Path) -> Result<WixToolset<'_>, Box<dyn Error>> {
    let output = Command::new(wix).arg("--version").output().map_err(|err| {
        format!(
            "WiX Toolset 7 executable `{}` could not be started: {err}. \
             Install WiX 7 (`dotnet tool install --global wix --version 7.0.1`) and ensure it is on PATH, \
             or set CAIRN_WIX to wix.exe.",
            wix.display()
        )
    })?;
    if !output.status.success() {
        return Err(format!(
            "WiX Toolset 7 executable `{}` failed `--version` ({}): {}",
            wix.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }

    let reported = std::str::from_utf8(&output.stdout)?.trim();
    let mut version = semver::Version::parse(reported)
        .map_err(|err| format!("Invalid WiX version `{reported}`: {err}"))?;
    version.build = semver::BuildMetadata::EMPTY;
    if version.major != 7 || !version.pre.is_empty() || version < semver::Version::new(7, 0, 1) {
        return Err(format!(
            "Expected stable WiX 7.0.1 or later in the 7.x series, found {reported}"
        )
        .into());
    }

    let util_extension = format!("WixToolset.Util.wixext/{version}");
    let list = Command::new(wix)
        .args([
            "extension",
            "list",
            "-g",
            &util_extension,
            "-acceptEula",
            "wix7",
        ])
        .output()?;
    let expected = format!("WixToolset.Util.wixext {version}");
    if !list.status.success()
        || !std::str::from_utf8(&list.stdout)?
            .lines()
            .any(|line| line.trim() == expected)
    {
        return Err(format!(
            "WiX {version} requires a matching global Util extension. Run `wix extension add -g {util_extension} -acceptEula wix7`. {}",
            String::from_utf8_lossy(&list.stderr).trim()
        ).into());
    }
    Ok(WixToolset {
        executable: wix,
        util_extension,
    })
}

fn require_artifact(path: &Path, what: &str) -> Result<(), Box<dyn Error>> {
    if path.is_file() {
        Ok(())
    } else {
        Err(format!(
            "{what} reported success but did not produce {}",
            path.display()
        )
        .into())
    }
}

fn run_command(command: &mut Command, what: &str) -> Result<(), Box<dyn Error>> {
    let output = command
        .output()
        .map_err(|err| format!("{what} could not be started: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "{what} failed ({}):\nstdout:\n{}\nstderr:\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }

    Ok(())
}

enum MsiPlacement {
    Component { id: &'static str, xml: String },
    PayloadOnly,
}

fn msi_placement(name: &str, service_name: &str) -> Result<MsiPlacement, String> {
    let arp_key = cairn_setup::ARP_REGISTRY_KEY;
    let product_key = cairn_setup::PRODUCT_REGISTRY_KEY;
    let placement = match name {
        cairn_setup::PRODUCT_APP => {
            let id = "CairnGuiComponent";
            MsiPlacement::Component {
                id,
                xml: format!(
                    r#"        <Component Id="{id}" Guid="A1B2C3D4-E5F6-4A7B-8C9D-0E1F2A3B4C5D">
          <File Id="CairnExe" Source="{name}" KeyPath="yes">
            <Shortcut Id="ApplicationStartMenuShortcut"
                      Directory="ApplicationProgramsFolder"
                      Name="Cairn"
                      Description="Cairn Instant File Search"
                      WorkingDirectory="INSTALLFOLDER"
                      Icon="CairnIcon.ico"
                      Advertise="yes" />
            <Shortcut Id="ApplicationDesktopShortcut"
                      Directory="DesktopFolder"
                      Name="Cairn"
                      Description="Cairn Instant File Search"
                      WorkingDirectory="INSTALLFOLDER"
                      Icon="CairnIcon.ico"
                      Advertise="yes" />
          </File>
        </Component>

"#
                ),
            }
        }
        cairn_setup::PRODUCT_SERVICE => {
            let id = "CairnServiceComponent";
            MsiPlacement::Component {
                id,
                xml: format!(
                    r#"        <Component Id="{id}" Guid="B2C3D4E5-F6A7-4B8C-9D0E-1F2A3B4C5D6E">
          <File Id="CairnServiceExe" Source="{name}" KeyPath="yes" />
          <ServiceInstall Id="CairnServiceInstall"
                          Type="ownProcess"
                          Name="{service_name}"
                          DisplayName="Cairn Service"
                          Description="High-performance background indexing service for Cairn."
                          Start="auto"
                          Account="LocalSystem"
                          ErrorControl="normal" />
          <ServiceControl Id="CairnServiceControl"
                          Name="{service_name}"
                          Start="install"
                          Stop="both"
                          Remove="uninstall"
                          Wait="yes" />
          <!-- A crashed indexer must come back without a user opening the GUI and without UAC. The
               SCM restart policy is part of the installation, not a runtime preference. -->
          <util:ServiceConfig ServiceName="{service_name}"
                              FirstFailureActionType="restart"
                              SecondFailureActionType="restart"
                              ThirdFailureActionType="restart"
                              RestartServiceDelayInSeconds="5"
                              ResetPeriodInDays="1" />
        </Component>

"#
                ),
            }
        }
        cairn_setup::PRODUCT_CLI => {
            let id = "CairnCliComponent";
            MsiPlacement::Component {
                id,
                xml: format!(
                    r#"        <Component Id="{id}" Guid="C3D4E5F6-A7B8-4C9D-0E1F-2A3B4C5D6E7F">
          <File Id="CairnCliExe" Source="{name}" KeyPath="yes" />
        </Component>

"#
                ),
            }
        }
        cairn_setup::PRODUCT_WORKER => {
            let id = "CairnWorkerComponent";
            MsiPlacement::Component {
                id,
                xml: format!(
                    r#"        <Component Id="{id}" Guid="D4E5F6A7-B8C9-4D0E-1F2A-3B4C5D6E7F80">
          <File Id="CairnWorkerExe" Source="{name}" KeyPath="yes" />
        </Component>

"#
                ),
            }
        }
        cairn_setup::PRODUCT_SETUP => MsiPlacement::PayloadOnly,
        cairn_setup::PRODUCT_UNINSTALLER => {
            let id = "CairnUninstallerComponent";
            MsiPlacement::Component {
                id,
                xml: format!(
                    r#"        <!-- The visible maintenance entry. The file is the NSH uninstaller and the registry block
             is the only Cairn entry Apps & features shows. The cleanup helper removes the folder
             and the data outside the MSI after this process exits. -->
        <Component Id="{id}" Guid="F6A7B8C9-D0E1-4F2A-B3C4-D5E6F7A8B9C0">
          <File Id="CairnUninstallerExe" Source="{name}" KeyPath="yes" />
          <RegistryValue Root="HKLM"
                         Key="{arp_key}"
                         Name="DisplayName" Type="string" Value="Cairn" />
          <RegistryValue Root="HKLM"
                         Key="{arp_key}"
                         Name="DisplayVersion" Type="string" Value="[ProductVersion]" />
          <RegistryValue Root="HKLM"
                         Key="{arp_key}"
                         Name="Publisher" Type="string" Value="Cairn Contributors" />
          <RegistryValue Root="HKLM"
                         Key="{arp_key}"
                         Name="DisplayIcon" Type="string" Value="[INSTALLFOLDER]Cairn.exe,0" />
          <RegistryValue Root="HKLM"
                         Key="{arp_key}"
                         Name="InstallLocation" Type="string" Value="[INSTALLFOLDER]" />
          <RegistryValue Root="HKLM"
                         Key="{arp_key}"
                         Name="UninstallString" Type="string"
                         Value="&quot;[INSTALLFOLDER]CairnUninstall.exe&quot;" />
          <RegistryValue Root="HKLM"
                         Key="{arp_key}"
                         Name="QuietUninstallString" Type="string"
                         Value="&quot;[INSTALLFOLDER]CairnUninstall.exe&quot; --quiet" />
          <RegistryValue Root="HKLM"
                         Key="{arp_key}"
                         Name="NoModify" Type="integer" Value="1" />
          <RegistryValue Root="HKLM"
                         Key="{arp_key}"
                         Name="NoRepair" Type="integer" Value="1" />
          <RegistryValue Root="HKLM" Key="{product_key}"
                         Name="Version" Type="string" Value="[ProductVersion]" />
          <RegistryValue Root="HKLM" Key="{product_key}"
                         Name="InstallFolder" Type="string" Value="[INSTALLFOLDER]" />
          <RegistryValue Root="HKLM" Key="{product_key}"
                         Name="ProductCode" Type="string" Value="[ProductCode]" />
          <RemoveRegistryKey Root="HKLM"
                             Key="{arp_key}"
                             Action="removeOnUninstall" />
          <RemoveRegistryKey Root="HKLM" Key="{product_key}" Action="removeOnUninstall" />
        </Component>

"#
                ),
            }
        }
        other => {
            return Err(format!(
                "product file {other} has no MSI component; add one to `msi_placement` before packaging"
            ));
        }
    };
    Ok(placement)
}

fn product_components(service_name: &str) -> Result<(String, String), String> {
    let mut components = String::new();
    let mut references = String::new();
    for name in cairn_setup::PRODUCT_FILES {
        match msi_placement(name, service_name)? {
            MsiPlacement::Component { id, xml } => {
                components.push_str(&xml);
                references.push_str(&format!("      <ComponentRef Id=\"{id}\" />\n"));
            }
            MsiPlacement::PayloadOnly => {}
        }
    }
    Ok((components, references))
}

fn generate_wix_template(wxs_path: &Path) -> Result<(), Box<dyn Error>> {
    let product_version = crate::versioning::msi_version(CAIRN_VERSION)
        .map_err(|err| -> Box<dyn Error> { err.into() })?;
    let (product_components, component_refs) = product_components(cairn_setup::SERVICE_NAME)
        .map_err(|err| -> Box<dyn Error> { err.into() })?;
    let wxs_content = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<Wix xmlns="http://wixtoolset.org/schemas/v4/wxs"
     xmlns:util="http://wixtoolset.org/schemas/v4/wxs/util">
  <Package Name="Cairn"
           Manufacturer="Cairn Contributors"
           Version="{version}"
           Language="1033"
           Scope="perMachine"
           Compressed="yes"
           UpgradeCode="{upgrade_code}">
    <MajorUpgrade Schedule="afterInstallInitialize"
                  AllowSameVersionUpgrades="yes"
                  DowngradeErrorMessage="A newer version of Cairn is already installed." />
    <MediaTemplate EmbedCab="yes" />
    <Binary Id="CairnInstallGuard" SourceFile="{guard}" />
    <Icon Id="CairnIcon.ico" SourceFile="{icon}" />
    <Property Id="ARPPRODUCTICON" Value="CairnIcon.ico" />
    <!-- The MSI's own Apps & features entry stays hidden. The NSH uninstaller owns the one
         visible entry below, so a person never sees two Cairn products or two uninstall paths. -->
    <Property Id="ARPSYSTEMCOMPONENT" Value="1" />
    <Property Id="REBOOT" Value="ReallySuppress" />

    <StandardDirectory Id="ProgramFiles64Folder">
      <Directory Id="INSTALLFOLDER" Name="Cairn">
{product_components}
        <!-- A real CLI must be callable by name. The machine PATH entry is removed with the
             component on uninstall. -->
        <Component Id="CairnPathComponent" Guid="A7B8C9D0-E1F2-4A3B-C4D5-E6F7A8B9C0D1">
          <Environment Id="CairnPathEntry"
                       Name="PATH"
                       Value="[INSTALLFOLDER]"
                       Part="last"
                       Action="set"
                       System="yes" />
          <RegistryValue Root="HKLM" Key="{product_key}"
                         Name="PathEntry" Type="integer" Value="1" KeyPath="yes" />
        </Component>

        <!-- Machine-wide key path and start-menu folder cleanup. Keeping this component under
             INSTALLFOLDER (rather than under the per-user ProgramMenuFolder) is what allows an
             HKLM key path in a perMachine package. -->
        <Component Id="CairnStartMenuComponent" Guid="E5F6A7B8-C9D0-4E1F-A2B3-C4D5E6F7A8B9">
          <RemoveFolder Id="RemoveApplicationProgramsFolder"
                        Directory="ApplicationProgramsFolder"
                        On="uninstall" />
          <RegistryValue Root="HKLM"
                         Key="{product_key}"
                         Name="StartMenuFolder"
                         Type="integer"
                         Value="1"
                         KeyPath="yes" />
        </Component>
      </Directory>
    </StandardDirectory>

    <!-- The shortcuts above install into this directory; it is only removed when empty. -->
    <StandardDirectory Id="ProgramMenuFolder">
      <Directory Id="ApplicationProgramsFolder" Name="Cairn" />
    </StandardDirectory>

    <Feature Id="MainApplication" Title="Cairn" Level="1">
{component_refs}      <ComponentRef Id="CairnPathComponent" />
      <ComponentRef Id="CairnStartMenuComponent" />
    </Feature>

    <!-- The installed service is auto-start, but a crash or a manual stop must not leave a
         non-administrator unable to use the app. Grant Interactive Users SERVICE_START (RP) while
         keeping stop/config rights with SYSTEM and Administrators. -->
    <!-- The setup UI validates the path, but the published MSI can be run without it. The guard
         revalidates the property the MSI received so a LocalSystem service can never be installed
         into a user-writable folder. -->
    <CustomAction Id="ValidateInstallFolder"
                  BinaryRef="CairnInstallGuard"
                  ExeCommand="--install-dir &quot;[INSTALLFOLDER]/&quot; --program-files &quot;[ProgramFiles64Folder]/&quot;"
                  Execute="immediate"
                  Return="check" />
    <CustomAction Id="GrantInteractiveServiceStart"
                  Directory="SystemFolder"
                  ExeCommand="sc.exe sdset {service_name} D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWRPLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)"
                  Execute="deferred"
                  Impersonate="no"
                  Return="check" />
    <InstallExecuteSequence>
      <Custom Action="ValidateInstallFolder"
              After="CostFinalize"
              Condition="NOT REMOVE~=&quot;ALL&quot;" />
      <Custom Action="GrantInteractiveServiceStart"
              After="StartServices"
              Condition="NOT REMOVE~=&quot;ALL&quot;" />
    </InstallExecuteSequence>
  </Package>
</Wix>
"#,
        version = product_version,
        upgrade_code = cairn_setup::MSI_UPGRADE_CODE,
        service_name = cairn_setup::SERVICE_NAME,
        icon = ICON_NAME,
        guard = GUARD_NAME,
        product_key = cairn_setup::PRODUCT_REGISTRY_KEY,
        product_components = product_components,
        component_refs = component_refs
    );

    fs::write(wxs_path, wxs_content)?;
    Ok(())
}

fn sha256_file_digest(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};

    let file =
        fs::File::open(path).map_err(|err| format!("failed to open {}: {err}", path.display()))?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = reader
            .read(&mut buf)
            .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(cairn_setup::encode_lower_hex(&hasher.finalize()))
}

fn generate_sha256sums(staging_dir: &Path, sums_path: &Path) -> Result<(), Box<dyn Error>> {
    let targets: Vec<&'static str> = RELEASE_ARTIFACTS
        .into_iter()
        .filter(|name| *name != SHA256SUMS_NAME)
        .collect();
    for file_name in &targets {
        require_artifact(&staging_dir.join(file_name), "SHA-256 manifest")?;
    }

    let entries = std::thread::scope(|scope| {
        let handles: Vec<_> = targets
            .into_iter()
            .map(|file_name| {
                let file_path = staging_dir.join(file_name);
                scope.spawn(move || {
                    sha256_file_digest(&file_path).map(|digest| format!("{digest}  {file_name}"))
                })
            })
            .collect();
        let mut results = Vec::with_capacity(handles.len());
        for handle in handles {
            match handle.join() {
                Ok(Ok(line)) => results.push(line),
                Ok(Err(err)) => return Err::<Vec<String>, Box<dyn Error>>(err.into()),
                Err(_) => return Err("SHA-256 hashing thread panicked".into()),
            }
        }
        Ok(results)
    })?;

    let sums_content = entries.join("\n") + "\n";
    fs::write(sums_path, sums_content)?;
    Ok(())
}

#[cfg(test)]
mod tests;

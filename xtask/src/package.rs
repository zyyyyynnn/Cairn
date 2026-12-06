// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Cairn release packaging automation.
//! Builds a WiX v5 MSI and wraps it in the GPUI setup front end (`CairnSetup.exe`). The MSI remains
//! the transaction engine; the setup binary carries it as a verified payload and owns the visible
//! maintenance flow. Packaging is fail-closed: a missing WiX toolset, manifest tool, binary, or a
//! failed build leaves the previous release untouched. Post-link `mt.exe` manifest injection stays
//! required for `CairnSetup.exe` and `CairnUninstall.exe` because upstream `gpui-pre` embeds an
//! `asInvoker` manifest inside `gpui.lib` ahead of crate resources.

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
pub const MSI_NAME: &str = "cairn.msi";
pub const WIX_TEMPLATE_NAME: &str = "cairn.wxs";
pub const SHA256SUMS_NAME: &str = "SHA256SUMS.txt";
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

const OBSOLETE_ARTIFACTS: [&str; 4] = ["bundle.wxs", "theme.xml", "zh-CN.wxl", "cairn.yaml"];

const ICON_NAME: &str = "cairn.ico";
pub const LOGO_NAME: &str = "cairn-64.png";

/// Executes the full packaging workflow into `out_dir`.
///
/// Binaries are read from `CAIRN_BIN_DIR` when set, otherwise from `target/release` of the
/// workspace. The WiX executable is taken from `CAIRN_WIX` when set, otherwise from `PATH`.
pub fn run_package<P: AsRef<Path>>(out_dir: P) -> Result<(), Box<dyn Error>> {
    validate_package_version()?;
    let compression = msi_compression_from_env()?;
    let workspace_root = workspace_root();
    let bin_dir = std::env::var_os("CAIRN_BIN_DIR").map_or_else(
        || workspace_root.join("target").join("release"),
        PathBuf::from,
    );

    run_package_with(
        out_dir.as_ref(),
        &bin_dir,
        &wix_executable(),
        &mt_executable(),
        compression,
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
) -> Result<(), Box<dyn Error>> {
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
    print!("{}", cfg.render(mode, 2));

    check_binaries(&bin_dir)?;
    check_wix(wix)?;

    let staging_dir = create_staging_dir(&out_dir)?;
    let outcome = build_package(&staging_dir, &bin_dir, wix, mt, msi_compression)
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
    wix: &Path,
    mt: &Path,
    msi_compression: Option<&str>,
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

    copy_binaries(bin_dir, staging_dir)?;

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

    let msi_started = Instant::now();
    let msi_path = staging_dir.join(MSI_NAME);
    let mut msi_cmd = Command::new(wix);
    msi_cmd
        .current_dir(staging_dir)
        .arg("build")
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
        .arg("WixToolset.Util.wixext")
        .arg("-bindpath")
        .arg(staging_dir)
        .arg("-o")
        .arg(&msi_path)
        .arg(&wxs_path);
    run_command(&mut msi_cmd, "WiX MSI build")?;
    require_artifact(&msi_path, "WiX MSI build")?;
    let msi_elapsed = msi_started.elapsed();

    let setup_started = Instant::now();
    let setup_path = staging_dir.join(SETUP_EXE_NAME);
    cairn_setup::payload::append_payload(&setup_path, &msi_path)
        .map_err(|error| format!("embed the MSI into {}: {error}", setup_path.display()))?;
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

fn copy_binaries(bin_dir: &Path, staging_dir: &Path) -> Result<(), Box<dyn Error>> {
    let names: Vec<&'static str> = package_binaries().collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = names
            .into_iter()
            .map(|name| {
                let source = bin_dir.join(name);
                let dest = staging_dir.join(name);
                let mutable = matches!(name, SETUP_EXE_NAME | UNINSTALLER_NAME);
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

    for name in OBSOLETE_ARTIFACTS {
        let path = out_dir.join(name);
        if path.exists() {
            let _ = fs::remove_file(path);
        }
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

fn check_wix(wix: &Path) -> Result<(), Box<dyn Error>> {
    let output = Command::new(wix).arg("--version").output().map_err(|err| {
        format!(
            "WiX Toolset 5 executable `{}` could not be started: {err}. \
             Install WiX 5 (`dotnet tool install --global wix --version 5.0.2`) and ensure it is on PATH, \
             or set CAIRN_WIX to wix.exe.",
            wix.display()
        )
    })?;
    if !output.status.success() {
        return Err(format!(
            "WiX Toolset 5 executable `{}` failed `--version` ({}): {}",
            wix.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }

    Ok(())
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
                    r#"        <!-- The visible maintenance entry. The file is the GPUI uninstaller and the registry block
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
    let (product_components, component_refs) =
        product_components(cairn_protocol::message::SERVICE_NAME)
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
    <!-- The MSI's own Apps & features entry stays hidden. The GPUI uninstaller owns the one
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
        service_name = cairn_protocol::message::SERVICE_NAME,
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
    Ok(cairn_protocol::encode_lower_hex(&hasher.finalize()))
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

/// Computes the SHA-256 digest of `data` as lowercase hex.
pub fn sha256_digest(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    cairn_protocol::encode_lower_hex(&Sha256::digest(data))
}

#[cfg(test)]
mod tests {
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
        fs::write(
            &fake_wix,
            format!(
                "@echo off\r\n\
                 if \"%~1\"==\"--version\" (\r\n\
                   echo 5.0.2\r\n\
                   exit /b 0\r\n\
                 )\r\n\
                 echo %* > \"{}\"\r\n\
                 echo simulated WiX build failure 1>&2\r\n\
                 exit /b 1\r\n",
                args_log.display()
            ),
        )
        .expect("write fake WiX");

        let dist = temp_dir.path().join("dist");
        let (old_msi, old_setup) = write_old_release(&dist);

        let err = run_package_with(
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
        let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let failing_exe = PathBuf::from(system_root)
            .join("System32")
            .join("where.exe");
        if !failing_exe.is_file() {
            return;
        }

        let temp_dir = tempfile::tempdir().expect("tempdir");
        let bin_dir = temp_dir.path().join("bin");
        write_fake_binaries(&bin_dir);

        let err = run_package_with(
            &temp_dir.path().join("dist"),
            &bin_dir,
            &failing_exe,
            Path::new("mt.exe"),
            None,
        )
        .expect_err("a failing WiX process must fail packaging");

        assert!(err.to_string().contains("WiX"), "unexpected error: {err}");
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
                fs::write(staging.join(name), format!("content of {name}"))
                    .expect("write artifact");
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

    #[test]
    #[ignore = "requires WiX 5, mt.exe, and release binaries in target/release"]
    fn real_package_builds_msi_and_setup() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let dist = temp_dir.path().join("dist");
        fs::create_dir_all(&dist).expect("create dist");
        for obsolete in OBSOLETE_ARTIFACTS {
            fs::write(dist.join(obsolete), b"retired artifact").expect("seed a retired artifact");
        }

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
        for obsolete in OBSOLETE_ARTIFACTS {
            assert!(
                !dist.join(obsolete).exists(),
                "the retired artifact {obsolete} must not remain in dist/"
            );
        }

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
        validate.args(["msi", "validate"]).arg(&msi_path);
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
            .args(["msi", "decompile"])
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
            decompiled.contains("Start=\"install\"")
                && decompiled.contains("Account=\"LocalSystem\"")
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
            decompiled.contains("ForceDeleteOnUninstall")
                || decompiled.contains("RemoveRegistryKey")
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
}

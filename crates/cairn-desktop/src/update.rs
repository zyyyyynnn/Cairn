// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Signed NSH manifest downloads: verifies `latest.json` through
//! `nsh-updater`, downloads its Windows installer asset, and hands it to the
//! elevated silent installer. Checking and OTA packages live in `nsh/updater`.

use std::path::{Path, PathBuf};
use std::time::Duration;

mod winhttp;

use crate::elevation::{
    ElevationError, InstallerLockError, launch_elevated_installer, lock_verified_installer,
};
use cairn_protocol::product;
use semver::Version;

pub const REPOSITORY_URL: &str = "https://github.com/zyyyyynnn/Cairn";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn current_version() -> String {
    #[cfg(debug_assertions)]
    if let Ok(version) = std::env::var("CAIRN_UPDATE_FAKE_VERSION") {
        let version = version.trim();
        if !version.is_empty() {
            return version.to_string();
        }
    }
    CURRENT_VERSION.to_string()
}

const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_SIGNATURE_BYTES: u64 = 64 * 1024;
const MAX_SETUP_BYTES: u64 = 256 * 1024 * 1024;
const PENDING_VERSION_FILE: &str = "update-target.txt";
const TRUSTED_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadedApp {
    pub version: String,
    pub path: PathBuf,
    pub sha256: String,
    pub size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallLaunchOutcome {
    Launched,
    Cancelled,
    VerifyFailed,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateError {
    Network,
    Response,
    Data,
    Download,
    Verify,
}

fn user_agent() -> String {
    format!("Cairn/{}", current_version())
}

fn updater_config(current: &str) -> nsh_updater::Config {
    let mut config = nsh_updater::Config::default();
    config.id = product::APP_ID.to_string();
    config.version = current.to_string();
    config.github = Some(product::UPDATE_GITHUB_REPO.to_string());
    config.public_key = Some(product::UPDATE_PUBLIC_KEY.to_string());
    config
}

fn parse_available(
    manifest: &[u8],
    signature: &[u8],
    current: &str,
) -> Result<Option<nsh_updater::Available>, UpdateError> {
    let config = updater_config(current);
    match config.check(manifest, Some(signature), &nsh_updater::platform()) {
        Ok(available) => Ok(available),
        Err(error) => {
            tracing::warn!("update manifest rejected: {error}");
            Err(UpdateError::Data)
        }
    }
}

fn fetch_bytes(
    client: &winhttp::Client,
    url: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, UpdateError> {
    let mut body = Vec::new();
    let status = client
        .get(url, TRUSTED_HOSTS, &[], max_bytes, |chunk| {
            body.extend_from_slice(chunk);
            Ok(())
        })
        .map_err(|_| UpdateError::Network)?;
    match status {
        200..300 => Ok(body),
        _ => Err(UpdateError::Response),
    }
}

pub async fn download_app_update(
    received: impl FnMut(u64, Option<u64>) + Send + 'static,
) -> Result<Option<DownloadedApp>, UpdateError> {
    tokio::task::spawn_blocking(move || download_app_update_blocking(received))
        .await
        .map_err(|_| UpdateError::Download)?
}

fn download_app_update_blocking(
    mut received: impl FnMut(u64, Option<u64>),
) -> Result<Option<DownloadedApp>, UpdateError> {
    use std::io::Write as _;

    let config = updater_config(&current_version());
    let client =
        winhttp::Client::open(&user_agent(), CHECK_TIMEOUT).map_err(|_| UpdateError::Network)?;
    let manifest = fetch_bytes(&client, &config.manifest_url(), MAX_MANIFEST_BYTES)?;
    let signature_url = config.signature_url().ok_or(UpdateError::Data)?;
    let signature = fetch_bytes(&client, &signature_url, MAX_SIGNATURE_BYTES)?;
    let Some(available) = parse_available(&manifest, &signature, &current_version())? else {
        return Ok(None);
    };
    let expected = available.sha256.clone().ok_or(UpdateError::Data)?;
    if available.size.is_some_and(|size| size > MAX_SETUP_BYTES) {
        return Err(UpdateError::Data);
    }

    let dir = updates_dir();
    std::fs::create_dir_all(&dir).map_err(|_| UpdateError::Download)?;
    cleanup_updates_dir(&dir);
    let stem = format!(
        "{}-{}",
        product::SETUP_EXE_NAME.trim_end_matches(".exe"),
        safe_version(&available.version)
    );
    let setup_path = dir.join(format!("{stem}.exe"));

    let (staged, mut file) = cairn_core::atomic_file::StagedFile::create(&dir, &stem)
        .map_err(|_| UpdateError::Download)?;
    let mut verifier = nsh_updater::Download::new(&expected, available.size);
    let mut written = 0;

    let client = winhttp::Client::open(&user_agent(), DOWNLOAD_TIMEOUT)
        .map_err(|_| UpdateError::Download)?;
    let result = (|| {
        let status = client
            .get(
                &available.url,
                TRUSTED_HOSTS,
                &[],
                MAX_SETUP_BYTES,
                |chunk| {
                    file.write_all(chunk)?;
                    verifier.update(chunk).map_err(std::io::Error::other)?;
                    written += chunk.len() as u64;
                    received(written, available.size);
                    Ok(())
                },
            )
            .map_err(|_| UpdateError::Download)?;
        if !(200..300).contains(&status) {
            return Err(UpdateError::Download);
        }
        file.flush().map_err(|_| UpdateError::Download)?;
        file.sync_all().map_err(|_| UpdateError::Download)?;
        verifier.finish().map_err(|_| UpdateError::Verify)?;
        Ok(())
    })();

    drop(file);
    result?;
    staged
        .commit(&setup_path)
        .map_err(|_| UpdateError::Download)?;
    Ok(Some(DownloadedApp {
        version: available.version,
        path: setup_path,
        sha256: expected,
        size: available.size,
    }))
}

fn normalize_version(tag: &str) -> String {
    tag.trim().trim_start_matches(['v', 'V']).to_string()
}

fn safe_version(version: &str) -> String {
    version
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
        .collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (Ok(candidate), Ok(current)) = (
        Version::parse(&normalize_version(candidate)),
        Version::parse(&normalize_version(current)),
    ) else {
        return false;
    };
    candidate.cmp_precedence(&current) == std::cmp::Ordering::Greater
}

fn updates_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join("Cairn")
        .join("updates")
}

fn pending_version_path() -> PathBuf {
    updates_dir()
        .parent()
        .map_or_else(std::env::temp_dir, Path::to_path_buf)
        .join(PENDING_VERSION_FILE)
}

fn write_pending_version(version: &str) {
    let path = pending_version_path();
    if let Some(parent) = path.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        tracing::warn!(
            "Failed to create pending-update directory {}: {err}",
            parent.display()
        );
        return;
    }
    if let Err(err) = std::fs::write(&path, version) {
        tracing::warn!(
            "Failed to write pending update marker {}: {err}",
            path.display()
        );
    }
}

fn remove_pending_version() {
    let _ = std::fs::remove_file(pending_version_path());
}

fn cleanup_updates_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let prefix = format!("{}-", product::SETUP_EXE_NAME.trim_end_matches(".exe"));
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with(&prefix)
            && (name.ends_with(".exe") || name.ends_with(".tmp"))
            && let Err(err) = std::fs::remove_file(entry.path())
            && !matches!(
                err.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
            )
        {
            tracing::debug!("Failed to remove stale update file {name}: {err}");
        }
    }
}

pub fn take_pending_update_target() -> Option<String> {
    cleanup_updates_dir(&updates_dir());
    let path = pending_version_path();
    let target = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(path);
    let target = normalize_version(&target);
    if target.is_empty() {
        None
    } else {
        Some(target)
    }
}

pub fn verify_and_launch_installer(
    path: &Path,
    expected_sha256: &str,
    version: &str,
) -> InstallLaunchOutcome {
    let installer = match lock_verified_installer(path, expected_sha256) {
        Ok(installer) => installer,
        Err(InstallerLockError::HashMismatch) => return InstallLaunchOutcome::VerifyFailed,
        Err(error) => return InstallLaunchOutcome::Failed(error.to_string()),
    };
    write_pending_version(version);
    let outcome = launch_elevated_installer(path, expected_sha256);
    drop(installer);
    if outcome.is_err() {
        remove_pending_version();
    }
    match outcome {
        Ok(()) => InstallLaunchOutcome::Launched,
        Err(ElevationError::Cancelled) => InstallLaunchOutcome::Cancelled,
        Err(ElevationError::Failed { message, .. }) => InstallLaunchOutcome::Failed(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = include_str!("../tests/fixtures/signed-latest.json");
    const SIGNATURE: &str = include_str!("../tests/fixtures/signed-latest.json.sig");

    #[test]
    fn a_signed_manifest_offers_its_windows_asset_only_to_older_versions() {
        let available = parse_available(
            MANIFEST.as_bytes(),
            SIGNATURE.trim().as_bytes(),
            &current_version(),
        )
        .expect("signed manifest")
        .expect("newer version");
        assert_eq!(available.version, "1.0.0");
        assert_eq!(
            available.sha256.as_deref(),
            Some("8687aa6d20efe3621c3b689984db0c9adebb383accc870ff9e524f266faba398")
        );
        assert_eq!(available.size, Some(22));
        assert!(available.url.ends_with("Cairn-1.0.0-windows-x86_64.zip"));
        assert!(
            parse_available(MANIFEST.as_bytes(), SIGNATURE.trim().as_bytes(), "1.0.0")
                .expect("same version")
                .is_none(),
            "the same or an older version is never offered"
        );
        assert!(
            parse_available(MANIFEST.as_bytes(), SIGNATURE.trim().as_bytes(), "2.0.0")
                .expect("newer current")
                .is_none()
        );
    }

    #[test]
    fn a_tampered_manifest_or_signature_is_rejected() {
        let tampered_body = MANIFEST.replacen("8687aa6d", "00000000", 1);
        assert_eq!(
            parse_available(
                tampered_body.as_bytes(),
                SIGNATURE.trim().as_bytes(),
                &current_version()
            ),
            Err(UpdateError::Data)
        );
        let mut signature = SIGNATURE.trim().as_bytes().to_vec();
        signature[0] = b'A';
        assert_eq!(
            parse_available(MANIFEST.as_bytes(), &signature, &current_version()),
            Err(UpdateError::Data)
        );
        assert_eq!(
            parse_available(MANIFEST.as_bytes(), b"", &current_version()),
            Err(UpdateError::Data),
            "an unsigned manifest is refused once a public key is set"
        );
    }

    #[test]
    fn release_tags_compare_numerically_not_lexically() {
        let v = |parts: &[u64]| {
            parts
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(".")
        };
        assert!(is_newer(&format!("v{}", v(&[1, 1, 10])), &v(&[1, 1, 9])));
        assert!(is_newer(&format!("v{}", v(&[2, 0, 0])), &v(&[1, 9, 9])));
        let current = v(&[1, 1, 0]);
        assert!(!is_newer(&format!("v{current}"), &current));
        assert!(!is_newer(&v(&[0, 0, 9]), &current));
        assert!(!is_newer(&v(&[2]), &v(&[1, 9])));
        let stable = v(&[3, 0, 0]);
        assert!(!is_newer(&format!("{stable}+build.1"), &stable));
        assert!(!is_newer(&stable, &format!("{stable}+build.1")));
        assert!(is_newer(&stable, &format!("{stable}-beta.1")));
        assert!(!is_newer(&format!("{stable}-beta.1"), &stable));
        assert_eq!(
            normalize_version(&format!(" V{} ", v(&[1, 2, 3]))),
            v(&[1, 2, 3])
        );
    }

    #[test]
    fn asset_versions_cannot_escape_the_update_directory() {
        let version = format!("{}.{}.{}", 1, 2, 3);
        assert_eq!(safe_version("v1.2.3/../x"), "v1.2.3..x");
        assert!(safe_version(&version).starts_with(&version));
    }

    #[test]
    fn cleanup_updates_dir_removes_downloaded_installers_and_stages_only() {
        let dir = tempfile::tempdir().expect("tempdir");
        let stale_exe = dir.path().join("CairnSetup-998.0.0.exe");
        let stale_tmp = dir.path().join("CairnSetup-999.0.0.123.0.tmp");
        let keep_file = dir.path().join("notes.txt");
        let keep_dir = dir.path().join("CairnSetup-nested");

        std::fs::write(&stale_exe, b"old installer").expect("write exe");
        std::fs::write(&stale_tmp, b"partial stage").expect("write tmp");
        std::fs::write(&keep_file, b"keep").expect("write unrelated file");
        std::fs::create_dir_all(&keep_dir).expect("create nested dir");

        cleanup_updates_dir(dir.path());

        assert!(
            !stale_exe.exists(),
            "stale setup executable must be removed"
        );
        assert!(
            !stale_tmp.exists(),
            "stale staging temp file must be removed"
        );
        assert!(keep_file.exists(), "unrelated files must stay intact");
        assert!(keep_dir.exists(), "directories must not be removed");
    }

    #[tokio::test]
    #[ignore = "requires network access to the GitHub release manifest"]
    async fn the_update_manifest_reaches_the_release() {
        let _ = download_app_update(|_, _| {})
            .await
            .expect("manifest answered");
    }
}

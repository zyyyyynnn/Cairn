// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! GitHub release checks and verified Windows installer handoff.

use std::path::{Path, PathBuf};
use std::time::Duration;

mod winhttp;

use crate::elevation::{
    ElevationError, InstallerLockError, launch_elevated_installer, lock_verified_installer,
};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const REPOSITORY_URL: &str = "https://github.com/zyyyyynnn/Cairn";
const RELEASES_API: &str = "https://api.github.com/repos/zyyyyynnn/Cairn/releases/latest";
const SETUP_ASSET: &str = cairn_protocol::product::SETUP_EXE_NAME;
const SUMS_ASSET: &str = cairn_protocol::product::SHA256SUMS_NAME;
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
const MAX_API_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_SUMS_BYTES: usize = 1024 * 1024;
const MAX_SETUP_BYTES: u64 = 256 * 1024 * 1024;
const PENDING_VERSION_FILE: &str = "update-target.txt";
const TRUSTED_API_HOSTS: &[&str] = &["api.github.com"];
const TRUSTED_RELEASE_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[derive(Clone, Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    assets: Vec<GitHubAsset>,
}

#[derive(Clone, Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub size: Option<u64>,
    pub setup_url: String,
    pub sums_url: String,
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
    Incomplete,
    Download,
    Verify,
}

fn user_agent() -> String {
    format!("Cairn/{}", current_version())
}

fn validate_release_url(url: &str) -> Result<String, UpdateError> {
    winhttp::HttpsUrl::parse(url, TRUSTED_RELEASE_HOSTS).map_err(|_| UpdateError::Data)?;
    Ok(url.to_string())
}

pub async fn check_latest() -> Result<Option<ReleaseInfo>, UpdateError> {
    tokio::task::spawn_blocking(check_latest_blocking)
        .await
        .map_err(|_| UpdateError::Network)?
}

fn check_latest_blocking() -> Result<Option<ReleaseInfo>, UpdateError> {
    let client =
        winhttp::Client::open(&user_agent(), CHECK_TIMEOUT).map_err(|_| UpdateError::Network)?;
    let mut body = Vec::new();
    let status = client
        .get(
            RELEASES_API,
            TRUSTED_API_HOSTS,
            &[("Accept", "application/vnd.github+json")],
            MAX_API_RESPONSE_BYTES as u64,
            |chunk| {
                body.extend_from_slice(chunk);
                Ok(())
            },
        )
        .map_err(|_| UpdateError::Network)?;

    match status {
        200 => {}
        404 => return Ok(None),
        _ => return Err(UpdateError::Response),
    }

    let body = String::from_utf8(body).map_err(|_| UpdateError::Data)?;
    release_from_json(&body).map(Some)
}

fn release_from_json(body: &str) -> Result<ReleaseInfo, UpdateError> {
    let release: GitHubRelease = serde_json::from_str(body).map_err(|_| UpdateError::Data)?;
    let version = normalize_version(&release.tag_name);
    if Version::parse(&version).is_err() {
        return Err(UpdateError::Data);
    }
    let setup = release
        .assets
        .iter()
        .find(|asset| asset.name == SETUP_ASSET)
        .ok_or(UpdateError::Incomplete)?;
    let sums = release
        .assets
        .iter()
        .find(|asset| asset.name == SUMS_ASSET)
        .ok_or(UpdateError::Incomplete)?;
    let setup_url = validate_release_url(&setup.browser_download_url)?;
    let sums_url = validate_release_url(&sums.browser_download_url)?;
    Ok(ReleaseInfo {
        version,
        size: setup.size,
        setup_url,
        sums_url,
    })
}

pub async fn download_and_verify(
    release: &ReleaseInfo,
    received: impl FnMut(u64) + Send + 'static,
) -> Result<(PathBuf, String), UpdateError> {
    let release = release.clone();
    tokio::task::spawn_blocking(move || download_and_verify_blocking(&release, received))
        .await
        .map_err(|_| UpdateError::Download)?
}

fn download_and_verify_blocking(
    release: &ReleaseInfo,
    mut received: impl FnMut(u64),
) -> Result<(PathBuf, String), UpdateError> {
    use std::io::Write as _;

    let client = winhttp::Client::open(&user_agent(), DOWNLOAD_TIMEOUT)
        .map_err(|_| UpdateError::Download)?;

    let mut sums = Vec::new();
    let status = client
        .get(
            &release.sums_url,
            TRUSTED_RELEASE_HOSTS,
            &[],
            MAX_SUMS_BYTES as u64,
            |chunk| {
                sums.extend_from_slice(chunk);
                Ok(())
            },
        )
        .map_err(|_| UpdateError::Download)?;
    if !(200..300).contains(&status) {
        return Err(UpdateError::Download);
    }
    let sums = String::from_utf8(sums).map_err(|_| UpdateError::Data)?;
    let expected = parse_checksum(&sums, SETUP_ASSET).ok_or(UpdateError::Data)?;

    let dir = updates_dir();
    std::fs::create_dir_all(&dir).map_err(|_| UpdateError::Download)?;
    cleanup_updates_dir(&dir);
    let stem = format!(
        "{}-{}",
        SETUP_ASSET.trim_end_matches(".exe"),
        safe_version(&release.version)
    );
    let setup_path = dir.join(format!("{stem}.exe"));

    let (staged, mut file) = cairn_core::atomic_file::StagedFile::create(&dir, &stem)
        .map_err(|_| UpdateError::Download)?;
    let mut hasher = Sha256::new();
    let mut written = 0;

    let result = (|| {
        let status = client
            .get(
                &release.setup_url,
                TRUSTED_RELEASE_HOSTS,
                &[],
                MAX_SETUP_BYTES,
                |chunk| {
                    file.write_all(chunk)?;
                    hasher.update(chunk);
                    written += chunk.len() as u64;
                    received(written);
                    Ok(())
                },
            )
            .map_err(|_| UpdateError::Download)?;
        if !(200..300).contains(&status) {
            return Err(UpdateError::Download);
        }
        file.flush().map_err(|_| UpdateError::Download)?;
        file.sync_all().map_err(|_| UpdateError::Download)?;

        let actual = cairn_protocol::encode_lower_hex(&hasher.finalize());
        if !actual.eq_ignore_ascii_case(&expected) {
            return Err(UpdateError::Verify);
        }
        Ok(())
    })();

    drop(file);
    result?;
    staged
        .commit(&setup_path)
        .map_err(|_| UpdateError::Download)?;
    Ok((setup_path, expected))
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

fn parse_checksum(sums: &str, file: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?;
        (name == file).then(|| hash.to_string())
    })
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
    let prefix = format!("{}-", SETUP_ASSET.trim_end_matches(".exe"));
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
    fn checksum_parser_reads_the_installer_line_only() {
        let sums = "abc  cairn.msi\ndef  CairnSetup.exe\nghi  SHA256SUMS.txt\n";
        assert_eq!(parse_checksum(sums, "CairnSetup.exe"), Some("def".into()));
        assert_eq!(parse_checksum(sums, "CairnCli.exe"), None);
    }

    #[test]
    fn asset_versions_cannot_escape_the_update_directory() {
        let version = format!("{}.{}.{}", 1, 2, 3);
        assert_eq!(safe_version("v1.2.3/../x"), "v1.2.3..x");
        assert!(safe_version(&version).starts_with(&version));
    }

    #[test]
    fn a_github_release_deserializes_with_its_assets() {
        let version = format!("{}.{}.{}", 1, 2, 3);
        let body = format!(
            r#"{{
                "tag_name":"v{version}",
                "html_url":"https://github.com/zyyyyynnn/Cairn/releases/tag/v{version}",
                "assets":[
                    {{"name":"CairnSetup.exe","size":1048576,"browser_download_url":"https://github.com/zyyyyynnn/Cairn/releases/download/v{version}/CairnSetup.exe"}},
                    {{"name":"SHA256SUMS.txt","browser_download_url":"https://objects.githubusercontent.com/github-production-release-asset/SHA256SUMS.txt"}}
                ]
            }}"#
        );
        let release = release_from_json(&body).expect("valid release");
        assert_eq!(release.version, version);
        assert_eq!(release.size, Some(1048576));
        assert!(release.setup_url.ends_with("CairnSetup.exe"));
        assert!(release.sums_url.ends_with("SHA256SUMS.txt"));
    }

    #[test]
    fn release_tags_must_parse_as_semver_and_publish_both_assets() {
        let version = format!("{}.{}.{}", 1, 2, 3);
        let malformed_version = format!("v{}.{}", 1, 2);
        let malformed = format!(
            r#"{{
                "tag_name":"{malformed_version}",
                "assets":[
                    {{"name":"CairnSetup.exe","browser_download_url":"https://github.com/zyyyyynnn/Cairn/releases/download/{malformed_version}/CairnSetup.exe"}},
                    {{"name":"SHA256SUMS.txt","browser_download_url":"https://github.com/zyyyyynnn/Cairn/releases/download/{malformed_version}/SHA256SUMS.txt"}}
                ]
            }}"#
        );
        assert!(matches!(
            release_from_json(&malformed),
            Err(UpdateError::Data)
        ));

        let missing_sums = format!(
            r#"{{
                "tag_name":"v{version}",
                "assets":[
                    {{"name":"CairnSetup.exe","browser_download_url":"https://github.com/zyyyyynnn/Cairn/releases/download/v{version}/CairnSetup.exe"}}
                ]
            }}"#
        );
        assert!(matches!(
            release_from_json(&missing_sums),
            Err(UpdateError::Incomplete)
        ));

        let missing_setup = format!(
            r#"{{
                "tag_name":"v{version}",
                "assets":[
                    {{"name":"SHA256SUMS.txt","browser_download_url":"https://github.com/zyyyyynnn/Cairn/releases/download/v{version}/SHA256SUMS.txt"}}
                ]
            }}"#
        );
        assert!(matches!(
            release_from_json(&missing_setup),
            Err(UpdateError::Incomplete)
        ));
    }

    #[test]
    fn untrusted_or_non_https_release_urls_are_rejected() {
        let version = format!("{}.{}.{}", 1, 2, 3);
        assert!(
            validate_release_url(
                "https://release-assets.githubusercontent.com/assets/CairnSetup.exe"
            )
            .is_ok()
        );
        for bad in [
            format!(
                "http://github.com/zyyyyynnn/Cairn/releases/download/v{version}/CairnSetup.exe"
            ),
            "https://example.invalid/CairnSetup.exe".to_string(),
            "https://evil-github.com/CairnSetup.exe".to_string(),
            "https://user@github.com/CairnSetup.exe".to_string(),
            "https://github.com:8443/CairnSetup.exe".to_string(),
        ] {
            assert!(
                matches!(validate_release_url(&bad), Err(UpdateError::Data)),
                "{bad} must be rejected"
            );
        }

        let untrusted_asset = format!(
            r#"{{
                "tag_name":"v{version}",
                "assets":[
                    {{"name":"CairnSetup.exe","browser_download_url":"https://example.invalid/CairnSetup.exe"}},
                    {{"name":"SHA256SUMS.txt","browser_download_url":"https://github.com/zyyyyynnn/Cairn/releases/download/v{version}/SHA256SUMS.txt"}}
                ]
            }}"#
        );
        assert!(matches!(
            release_from_json(&untrusted_asset),
            Err(UpdateError::Data)
        ));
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
    #[ignore = "requires network access to the GitHub releases API"]
    async fn the_update_check_reaches_the_release_api() {
        let _ = check_latest().await.expect("the release API answers");
    }
}

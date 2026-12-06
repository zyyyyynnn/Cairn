// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Manual in-app updates: read the latest stable GitHub release, download the installer and its
//! checksum, verify it, then hand off to the silent installer. The installer restarts Cairn; the
//! target version is kept in `LocalAppData` so the next launch can report success or failure.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::app::{CairnApp, WindowLifecycle};
use crate::service::elevation::{
    ElevationError, InstallerLockError, launch_elevated_installer, lock_verified_installer,
};
use crate::service::ipc_tasks::get_tokio_runtime;
use crate::shell::command_groups::MenuGroup;
use crate::shell::i18n::I18nManager;
use fluent_bundle::FluentArgs;
use gpui_kit::gpui::*;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub(crate) const REPOSITORY_URL: &str = "https://github.com/zyyyyynnn/Cairn";
const RELEASES_API: &str = "https://api.github.com/repos/zyyyyynnn/Cairn/releases/latest";
const SETUP_ASSET: &str = "CairnSetup.exe";
const SUMS_ASSET: &str = "SHA256SUMS.txt";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

fn current_version() -> String {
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReleaseInfo {
    pub(crate) version: String,
    pub(crate) setup_url: String,
    pub(crate) sums_url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum UpdateState {
    #[default]
    Idle,
    Checking,
    Available(ReleaseInfo),
    Downloading(ReleaseInfo),
    ReadyToInstall {
        release: ReleaseInfo,
        path: PathBuf,
        expected_sha256: String,
    },
    Installing(ReleaseInfo),
}

impl UpdateState {
    pub(crate) fn is_checking(&self) -> bool {
        matches!(self, Self::Checking)
    }

    pub(crate) fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading(_) | Self::Installing(_)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum InstallLaunchOutcome {
    Launched,
    Cancelled,
    VerifyFailed,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UpdateError {
    Network,
    Response,
    Data,
    Incomplete,
    Download,
    Verify,
}

fn validate_trusted_url(url: &str, allowed_hosts: &[&str]) -> Result<reqwest::Url, UpdateError> {
    let parsed = reqwest::Url::parse(url).map_err(|_| UpdateError::Data)?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
    {
        return Err(UpdateError::Data);
    }
    let host = parsed
        .host_str()
        .map(str::to_ascii_lowercase)
        .ok_or(UpdateError::Data)?;
    if !allowed_hosts
        .iter()
        .any(|allowed| host.eq_ignore_ascii_case(allowed))
    {
        return Err(UpdateError::Data);
    }
    Ok(parsed)
}

fn validate_release_url(url: &str) -> Result<reqwest::Url, UpdateError> {
    validate_trusted_url(url, TRUSTED_RELEASE_HOSTS)
}

fn host_is_trusted(url: &reqwest::Url, allowed_hosts: &[&str]) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.host_str().is_some_and(|host| {
            allowed_hosts
                .iter()
                .any(|allowed| host.eq_ignore_ascii_case(allowed))
        })
}

fn client_with_timeout(
    timeout: Duration,
    allowed_hosts: &'static [&'static str],
) -> Result<reqwest::Client, UpdateError> {
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 8 {
            attempt.error("too many update redirects")
        } else if !host_is_trusted(attempt.url(), allowed_hosts) {
            attempt.error("untrusted update redirect target")
        } else {
            attempt.follow()
        }
    });
    reqwest::Client::builder()
        .https_only(true)
        .min_tls_version(reqwest::tls::Version::TLS_1_2)
        .user_agent(format!("Cairn/{}", current_version()))
        .timeout(timeout)
        .redirect(policy)
        .build()
        .map_err(|_| UpdateError::Network)
}

fn api_client() -> Result<reqwest::Client, UpdateError> {
    client_with_timeout(CHECK_TIMEOUT, TRUSTED_API_HOSTS)
}

async fn read_bounded_text(
    mut response: reqwest::Response,
    max_bytes: usize,
    size_error: UpdateError,
) -> Result<String, UpdateError> {
    if response
        .content_length()
        .is_some_and(|len| len > max_bytes as u64)
    {
        return Err(size_error);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| size_error)? {
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(size_error);
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| UpdateError::Data)
}

async fn check_latest() -> Result<Option<ReleaseInfo>, UpdateError> {
    let _ = validate_trusted_url(RELEASES_API, TRUSTED_API_HOSTS)?;
    let response = api_client()?
        .get(RELEASES_API)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| UpdateError::Network)?;

    match response.status().as_u16() {
        200 => {}
        404 => return Ok(None),
        _ => return Err(UpdateError::Response),
    }

    let body = read_bounded_text(response, MAX_API_RESPONSE_BYTES, UpdateError::Network).await?;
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
        setup_url: setup_url.into(),
        sums_url: sums_url.into(),
    })
}

async fn download_and_verify(release: &ReleaseInfo) -> Result<(PathBuf, String), UpdateError> {
    use tokio::io::AsyncWriteExt as _;

    let sums_url = validate_release_url(&release.sums_url).map_err(|_| UpdateError::Download)?;
    let setup_url = validate_release_url(&release.setup_url).map_err(|_| UpdateError::Download)?;
    let client = client_with_timeout(DOWNLOAD_TIMEOUT, TRUSTED_RELEASE_HOSTS)?;
    let sums_response = client
        .get(sums_url)
        .send()
        .await
        .map_err(|_| UpdateError::Download)?
        .error_for_status()
        .map_err(|_| UpdateError::Download)?;
    let sums = read_bounded_text(sums_response, MAX_SUMS_BYTES, UpdateError::Download).await?;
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

    let (staged, file) = crate::shell::staged_file::StagedFile::create(&dir, &stem)
        .map_err(|_| UpdateError::Download)?;
    let mut file = tokio::fs::File::from_std(file);

    let result = async {
        let mut response = client
            .get(setup_url)
            .send()
            .await
            .map_err(|_| UpdateError::Download)?
            .error_for_status()
            .map_err(|_| UpdateError::Download)?;
        if response
            .content_length()
            .is_some_and(|len| len > MAX_SETUP_BYTES)
        {
            return Err(UpdateError::Download);
        }
        let mut downloaded_bytes = 0u64;
        let mut hasher = Sha256::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| UpdateError::Download)? {
            downloaded_bytes = downloaded_bytes
                .checked_add(chunk.len() as u64)
                .filter(|&len| len <= MAX_SETUP_BYTES)
                .ok_or(UpdateError::Download)?;
            hasher.update(&chunk);
            file.write_all(&chunk)
                .await
                .map_err(|_| UpdateError::Download)?;
        }
        file.flush().await.map_err(|_| UpdateError::Download)?;
        file.sync_all().await.map_err(|_| UpdateError::Download)?;

        let actual = cairn_protocol::encode_lower_hex(&hasher.finalize());
        if !actual.eq_ignore_ascii_case(&expected) {
            return Err(UpdateError::Verify);
        }
        Ok(())
    }
    .await;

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

fn is_newer(candidate: &str, current: &str) -> bool {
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

pub(crate) fn take_pending_update_target() -> Option<String> {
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

impl CairnApp {
    pub(crate) fn schedule_startup_notices(
        &mut self,
        hotkey_unavailable: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let runtime_ports = self.runtime_ports.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        get_tokio_runtime().spawn_blocking(move || {
            let _ = tx.send(runtime_ports.take_pending_update_target());
        });
        cx.spawn(async move |this, cx| {
            let target = rx.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                let notice_shown = match target {
                    Some(target) => this.show_update_notice_for(&target, cx),
                    None => false,
                };
                if hotkey_unavailable && !notice_shown {
                    let title = this.i18n.get_text("hotkey_unavailable_title");
                    let message = this.i18n.get_text("hotkey_unavailable_message");
                    this.show_info_toast(title, message, cx);
                }
            });
        })
        .detach();
    }

    fn show_update_notice_for(&mut self, target: &str, cx: &mut Context<'_, Self>) -> bool {
        if target.is_empty() {
            return false;
        }
        if is_newer(target, &current_version()) {
            let title = self.i18n.get_text("update_interrupted_title");
            let body = self.i18n.get_text("update_interrupted_body");
            self.show_error_toast(title, body, cx);
        } else {
            let title = self.i18n.get_text("update_success_title");
            let mut args = FluentArgs::new();
            args.set("version", target);
            let body = self.i18n.get_text_with_args("update_success_body", &args);
            self.show_info_toast(title, body, cx);
        }
        true
    }

    fn tray_update_item_presentation(
        update_state: &UpdateState,
        i18n: &I18nManager,
    ) -> (String, bool) {
        match update_state {
            UpdateState::Idle => (i18n.get_text("tray_check_updates"), true),
            UpdateState::Checking => (i18n.get_text("tray_check_updates"), false),
            UpdateState::Available(_) => (i18n.get_text("menu_download_update"), true),
            UpdateState::Downloading(_) | UpdateState::Installing(_) => {
                (i18n.get_text("menu_updating"), false)
            }
            UpdateState::ReadyToInstall { .. } => (i18n.get_text("menu_restart_to_install"), true),
        }
    }

    pub(crate) fn sync_tray_update_item(&self) {
        let (label, enabled) = Self::tray_update_item_presentation(&self.update_state, &self.i18n);
        crate::shell::tray::set_update_item_state(&label, enabled);
    }

    pub(crate) fn activate_update_command(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.handle_update_command(true, window, cx);
    }

    pub(crate) fn trigger_tray_update_command(
        &mut self,
        cx: &mut Context<'_, Self>,
        window: &mut Window,
    ) {
        self.handle_update_command(false, window, cx);
    }

    fn handle_update_command(
        &mut self,
        from_help_menu: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        match self.update_state.clone() {
            UpdateState::Idle => self.start_update_check(window, cx, from_help_menu),
            UpdateState::Available(release) => {
                self.start_update_download(window, cx, release, from_help_menu);
            }
            UpdateState::ReadyToInstall {
                release,
                path,
                expected_sha256,
            } => {
                self.start_verified_install(window, cx, release, path, expected_sha256);
            }
            UpdateState::Checking | UpdateState::Downloading(_) | UpdateState::Installing(_) => {}
        }
    }

    fn reopen_help_menu_deferred(
        &self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        still_in_state: fn(&UpdateState) -> bool,
    ) {
        let menu_view = cx.entity();
        window.defer(cx, move |window, cx| {
            menu_view.update(cx, |this, cx| {
                if still_in_state(&this.update_state) {
                    this.show_group(MenuGroup::Help, window, cx);
                }
            });
        });
    }

    fn close_help_menu_if_open(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self
            .open_group_menu
            .as_ref()
            .is_some_and(|menu| menu.group == MenuGroup::Help)
        {
            self.close_group_and_restore_focus(window, cx);
        }
    }

    fn start_update_check(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        reopen_help: bool,
    ) {
        if !self.begin_update_check(window, cx, reopen_help) {
            return;
        }

        let handle = window.window_handle();
        let view = cx.entity().downgrade();
        let (tx, rx) = tokio::sync::oneshot::channel();
        get_tokio_runtime().spawn(async move {
            let _ = tx.send(check_latest().await);
        });
        cx.spawn(async move |_this, cx| {
            let result = rx.await.unwrap_or(Err(UpdateError::Network));
            let _ = cx.update_window(handle, |_, window, cx| {
                if let Some(view) = view.upgrade() {
                    view.update(cx, |this, cx| {
                        this.finish_update_check(window, cx, result);
                    });
                }
            });
        })
        .detach();
    }

    fn begin_update_check(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        reopen_help: bool,
    ) -> bool {
        if !matches!(self.update_state, UpdateState::Idle) {
            return false;
        }
        self.update_state = UpdateState::Checking;
        self.sync_tray_update_item();
        if reopen_help {
            self.rebuild_open_group(MenuGroup::Help, window, cx);
            self.reopen_help_menu_deferred(window, cx, UpdateState::is_checking);
        }
        cx.notify();
        true
    }

    fn finish_update_check(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        result: Result<Option<ReleaseInfo>, UpdateError>,
    ) {
        match result {
            Ok(Some(release)) if is_newer(&release.version, &current_version()) => {
                self.update_state = UpdateState::Available(release);
                self.sync_tray_update_item();
                self.rebuild_open_group(MenuGroup::Help, window, cx);
                cx.notify();
                return;
            }
            Err(UpdateError::Incomplete) => {
                self.update_state = UpdateState::Idle;
                let title = self.i18n.get_text("update_incomplete_title");
                let body = self.i18n.get_text("update_incomplete_body");
                self.show_error_toast(title, body, cx);
            }
            Err(_) => {
                self.update_state = UpdateState::Idle;
                let title = self.i18n.get_text("update_check_failed_title");
                let body = self.i18n.get_text("update_check_failed_body");
                self.show_error_toast(title, body, cx);
            }
            Ok(None) => {
                self.update_state = UpdateState::Idle;
                let title = self.i18n.get_text("update_up_to_date_title");
                let body = self.i18n.get_text("update_no_releases_body");
                self.show_info_toast(title, body, cx);
            }
            Ok(Some(release)) => {
                self.update_state = UpdateState::Idle;
                let args = version_args(&release.version);
                let title = self.i18n.get_text("update_up_to_date_title");
                let body = self
                    .i18n
                    .get_text_with_args("update_up_to_date_body", &args);
                self.show_info_toast(title, body, cx);
            }
        }
        self.close_help_menu_if_open(window, cx);
        self.sync_tray_update_item();
        cx.notify();
    }

    fn start_update_download(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        release: ReleaseInfo,
        reopen_help: bool,
    ) {
        let task_release = release.clone();
        self.update_state = UpdateState::Downloading(release);
        self.sync_tray_update_item();
        if reopen_help {
            self.rebuild_open_group(MenuGroup::Help, window, cx);
            self.reopen_help_menu_deferred(window, cx, |state| {
                matches!(state, UpdateState::Downloading(_))
            });
        }
        cx.notify();

        let handle = window.window_handle();
        let view = cx.entity().downgrade();
        let (tx, rx) = tokio::sync::oneshot::channel();
        get_tokio_runtime().spawn(async move {
            let _ = tx.send(download_and_verify(&task_release).await);
        });
        cx.spawn(async move |_this, cx| {
            let result = rx.await.unwrap_or(Err(UpdateError::Download));
            let _ = cx.update_window(handle, |_, window, cx| {
                if let Some(view) = view.upgrade() {
                    view.update(cx, |this, cx| {
                        this.finish_update_download(window, cx, result);
                    });
                }
            });
        })
        .detach();
    }

    fn finish_update_download(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        result: Result<(PathBuf, String), UpdateError>,
    ) {
        let UpdateState::Downloading(release) = std::mem::take(&mut self.update_state) else {
            return;
        };
        match result {
            Ok((path, expected_sha256)) => {
                self.update_state = UpdateState::ReadyToInstall {
                    release,
                    path,
                    expected_sha256,
                };
                self.sync_tray_update_item();
                self.rebuild_open_group(MenuGroup::Help, window, cx);
                cx.notify();
                return;
            }
            Err(UpdateError::Verify) => {
                self.update_state = UpdateState::Available(release);
                let title = self.i18n.get_text("update_verify_failed_title");
                let body = self.i18n.get_text("update_verify_failed_body");
                self.show_error_toast(title, body, cx);
            }
            Err(_) => {
                self.update_state = UpdateState::Available(release);
                let title = self.i18n.get_text("update_download_failed_title");
                let body = self.i18n.get_text("update_download_failed_body");
                self.show_error_toast(title, body, cx);
            }
        }
        self.close_help_menu_if_open(window, cx);
        self.sync_tray_update_item();
        cx.notify();
    }

    fn start_verified_install(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        release: ReleaseInfo,
        path: PathBuf,
        expected_sha256: String,
    ) {
        self.close_group_and_restore_focus(window, cx);
        self.update_state = UpdateState::Installing(release.clone());
        self.sync_tray_update_item();
        cx.notify();

        let task_path = path.clone();
        let task_sha256 = expected_sha256.clone();
        let task_version = release.version.clone();
        let handle = window.window_handle();
        let view = cx.entity().downgrade();
        let (tx, rx) = tokio::sync::oneshot::channel();
        window.defer(cx, move |_, _| {
            get_tokio_runtime().spawn_blocking(move || {
                let _ = tx.send(verify_and_launch_installer(
                    &task_path,
                    &task_sha256,
                    &task_version,
                ));
            });
        });
        cx.spawn(async move |_this, cx| {
            let Ok(outcome) = rx.await else {
                return;
            };
            let _ = cx.update_window(handle, |_, window, cx| {
                if let Some(view) = view.upgrade() {
                    view.update(cx, |this, cx| {
                        this.finish_update_install(
                            window,
                            cx,
                            release,
                            path,
                            expected_sha256,
                            outcome,
                        );
                    });
                }
            });
        })
        .detach();
    }

    fn finish_update_install(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        release: ReleaseInfo,
        path: PathBuf,
        expected_sha256: String,
        outcome: InstallLaunchOutcome,
    ) {
        if !matches!(self.update_state, UpdateState::Installing(_)) {
            return;
        }
        match outcome {
            InstallLaunchOutcome::Launched => {
                self.complete_update_handoff(cx);
            }
            InstallLaunchOutcome::Cancelled => {
                remove_pending_version();
                self.update_state = UpdateState::ReadyToInstall {
                    release,
                    path,
                    expected_sha256,
                };
                self.sync_tray_update_item();
                self.rebuild_open_group(MenuGroup::Help, window, cx);
                let title = self.i18n.get_text("update_cancelled_title");
                let body = self.i18n.get_text("update_cancelled_body");
                self.show_info_toast(title, body, cx);
                cx.notify();
            }
            InstallLaunchOutcome::VerifyFailed => {
                let _ = std::fs::remove_file(&path);
                remove_pending_version();
                self.update_state = UpdateState::Available(release);
                self.sync_tray_update_item();
                self.rebuild_open_group(MenuGroup::Help, window, cx);
                let title = self.i18n.get_text("update_verify_failed_title");
                let body = self.i18n.get_text("update_verify_failed_body");
                self.show_error_toast(title, body, cx);
                cx.notify();
            }
            InstallLaunchOutcome::Failed(message) => {
                tracing::warn!("update installer could not start: {message}");
                let _ = std::fs::remove_file(&path);
                remove_pending_version();
                self.update_state = UpdateState::Available(release);
                self.sync_tray_update_item();
                self.rebuild_open_group(MenuGroup::Help, window, cx);
                let title = self.i18n.get_text("update_install_failed_title");
                let body = self.i18n.get_text("update_install_failed_body");
                self.show_error_toast(title, body, cx);
                cx.notify();
            }
        }
    }

    fn complete_update_handoff(&mut self, cx: &mut Context<'_, Self>) {
        self.update_state = UpdateState::Idle;
        self.sync_tray_update_item();
        self.lifecycle = WindowLifecycle::Exiting;
        self.window_activation.hide();
        cx.quit();
    }
}

fn verify_and_launch_installer(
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
    match outcome {
        Ok(()) => InstallLaunchOutcome::Launched,
        Err(ElevationError::Cancelled) => InstallLaunchOutcome::Cancelled,
        Err(ElevationError::Failed { message, .. }) => InstallLaunchOutcome::Failed(message),
    }
}

fn version_args(version: &str) -> FluentArgs<'_> {
    let mut args = FluentArgs::new();
    args.set("version", version);
    args
}

#[cfg(test)]
mod tests {
    use super::{
        InstallLaunchOutcome, ReleaseInfo, UpdateError, UpdateState, check_latest,
        cleanup_updates_dir, is_newer, normalize_version, parse_checksum, release_from_json,
        safe_version, validate_release_url, verify_and_launch_installer,
    };
    use crate::shell::i18n::I18nManager;

    #[test]
    fn tray_update_item_tracks_all_four_update_states() {
        let release = ReleaseInfo {
            version: "999.0.0".into(),
            setup_url:
                "https://github.com/zyyyyynnn/Cairn/releases/download/v999.0.0/CairnSetup.exe"
                    .into(),
            sums_url:
                "https://github.com/zyyyyynnn/Cairn/releases/download/v999.0.0/SHA256SUMS.txt"
                    .into(),
        };
        for language in ["zh-CN", "en-US"] {
            let i18n = I18nManager::new(language);
            for (state, expected_key, enabled) in [
                (UpdateState::Idle, "tray_check_updates", true),
                (UpdateState::Checking, "tray_check_updates", false),
                (
                    UpdateState::Available(release.clone()),
                    "menu_download_update",
                    true,
                ),
                (
                    UpdateState::Downloading(release.clone()),
                    "menu_updating",
                    false,
                ),
                (
                    UpdateState::Installing(release.clone()),
                    "menu_updating",
                    false,
                ),
                (
                    UpdateState::ReadyToInstall {
                        release: release.clone(),
                        path: std::path::PathBuf::from("CairnSetup.exe"),
                        expected_sha256: "deadbeef".into(),
                    },
                    "menu_restart_to_install",
                    true,
                ),
            ] {
                let (label, actual_enabled) =
                    crate::app::CairnApp::tray_update_item_presentation(&state, &i18n);
                assert_eq!(label, i18n.get_text(expected_key), "{language}: {state:?}");
                assert_eq!(actual_enabled, enabled, "{language}: {state:?}");
                assert!(!label.contains('…') && !label.contains("..."), "{label}");
                assert!(
                    !label.contains('%'),
                    "updating state keeps no percentage: {label}"
                );
            }
        }
    }

    #[test]
    fn in_place_help_menu_transitions_suppress_redundant_toasts_and_keep_help_open() {
        use crate::shell::command_groups::MenuGroup;
        use gpui_kit::AppContext;

        let release = ReleaseInfo {
            version: "999.0.0".into(),
            setup_url:
                "https://github.com/zyyyyynnn/Cairn/releases/download/v999.0.0/CairnSetup.exe"
                    .into(),
            sums_url:
                "https://github.com/zyyyyynnn/Cairn/releases/download/v999.0.0/SHA256SUMS.txt"
                    .into(),
        };
        let installer_file = tempfile::NamedTempFile::new().expect("temp installer");

        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let _ = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..gpui_kit::gpui::WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let app = cx.new(|cx| crate::app::CairnApp::new(window, cx));
                    app.update(cx, |this, cx| {
                        this.dismiss_toast(cx);
                        this.show_group(MenuGroup::Help, window, cx);
                        this.update_state = UpdateState::Checking;
                        this.finish_update_check(window, cx, Ok(Some(release.clone())));
                        assert_eq!(this.update_state, UpdateState::Available(release.clone()));
                        assert!(
                            this.toast.is_hidden(),
                            "available state is expressed by the Help row without duplicate toast"
                        );
                        assert!(
                            this.open_group_menu
                                .as_ref()
                                .is_some_and(|menu| menu.group == MenuGroup::Help)
                        );

                        this.start_update_download(window, cx, release.clone(), true);
                        assert!(matches!(this.update_state, UpdateState::Downloading(_)));
                        assert!(
                            this.toast.is_hidden(),
                            "downloading state stays inline in Help row with no persistent toast"
                        );

                        this.finish_update_download(
                            window,
                            cx,
                            Ok((installer_file.path().to_path_buf(), "abc".into())),
                        );
                        assert!(matches!(
                            this.update_state,
                            UpdateState::ReadyToInstall { .. }
                        ));
                        assert!(
                            this.open_group_menu
                                .as_ref()
                                .is_some_and(|menu| menu.group == MenuGroup::Help),
                            "open Help menu updates in place to Restart to install"
                        );

                        this.update_state = UpdateState::Installing(release.clone());
                        this.finish_update_install(
                            window,
                            cx,
                            release.clone(),
                            installer_file.path().to_path_buf(),
                            "abc".into(),
                            InstallLaunchOutcome::Cancelled,
                        );
                        assert!(
                            installer_file.path().exists(),
                            "cancelling UAC keeps the verified installer on disk"
                        );
                        assert!(matches!(
                            this.update_state,
                            UpdateState::ReadyToInstall { .. }
                        ));

                        let missing = installer_file
                            .path()
                            .with_file_name("missing-CairnSetup.exe");
                        assert!(matches!(
                            verify_and_launch_installer(
                                &missing,
                                &"0".repeat(64),
                                &release.version
                            ),
                            InstallLaunchOutcome::Failed(_)
                        ));
                        this.update_state = UpdateState::Installing(release.clone());
                        this.finish_update_install(
                            window,
                            cx,
                            release.clone(),
                            missing,
                            "0".repeat(64),
                            InstallLaunchOutcome::Failed("missing".into()),
                        );
                        assert_eq!(
                            this.toast
                                .content()
                                .map(crate::shell::toast::ToastContent::title),
                            Some(this.i18n.get_text("update_install_failed_title").as_str()),
                            "missing installers must report start failure, not checksum mismatch"
                        );
                        assert_eq!(this.update_state, UpdateState::Available(release.clone()));

                        let tampered_dir = tempfile::tempdir().expect("tampered temp dir");
                        let tampered_path = tampered_dir.path().join("tampered-CairnSetup.exe");
                        std::fs::write(&tampered_path, b"tampered").expect("write tampered");
                        assert_eq!(
                            verify_and_launch_installer(
                                &tampered_path,
                                &"0".repeat(64),
                                &release.version
                            ),
                            InstallLaunchOutcome::VerifyFailed
                        );
                        this.update_state = UpdateState::Installing(release.clone());
                        this.finish_update_install(
                            window,
                            cx,
                            release.clone(),
                            tampered_path,
                            "0".repeat(64),
                            InstallLaunchOutcome::VerifyFailed,
                        );
                        assert_eq!(
                            this.toast
                                .content()
                                .map(crate::shell::toast::ToastContent::title),
                            Some(this.i18n.get_text("update_verify_failed_title").as_str())
                        );
                        assert_eq!(this.update_state, UpdateState::Available(release));
                    });
                    cx.quit();
                    app
                },
            );
        });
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
                    {{"name":"CairnSetup.exe","browser_download_url":"https://github.com/zyyyyynnn/Cairn/releases/download/v{version}/CairnSetup.exe"}},
                    {{"name":"SHA256SUMS.txt","browser_download_url":"https://objects.githubusercontent.com/github-production-release-asset/SHA256SUMS.txt"}}
                ]
            }}"#
        );
        let release = release_from_json(&body).expect("valid release");
        assert_eq!(release.version, version);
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
    fn starting_a_check_keeps_the_help_row_loading_instead_of_announcing_a_toast() {
        use crate::shell::command_groups::MenuGroup;
        use gpui_kit::AppContext;

        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let _ = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..gpui_kit::gpui::WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let app = cx.new(|cx| crate::app::CairnApp::new(window, cx));
                    app.update(cx, |this, cx| {
                        this.dismiss_toast(cx);
                        this.show_group(MenuGroup::Help, window, cx);
                        this.activate_update_command(window, cx);
                        assert!(this.update_state.is_checking());
                        assert!(
                            this.toast.is_hidden(),
                            "the checking phase belongs to the Help menu row"
                        );
                        assert!(
                            this.open_group_menu
                                .as_ref()
                                .is_some_and(|menu| menu.group == MenuGroup::Help)
                        );
                    });
                    cx.quit();
                    app
                },
            );
        });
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

    #[test]
    fn update_handoff_hides_window_marks_exiting_and_clears_state() {
        use crate::app::{CairnApp, WindowLifecycle, window_activation::TestWindowActivation};
        use gpui_kit::gpui::{AppContext as _, WindowOptions};
        use std::rc::Rc;

        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let activation = Rc::new(TestWindowActivation::new());
            let (handle, app) = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    ..WindowOptions::default()
                },
                cx,
                |window, cx| {
                    cx.new(|cx| CairnApp::new_with_test_activation(window, cx, activation.clone()))
                },
            )
            .expect("update handoff test window opens");

            handle
                .update(cx, |_, _, cx| {
                    app.update(cx, |this, cx| {
                        this.update_state = UpdateState::Downloading(ReleaseInfo {
                            version: "999.0.0".into(),
                            setup_url: "https://github.com/zyyyyynnn/Cairn/releases/download/v999.0.0/CairnSetup.exe".into(),
                            sums_url: "https://github.com/zyyyyynnn/Cairn/releases/download/v999.0.0/SHA256SUMS.txt".into(),
                        });
                        this.complete_update_handoff(cx);
                        assert!(matches!(this.update_state, UpdateState::Idle));
                        assert_eq!(this.lifecycle, WindowLifecycle::Exiting);
                        assert_eq!(activation.hide_count(), 1);
                    });
                })
                .expect("window update succeeds");
        });
    }

    #[tokio::test]
    #[ignore = "requires network access to the GitHub releases API"]
    async fn the_update_check_reaches_the_release_api() {
        let _ = check_latest().await.expect("the release API answers");
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use cairn_core::format_size_bytes;
use cairn_desktop::update::{self, DownloadedApp, InstallLaunchOutcome, UpdateError};
use nsh_core::prelude::*;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PropEnum)]
pub enum UpdateOutcome {
    #[default]
    Current,
    Ready,
    DownloadFailed,
    VerifyFailed,
    Launched,
    Cancelled,
    InstallFailed,
    Updated,
    Interrupted,
}

#[derive(Debug, Default, Clone, PartialEq, JsObject)]
pub struct UpdateReport {
    pub outcome: UpdateOutcome,
    pub version: Option<String>,
    pub size: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, JsObject)]
pub struct DownloadProgress {
    pub received: String,
    pub total: Option<String>,
    pub fraction: Option<f64>,
}

impl DownloadProgress {
    fn from_bytes(received: u64, total: Option<u64>) -> Self {
        let total = total.filter(|&size| size > 0);
        Self {
            received: format_size_bytes(received),
            total: total.map(format_size_bytes),
            fraction: total.map(|size| received.min(size) as f64 / size as f64),
        }
    }
}

impl UpdateReport {
    fn new(outcome: UpdateOutcome, version: Option<String>, size: Option<u64>) -> Self {
        Self {
            outcome,
            version,
            size: size.filter(|&size| size > 0).map(format_size_bytes),
        }
    }
}

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    Ready(DownloadedApp),
    Running,
}

const ACTION_UNAVAILABLE: &str = "The update action is no longer available";

impl Stage {
    fn begin_download(&mut self) -> Result<(), String> {
        match self {
            Self::Idle => {
                *self = Self::Running;
                Ok(())
            }
            _ => Err(ACTION_UNAVAILABLE.into()),
        }
    }

    fn begin_install(&mut self) -> Result<DownloadedApp, String> {
        match std::mem::replace(self, Self::Running) {
            Self::Ready(app) => Ok(app),
            stage => {
                *self = stage;
                Err(ACTION_UNAVAILABLE.into())
            }
        }
    }
}

/// Owns the verified installer across panel dismissals. Checking for an
/// update is `nsh/updater`'s; this only downloads the full app the signed
/// manifest names and launches `CairnSetup` elevated and silent.
#[derive(Default)]
#[class]
pub struct UpdateClient {
    stage: Stage,
}

#[class]
impl UpdateClient {
    /// Starts idle, without contacting the release server.
    pub fn new() -> Self {
        Self::default()
    }

    /// Downloads the full app named by the signed manifest, verifying its
    /// size and SHA-256 as it arrives.
    pub async fn download_app(
        this: Instance<Self>,
        #[args(progress)] progress: Callback<DownloadProgress>,
    ) -> Result<UpdateReport, String> {
        this.with_mut(|client| client.stage.begin_download())?;
        let (tx, mut rx) = tokio::sync::watch::channel((0u64, None));
        spawn(async move {
            while rx.changed().await.is_ok() {
                let (received, total) = *rx.borrow_and_update();
                progress.post(DownloadProgress::from_bytes(received, total));
            }
        });
        let mut last = None;
        let result = update::download_app_update(move |bytes, total| {
            let now = Instant::now();
            if total.is_some_and(|size| size == bytes)
                || last.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(150))
            {
                tx.send_replace((bytes, total));
                last = Some(now);
            }
        })
        .await;
        let report = match result {
            Ok(Some(app)) => {
                let report =
                    UpdateReport::new(UpdateOutcome::Ready, Some(app.version.clone()), app.size);
                this.with_mut(|client| client.stage = Stage::Ready(app));
                report
            }
            Ok(None) => {
                this.with_mut(|client| client.stage = Stage::Idle);
                UpdateReport::default()
            }
            Err(UpdateError::Verify) => {
                this.with_mut(|client| client.stage = Stage::Idle);
                UpdateReport {
                    outcome: UpdateOutcome::VerifyFailed,
                    ..Default::default()
                }
            }
            Err(_) => {
                this.with_mut(|client| client.stage = Stage::Idle);
                UpdateReport {
                    outcome: UpdateOutcome::DownloadFailed,
                    ..Default::default()
                }
            }
        };
        Ok(report)
    }

    /// Launches the verified installer downloaded by [`Self::download_app`].
    pub async fn install_app(this: Instance<Self>) -> Result<UpdateReport, String> {
        let app = this.with_mut(|client| client.stage.begin_install())?;
        let file = app.path.clone();
        let hash = app.sha256.clone();
        let version = app.version.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            update::verify_and_launch_installer(&file, &hash, &version)
        })
        .await;
        let (next, outcome) = match outcome {
            Ok(InstallLaunchOutcome::Launched) => (Stage::Idle, UpdateOutcome::Launched),
            Ok(InstallLaunchOutcome::Cancelled) => {
                (Stage::Ready(app.clone()), UpdateOutcome::Cancelled)
            }
            Ok(InstallLaunchOutcome::VerifyFailed) => {
                let _ = std::fs::remove_file(&app.path);
                (Stage::Idle, UpdateOutcome::VerifyFailed)
            }
            _ => {
                let _ = std::fs::remove_file(&app.path);
                (Stage::Idle, UpdateOutcome::InstallFailed)
            }
        };
        this.with_mut(|client| client.stage = next);
        Ok(UpdateReport::new(outcome, Some(app.version), app.size))
    }

    /// Consumes the outcome of the previous installer handoff once at launch.
    pub async fn startup() -> Result<Option<UpdateReport>, String> {
        let version = tokio::task::spawn_blocking(update::take_pending_update_target)
            .await
            .map_err(|e| e.to_string())?;
        Ok(version.map(|version| UpdateReport {
            outcome: if update::is_newer(&version, &update::current_version()) {
                UpdateOutcome::Interrupted
            } else {
                UpdateOutcome::Updated
            },
            version: Some(version),
            size: None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_uses_exact_bytes_even_when_display_sizes_round_to_the_same_value() {
        let progress = DownloadProgress::from_bytes(2047, Some(2048));
        assert_eq!(progress.received, format_size_bytes(2048));
        assert_eq!(progress.total, Some(format_size_bytes(2048)));
        assert_eq!(progress.fraction, Some(2047.0 / 2048.0));
        assert_eq!(DownloadProgress::from_bytes(50, None).fraction, None);
        assert_eq!(DownloadProgress::from_bytes(50, None).total, None);
        assert_eq!(DownloadProgress::from_bytes(50, Some(0)).fraction, None);
        assert_eq!(DownloadProgress::from_bytes(50, Some(0)).total, None);
        assert_eq!(
            DownloadProgress::from_bytes(51, Some(50)).fraction,
            Some(1.0)
        );
    }

    #[test]
    fn stale_commands_cannot_skip_verification_or_repeat_an_install() {
        let assert_unavailable = |result: Result<DownloadedApp, String>| {
            assert_eq!(result.err().as_deref(), Some(ACTION_UNAVAILABLE));
        };
        let mut idle = Stage::Idle;
        assert_unavailable(idle.begin_install());
        assert!(idle.begin_download().is_ok());
        assert_eq!(
            idle.begin_download().err().as_deref(),
            Some(ACTION_UNAVAILABLE)
        );
        assert_unavailable(idle.begin_install());

        let app = DownloadedApp {
            version: update::current_version(),
            path: std::path::PathBuf::from(cairn_protocol::product::SETUP_EXE_NAME),
            sha256: "0".repeat(64),
            size: None,
        };
        let mut ready = Stage::Ready(app);
        assert_eq!(
            ready.begin_download().err().as_deref(),
            Some(ACTION_UNAVAILABLE),
            "a verified installer is installed, not downloaded again"
        );
        assert!(ready.begin_install().is_ok());
        assert_unavailable(ready.begin_install());
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use cairn_core::format_size_bytes;
use cairn_desktop::update::{self, InstallLaunchOutcome, ReleaseInfo, UpdateError};
use nsh_core::prelude::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PropEnum)]
pub enum UpdateAction {
    Check,
    Download,
    Install,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PropEnum)]
pub enum UpdateOutcome {
    #[default]
    Current,
    NoReleases,
    Available,
    CheckFailed,
    Incomplete,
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
    pub fraction: Option<f64>,
}

impl DownloadProgress {
    fn from_bytes(received: u64, total: Option<u64>) -> Self {
        Self {
            received: format_size_bytes(received),
            fraction: total
                .filter(|&size| size > 0)
                .map(|size| received.min(size) as f64 / size as f64),
        }
    }
}

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    Available(ReleaseInfo),
    Ready {
        release: ReleaseInfo,
        path: PathBuf,
        checksum: String,
    },
    Running,
}

impl Stage {
    fn begin(&mut self, action: UpdateAction) -> Result<Self, String> {
        match (&self, action) {
            (Self::Idle, UpdateAction::Check)
            | (Self::Available(_), UpdateAction::Download)
            | (Self::Ready { .. }, UpdateAction::Install) => {
                Ok(std::mem::replace(self, Self::Running))
            }
            _ => Err("The update action is no longer available".into()),
        }
    }

    fn report(&self, outcome: UpdateOutcome) -> UpdateReport {
        let release = match self {
            Self::Available(release) | Self::Ready { release, .. } => Some(release),
            _ => None,
        };
        UpdateReport {
            outcome,
            version: release.map(|r| r.version.clone()),
            size: release
                .and_then(|r| r.size)
                .filter(|&size| size > 0)
                .map(format_size_bytes),
        }
    }

    async fn run(self, progress: Callback<DownloadProgress>) -> (Self, UpdateOutcome) {
        use UpdateOutcome::*;
        match self {
            Self::Idle => match update::check_latest().await {
                Ok(Some(release))
                    if update::is_newer(&release.version, &update::current_version()) =>
                {
                    (Self::Available(release), Available)
                }
                Ok(Some(_)) => (Self::Idle, Current),
                Ok(None) => (Self::Idle, NoReleases),
                Err(UpdateError::Incomplete) => (Self::Idle, Incomplete),
                Err(_) => (Self::Idle, CheckFailed),
            },
            Self::Available(release) => {
                let total = release.size;
                let (tx, mut rx) = tokio::sync::watch::channel(0);
                spawn(async move {
                    while rx.changed().await.is_ok() {
                        progress.post(DownloadProgress::from_bytes(*rx.borrow_and_update(), total));
                    }
                });
                let mut last = None;
                let result = update::download_and_verify(&release, move |bytes| {
                    let now = Instant::now();
                    if total == Some(bytes)
                        || last.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(150))
                    {
                        tx.send_replace(bytes);
                        last = Some(now);
                    }
                })
                .await;
                match result {
                    Ok((path, checksum)) => (
                        Self::Ready {
                            release,
                            path,
                            checksum,
                        },
                        Ready,
                    ),
                    Err(UpdateError::Verify) => (Self::Available(release), VerifyFailed),
                    Err(_) => (Self::Available(release), DownloadFailed),
                }
            }
            Self::Ready {
                release,
                path,
                checksum,
            } => {
                let file = path.clone();
                let hash = checksum.clone();
                let version = release.version.clone();
                let outcome = tokio::task::spawn_blocking(move || {
                    update::verify_and_launch_installer(&file, &hash, &version)
                })
                .await;
                match outcome {
                    Ok(InstallLaunchOutcome::Launched) => (Self::Idle, Launched),
                    Ok(InstallLaunchOutcome::Cancelled) => (
                        Self::Ready {
                            release,
                            path,
                            checksum,
                        },
                        Cancelled,
                    ),
                    error => {
                        let _ = std::fs::remove_file(path);
                        let result = if matches!(error, Ok(InstallLaunchOutcome::VerifyFailed)) {
                            VerifyFailed
                        } else {
                            InstallFailed
                        };
                        (Self::Available(release), result)
                    }
                }
            }
            Self::Running => unreachable!(),
        }
    }
}

/// Owns the trusted download URLs and the verified installer across panel dismissals.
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

    /// Runs exactly the action requested by the user.
    pub async fn perform(
        this: Instance<Self>,
        action: UpdateAction,
        #[args(progress)] progress: Callback<DownloadProgress>,
    ) -> Result<UpdateReport, String> {
        let stage = this.with_mut(|client| client.stage.begin(action))?;
        let (next, outcome) = stage.run(progress).await;
        let report = next.report(outcome);
        this.with_mut(|client| client.stage = next);
        Ok(report)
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
        assert_eq!(progress.fraction, Some(2047.0 / 2048.0));
        assert_eq!(DownloadProgress::from_bytes(50, None).fraction, None);
        assert_eq!(DownloadProgress::from_bytes(50, Some(0)).fraction, None);
        assert_eq!(
            DownloadProgress::from_bytes(51, Some(50)).fraction,
            Some(1.0)
        );
    }

    #[test]
    fn stale_commands_cannot_skip_verification_or_repeat_an_install() {
        let assert_unavailable = |stage: &mut Stage, action| {
            assert_eq!(
                stage.begin(action).err().as_deref(),
                Some("The update action is no longer available"),
                "{action:?}"
            );
        };
        let release = ReleaseInfo {
            version: update::current_version(),
            size: None,
            setup_url: String::new(),
            sums_url: String::new(),
        };
        let mut pending = Stage::Available(release.clone());
        assert_unavailable(&mut pending, UpdateAction::Install);
        assert!(pending.begin(UpdateAction::Download).is_ok());
        assert_unavailable(&mut pending, UpdateAction::Download);
        assert_unavailable(&mut pending, UpdateAction::Install);

        let mut verified = Stage::Ready {
            release,
            path: PathBuf::from(cairn_protocol::product::SETUP_EXE_NAME),
            checksum: "0".repeat(64),
        };
        assert_unavailable(&mut verified, UpdateAction::Download);
        assert!(verified.begin(UpdateAction::Install).is_ok());
        assert_unavailable(&mut verified, UpdateAction::Install);
    }
}

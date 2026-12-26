// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Setup and removal are authorized by the product entry point, never by the UI bundle.

use std::path::{Path, PathBuf};

pub use crate::i18n::I18n;
pub use crate::model::{Launch, Screen};
use crate::model::{
    PathProblem, Stage, default_install_dir, uninstall_error_key, validate_install_path,
};
use crate::msi::{self, FailureKind, MsiEvent, MsiFailure, MsiSession, MsiSuccess};
use crate::{installation, installed, payload, platform};

#[cfg(test)]
mod tests;

/// Holds the maintenance window mutex on the main thread for the lifetime of the host.
pub fn run(host: impl FnOnce()) {
    let locale = I18n::new(cairn_i18n::locale::system_language());
    let setup = title(&locale, Launch::Setup);
    let uninstall = title(&locale, Launch::Uninstall);
    let lock = platform::acquire_instance(r"Local\CairnSetupInstanceMutex", &[&setup, &uninstall]);
    if !matches!(lock, platform::InstanceLock::Running) {
        host();
    }
}

pub fn title(locale: &I18n, launch: Launch) -> String {
    let key = match launch {
        Launch::Setup => "setup_subtitle",
        Launch::Uninstall => "uninstall_subtitle",
    };
    format!("Cairn {}", locale.get(key))
}

pub fn browse(title: &str) -> Option<String> {
    platform::browse_for_folder(title).map(|path| path.to_string_lossy().into_owned())
}

pub fn path_error(path: &str) -> Option<&'static str> {
    validate_install_path(path)
        .err()
        .map(PathProblem::message_key)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Install,
    Uninstall,
    Open,
    Rediscover,
    Retry,
    RemoveFiles,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub caption: &'static str,
    pub percent: Option<u8>,
}

#[derive(Debug)]
enum Step {
    Location,
    Uninstall,
    Installed {
        version: String,
        newer: bool,
    },
    Failed {
        key: &'static str,
        action: Option<Action>,
    },
    Complete {
        restart: bool,
        incomplete: bool,
        registration: bool,
    },
    #[cfg(feature = "setup-preview")]
    PreviewProgress(Progress),
}

/// Owns the discovered installation, the current operation and the log accessible to this window.
pub struct Session {
    pub launch: Launch,
    dir: PathBuf,
    log: Option<PathBuf>,
    step: Step,
    codes: Vec<String>,
    #[cfg(feature = "setup-preview")]
    preview: bool,
}

pub struct Window {
    pub session: Session,
    pub locale: I18n,
    pub dark: Option<bool>,
}

impl Window {
    /// A development runner can only inspect preview state.
    pub fn open(launch: Option<Launch>) -> Result<Self, String> {
        #[cfg(feature = "setup-preview")]
        if let Some(preview) = crate::preview::Preview::from_env()
            .or_else(|| launch.is_none().then(crate::preview::Preview::location))
        {
            let locale = I18n::new(
                preview
                    .language
                    .as_deref()
                    .unwrap_or_else(|| cairn_i18n::locale::system_language()),
            );
            let dark = preview.dark;
            let session = Session::from_preview(preview);
            return Ok(Self {
                session,
                locale,
                dark,
            });
        }
        let launch = launch.ok_or("Maintenance requires a setup or uninstall entry point")?;
        Ok(Self {
            session: Session::discover(launch),
            locale: I18n::new(cairn_i18n::locale::system_language()),
            dark: None,
        })
    }
}

impl Session {
    fn discover(launch: Launch) -> Self {
        let info = installation::discover(launch);
        let product = info.installed.installed_product();
        let directory = product.map(|p| p.install_dir.clone());
        let step = match info.screen {
            Screen::Location => Step::Location,
            Screen::Uninstall => Step::Uninstall,
            Screen::Maintenance => {
                let product = product.expect("maintenance requires an installed product");
                Step::Installed {
                    version: product.version.clone(),
                    newer: product.is_newer_than_package(),
                }
            }
            _ if info.installed.is_unavailable() => discovery_error(),
            _ => Step::Failed {
                key: "error_not_installed",
                action: None,
            },
        };
        let dir = directory
            .filter(|path| {
                info.screen != Screen::Location
                    || validate_install_path(&path.to_string_lossy()).is_ok()
            })
            .unwrap_or_else(default_install_dir);
        Self {
            launch,
            dir,
            step,
            log: info.log,
            codes: Vec::new(),
            #[cfg(feature = "setup-preview")]
            preview: false,
        }
    }

    #[cfg(feature = "setup-preview")]
    fn from_preview(preview: crate::preview::Preview) -> Self {
        let step = match preview.screen {
            Screen::Location => Step::Location,
            Screen::Uninstall => Step::Uninstall,
            Screen::Maintenance => Step::Installed {
                version: crate::product_version().into(),
                newer: false,
            },
            Screen::Installing | Screen::Uninstalling => Step::PreviewProgress(Progress {
                caption: caption(preview.launch, preview.stage),
                percent: preview.progress.map(|p| p as u8),
            }),
            Screen::Failed => failure(
                preview.launch,
                preview.error.expect("failed preview has a reason"),
            ),
            Screen::Finished | Screen::Uninstalled => Step::Complete {
                restart: false,
                incomplete: false,
                registration: preview.record_remaining,
            },
        };
        Self {
            launch: preview.launch,
            dir: default_install_dir(),
            log: preview.log,
            step,
            codes: Vec::new(),
            preview: true,
        }
    }

    pub fn screen(&self) -> Screen {
        match self.step {
            Step::Location => Screen::Location,
            Step::Uninstall => Screen::Uninstall,
            Step::Installed { .. } => Screen::Maintenance,
            Step::Failed { .. } => Screen::Failed,
            Step::Complete { .. } if self.launch == Launch::Setup => Screen::Finished,
            Step::Complete { .. } => Screen::Uninstalled,
            #[cfg(feature = "setup-preview")]
            Step::PreviewProgress(_) if self.launch == Launch::Setup => Screen::Installing,
            #[cfg(feature = "setup-preview")]
            Step::PreviewProgress(_) => Screen::Uninstalling,
        }
    }

    pub fn action(&self) -> Option<&Action> {
        match &self.step {
            Step::Location => Some(&Action::Install),
            Step::Uninstall => Some(&Action::Uninstall),
            Step::Installed { .. } => Some(&Action::Open),
            Step::Failed { action, .. } => action.as_ref(),
            Step::Complete { restart: false, .. } if self.launch == Launch::Setup => {
                Some(&Action::Open)
            }
            _ => None,
        }
    }

    pub fn folder(&self) -> String {
        self.dir.to_string_lossy().into_owned()
    }

    pub fn log(&self) -> Option<&Path> {
        self.log.as_deref()
    }

    pub fn progress(&self) -> Option<Progress> {
        #[cfg(feature = "setup-preview")]
        if let Step::PreviewProgress(progress) = self.step {
            return Some(progress);
        }
        None
    }

    pub fn heading(&self) -> &'static str {
        match self.step {
            Step::Location => "location_title",
            Step::Uninstall => "uninstall_title",
            Step::Failed {
                key: "error_not_installed",
                ..
            } if self.launch == Launch::Uninstall => "uninstall_missing_title",
            Step::Failed { .. } if self.launch == Launch::Uninstall => "error_uninstall_title",
            Step::Failed { .. } => "error_title",
            Step::Complete {
                registration: true, ..
            } => "uninstall_files_removed_title",
            Step::Complete { .. } if self.launch == Launch::Uninstall => "uninstall_done_title",
            #[cfg(feature = "setup-preview")]
            Step::PreviewProgress(_) if self.launch == Launch::Uninstall => {
                "uninstall_progress_title"
            }
            #[cfg(feature = "setup-preview")]
            Step::PreviewProgress(_) => "progress_title",
            _ => "finish_title",
        }
    }

    pub fn description(&self, locale: &I18n) -> String {
        match &self.step {
            Step::Location => locale.get("install_summary"),
            Step::Uninstall => locale.get("uninstall_body"),
            Step::Installed { version, newer } => {
                let key = if *newer {
                    "maintenance_newer"
                } else {
                    "maintenance_installed"
                };
                locale.format(key, &[("version", version)])
            }
            Step::Failed { key, .. } => {
                let detail = match (self.launch, *key) {
                    (Launch::Uninstall, "error_not_installed") => "uninstall_missing_body",
                    (Launch::Uninstall, reason) => uninstall_error_key(reason),
                    _ => key,
                };
                locale.get(detail)
            }
            Step::Complete {
                registration: true, ..
            } => locale.get("uninstall_record_remaining"),
            Step::Complete { .. } if self.launch == Launch::Setup => locale.get("finish_body"),
            Step::Complete { .. } => locale.get("uninstall_done_body"),
            #[cfg(feature = "setup-preview")]
            Step::PreviewProgress(_) => String::new(),
        }
    }

    pub fn notices(&self, locale: &I18n) -> Vec<String> {
        let mut notices = Vec::new();
        if let Step::Complete {
            restart,
            incomplete,
            ..
        } = self.step
        {
            if restart {
                notices.push(locale.get(match self.launch {
                    Launch::Setup => "finish_restart",
                    Launch::Uninstall => "uninstall_restart",
                }));
            }
            if incomplete {
                notices.push(locale.get("uninstall_cleanup_incomplete"));
            }
        }
        notices
    }

    pub fn open_installed(&self) -> Result<(), String> {
        if self.action() != Some(&Action::Open) {
            return Err("Cairn is not installed".into());
        }
        #[cfg(feature = "setup-preview")]
        if self.preview {
            return Ok(());
        }
        let exe = self.dir.join(crate::PRODUCT_APP);
        if !exe.is_file() {
            return Err("Cairn executable is missing".into());
        }
        platform::launch_installed_app(&exe)
    }

    /// Consumes the pending action; dispatch cannot select a different transaction.
    pub fn submit(
        &mut self,
        path: String,
        mut publish: impl FnMut(Progress),
    ) -> Result<(), String> {
        #[cfg(feature = "setup-preview")]
        if self.preview {
            return Err("Maintenance previews cannot modify the computer".into());
        }
        self.step = match self.action() {
            Some(Action::Rediscover) => {
                *self = Self::discover(self.launch);
                return Ok(());
            }
            Some(Action::RemoveFiles) => self.remove_files(&mut publish),
            Some(Action::Uninstall | Action::Retry) if self.launch == Launch::Uninstall => {
                self.uninstall(&mut publish)
            }
            Some(Action::Install | Action::Retry) => {
                self.dir = validate_install_path(&path)
                    .map_err(|problem| problem.message_key().to_owned())?;
                self.install(&mut publish)
            }
            _ => return Err("No pending maintenance action".into()),
        };
        Ok(())
    }

    fn discovery_failed(&mut self, code: u32) -> Step {
        self.log = installation::record_failure(
            self.launch,
            installation::enumeration_failure_detail(code, self.launch),
        );
        discovery_error()
    }

    fn install(&mut self, publish: &mut impl FnMut(Progress)) -> Step {
        let legacy = match installation::setup_discovery() {
            Ok(items) => items,
            Err(code) => return self.discovery_failed(code),
        };
        let (msi, payload) = match payload::msi_for_this_build(None) {
            Ok(files) => files,
            Err(error) => return failure(self.launch, error.error_key()),
        };
        let _payload = crate::fs_cleanup::CleanupGuard::new(payload);
        let log = match platform::install_log_path() {
            Ok(path) => path,
            Err(error) => return self.staging_failed(error),
        };
        let worker = msi::start_install(msi::InstallRequest {
            msi,
            install_dir: self.dir.clone(),
            log: log.clone(),
            legacy,
        });
        self.log = Some(log);
        self.finish(worker, false, publish)
    }

    fn staging_failed(&mut self, error: std::io::Error) -> Step {
        tracing::warn!("installer staging root is unavailable: {error}");
        self.log = None;
        failure(self.launch, "error_staging")
    }

    fn uninstall(&mut self, publish: &mut impl FnMut(Progress)) -> Step {
        let product = match installed::installed_product() {
            installed::InstalledProductState::Present(product) => product,
            installed::InstalledProductState::Absent => {
                return failure(self.launch, "error_not_installed");
            }
            installed::InstalledProductState::Unavailable { code } => {
                return self.discovery_failed(code);
            }
        };
        self.dir = product.install_dir;
        self.codes = match installed::find_product_codes_checked() {
            Ok(codes) => codes,
            Err(code) => return self.discovery_failed(code),
        };
        let log = match platform::uninstall_log_path() {
            Ok(path) => path,
            Err(error) => return self.staging_failed(error),
        };
        self.log = Some(log.clone());
        if self.codes.is_empty() {
            return self.remove_files(publish);
        }
        let dir = self.dir.clone();
        let worker = msi::start_uninstall_with(self.codes.clone(), log, move || {
            installation::cleanup_product(&dir)
        });
        self.finish(worker, false, publish)
    }

    fn remove_files(&mut self, publish: &mut impl FnMut(Progress)) -> Step {
        let codes = std::mem::take(&mut self.codes);
        let dir = self.dir.clone();
        let worker = msi::start_cleanup(
            move || installed::remove_registration_if_unexpected(&codes, &dir),
            self.log
                .clone()
                .expect("an uninstall transaction owns its log"),
        );
        self.finish(worker, true, publish)
    }

    fn finish(
        &mut self,
        worker: MsiSession,
        cleanup: bool,
        publish: &mut impl FnMut(Progress),
    ) -> Step {
        let result = pump(self.launch, worker, publish);
        match result {
            Ok((success, incomplete)) => {
                if self.launch == Launch::Setup
                    && let Some(log) = &self.log
                {
                    installation::remove_retired_data(log);
                }
                Step::Complete {
                    restart: success.restart_required,
                    incomplete,
                    registration: cleanup
                        && registration_remaining(installed::find_product_codes_checked()),
                }
            }
            Err(Some(err)) if cleanup => {
                self.log = Some(err.log);
                failure(self.launch, "error_msi_cleanup_failed")
            }
            Err(Some(err))
                if self.launch == Launch::Uninstall && err.kind == FailureKind::NotInstalled =>
            {
                self.log = Some(err.log);
                self.remove_files(publish)
            }
            Err(Some(err)) => {
                self.log = Some(err.log);
                failure(self.launch, err.kind.message_key())
            }
            Err(None) if cleanup => failure(self.launch, "error_msi_cleanup_failed"),
            Err(None) => failure(self.launch, "error_msi_unknown"),
        }
    }
}

fn registration_remaining(codes: Result<Vec<String>, u32>) -> bool {
    !matches!(codes, Ok(codes) if codes.is_empty())
}

fn discovery_error() -> Step {
    Step::Failed {
        key: "error_msi_unknown",
        action: Some(Action::Rediscover),
    }
}

fn failure(launch: Launch, key: &'static str) -> Step {
    let action = match key {
        "error_msi_invalid" if launch == Launch::Uninstall => Some(Action::RemoveFiles),
        "error_not_installed"
        | "error_no_payload"
        | "error_staging"
        | "error_msi_platform"
        | "error_msi_invalid"
        | "error_msi_cleanup_failed" => None,
        _ => Some(Action::Retry),
    };
    Step::Failed { key, action }
}

fn caption(launch: Launch, stage: Stage) -> &'static str {
    match launch {
        Launch::Setup => stage.message_key(),
        Launch::Uninstall => "uninstall_progress_working",
    }
}

fn pump(
    launch: Launch,
    worker: MsiSession,
    publish: &mut impl FnMut(Progress),
) -> Result<(MsiSuccess, bool), Option<MsiFailure>> {
    let mut progress = Progress {
        caption: caption(launch, Stage::Preparing),
        percent: None,
    };
    let mut incomplete = false;
    for event in worker.events {
        let previous = progress;
        match event {
            MsiEvent::Action(action) => {
                if let Some(stage) = Stage::from_action(&action) {
                    progress.caption = caption(launch, stage);
                }
            }
            MsiEvent::Progress { current, total } if total > 0 => {
                let percent = ((u64::from(current) * 100 / u64::from(total)).min(99)) as u8;
                progress.percent = Some(percent.max(progress.percent.unwrap_or(0)));
            }
            MsiEvent::Progress { .. } => {}
            MsiEvent::CleanupFailed => incomplete = true,
            MsiEvent::Done(result) => {
                let success = result.map_err(Some)?;
                publish(Progress {
                    caption: caption(launch, Stage::Finishing),
                    percent: Some(100),
                });
                return Ok((success, incomplete));
            }
        }
        if previous != progress {
            publish(progress);
        }
    }
    Err(None)
}

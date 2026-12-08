// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Startup sequence shared by the Windows service host and `CairnService --console`.
//!
//! Ordering matters for security: the data locations are created and their access control enforced
//! *before* `service.toml` is read, so a configuration planted by an unprivileged account is never
//! applied. Only a configuration file that does not exist falls back to
//! defaults; a file that exists but cannot be parsed or is not trusted fails the startup before an
//! engine or pipe is built, because the defaults would open the query pipe to standard users.

use crate::config::ServiceConfig;
use crate::pipe_server::PipeServer;
use crate::security::{
    DataDirectoryError, ServiceDataLayout, default_service_data_root, prepare_data_layout,
};
use crate::session::SessionManager;
use crate::sync_engine::MultiVolumeEngine;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tracing::{error, info};

#[derive(Error, Debug)]
pub enum StartupError {
    #[error("service data locations could not be secured: {0}")]
    Data(#[from] DataDirectoryError),
    #[error("service configuration {path} is invalid or untrusted: {reason}")]
    Config { path: PathBuf, reason: String },
}

/// Everything a running service consists of: index engine and pipe server.
pub struct ServiceRuntime {
    engine: Arc<MultiVolumeEngine>,
    pipe: PipeServer,
}

impl ServiceRuntime {
    /// Builds the runtime over the data locations of the current machine.
    pub fn build() -> Result<Self, StartupError> {
        Self::build_at(&default_service_data_root())
    }

    /// Creates and secures a data tree, loads the configuration that survived that check, and
    /// indexes the fixed volumes.
    pub fn build_at(root: &Path) -> Result<Self, StartupError> {
        let layout = prepare_data_layout(root)?;
        Self::build_over_layout(&layout)
    }

    pub fn build_over_layout(layout: &ServiceDataLayout) -> Result<Self, StartupError> {
        let config = load_configuration(layout)?;
        info!(
            "service data rooted at {}, index in {}",
            layout.root.display(),
            layout.index_dir.display()
        );

        let engine = Arc::new(MultiVolumeEngine::for_data_layout(layout, config));
        let sessions = Arc::new(SessionManager::default());
        let pipe = PipeServer::new(engine.clone(), sessions.clone());

        Ok(Self { engine, pipe })
    }

    /// Serves the pipe until `shutdown` resolves, keeping the index current in the background, and
    /// persists the indexes on the way out. A control-channel failure is returned
    /// after the index is saved, so the host exits with a failure status instead of looking stopped.
    pub async fn run(
        self,
        shutdown: impl Future<Output = ()>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let Self { engine, pipe } = self;

        let engine_usn = engine.clone();
        let usn_task = tokio::spawn(async move {
            let mut catching_up = match tokio::task::spawn_blocking({
                let engine = engine_usn.clone();
                move || engine.is_catching_up()
            })
            .await
            {
                Ok(v) => v,
                Err(err) => {
                    error!("USN catch-up check task failed: {err}");
                    false
                }
            };
            loop {
                let delay = if catching_up { 50 } else { 500 };
                tokio::time::sleep(Duration::from_millis(delay)).await;
                let engine = engine_usn.clone();
                catching_up = match tokio::task::spawn_blocking(move || {
                    engine.poll_usn_changes();
                    engine.is_catching_up()
                })
                .await
                {
                    Ok(v) => v,
                    Err(err) => {
                        error!("USN poll task failed: {err}");
                        false
                    }
                };
            }
        });

        let engine_persist = engine.clone();
        let persist_task = tokio::spawn(async move {
            let period = Duration::from_secs(300);
            let mut interval =
                tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            loop {
                interval.tick().await;
                let engine = engine_persist.clone();
                match tokio::task::spawn_blocking(move || engine.save_all_indexes()).await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => error!("Periodic index save failed: {}", e),
                    Err(e) => error!("Periodic index save task panicked: {}", e),
                }
            }
        });

        engine.start();
        engine.spawn_property_extraction();

        let engine_recovery = engine.clone();
        let recovery_notify = engine.config_change_notify();
        let recovery_task = tokio::spawn(async move {
            const MIN_REBUILD_BACKOFF_SECS: u64 = 15;
            const MAX_REBUILD_BACKOFF_SECS: u64 = 300;
            const SNAPSHOT_RESCAN_PERIOD_SECS: u64 = 300;

            let mut rebuild_backoff_secs = MIN_REBUILD_BACKOFF_SECS;
            let mut next_rebuild_retry =
                tokio::time::Instant::now() + Duration::from_secs(MIN_REBUILD_BACKOFF_SECS);
            let mut next_snapshot_rescan =
                tokio::time::Instant::now() + Duration::from_secs(SNAPSHOT_RESCAN_PERIOD_SECS);

            loop {
                let notified = recovery_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                let deadline = next_rebuild_retry.min(next_snapshot_rescan);
                let config_changed = tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => false,
                    _ = &mut notified => true,
                };
                if config_changed {
                    next_rebuild_retry = tokio::time::Instant::now();
                }
                let now = tokio::time::Instant::now();

                if now >= next_rebuild_retry {
                    let engine = engine_recovery.clone();
                    match tokio::task::spawn_blocking(move || {
                        let any_pending = engine.has_rebuilding_volumes();
                        if any_pending {
                            let _ = engine.rescan_rebuilding_volumes();
                        }
                        (any_pending, engine.has_rebuilding_volumes())
                    })
                    .await
                    {
                        Ok((attempted, still_rebuilding)) => {
                            if still_rebuilding && attempted {
                                rebuild_backoff_secs =
                                    (rebuild_backoff_secs * 2).min(MAX_REBUILD_BACKOFF_SECS);
                            } else {
                                rebuild_backoff_secs = MIN_REBUILD_BACKOFF_SECS;
                            }
                            next_rebuild_retry = tokio::time::Instant::now()
                                + Duration::from_secs(rebuild_backoff_secs);
                        }
                        Err(e) => {
                            error!("Rebuilding volume retry task panicked: {}", e);
                            next_rebuild_retry = tokio::time::Instant::now()
                                + Duration::from_secs(rebuild_backoff_secs);
                        }
                    }
                }

                if tokio::time::Instant::now() >= next_snapshot_rescan {
                    let engine = engine_recovery.clone();
                    if let Err(e) =
                        tokio::task::spawn_blocking(move || engine.rescan_snapshot_volumes()).await
                    {
                        error!("Snapshot volume rescan task panicked: {}", e);
                    }
                    next_snapshot_rescan = tokio::time::Instant::now()
                        + Duration::from_secs(SNAPSHOT_RESCAN_PERIOD_SECS);
                }
            }
        });

        let engine_folders = engine.clone();
        let folder_notify = engine.config_change_notify();
        let folder_rescan_task = tokio::spawn(async move {
            let mut last_rescan = tokio::time::Instant::now();
            loop {
                let notified = folder_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                let secs = engine_folders.get_config().folder_rescan_interval_secs;
                if secs == 0 {
                    notified.await;
                    continue;
                }
                let Some(deadline) = last_rescan.checked_add(Duration::from_secs(secs)) else {
                    last_rescan = tokio::time::Instant::now();
                    continue;
                };
                let due = tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => true,
                    _ = &mut notified => false,
                };
                if !due {
                    continue;
                }
                let engine = engine_folders.clone();
                match tokio::task::spawn_blocking(move || engine.rescan_folder_sources()).await {
                    Ok(_) => {
                        last_rescan = tokio::time::Instant::now();
                    }
                    Err(e) => {
                        error!("Folder rescan task panicked: {}", e);
                        last_rescan = tokio::time::Instant::now();
                    }
                }
            }
        });

        let served = tokio::select! {
            res = pipe.run() => {
                if let Err(e) = &res {
                    error!("Pipe server terminated with error: {}", e);
                }
                res
            },
            _ = shutdown => {
                info!("Shutdown signal received, stopping pipe server");
                Ok(())
            }
        };

        usn_task.abort();
        persist_task.abort();
        recovery_task.abort();
        folder_rescan_task.abort();
        let _ = tokio::join!(usn_task, persist_task, recovery_task, folder_rescan_task);
        engine.stop_content_worker();
        engine.stop_property_extraction();

        info!("Saving all volume indexes to disk on service shutdown...");
        match engine.save_all_indexes() {
            Ok(()) => info!("All volume indexes saved successfully."),
            Err(e) => error!("Failed to save indexes on shutdown: {}", e),
        }
        served
    }
}

fn load_configuration(layout: &ServiceDataLayout) -> Result<ServiceConfig, StartupError> {
    if layout.config_untrusted {
        return Err(StartupError::Config {
            path: layout.config_path.clone(),
            reason: "the file was not owned and controlled by SYSTEM or Administrators".to_string(),
        });
    }
    match std::fs::metadata(&layout.config_path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ServiceConfig::default());
        }
        Err(error) => {
            return Err(StartupError::Config {
                path: layout.config_path.clone(),
                reason: error.to_string(),
            });
        }
    }
    ServiceConfig::load(&layout.config_path).map_err(|err| StartupError::Config {
        path: layout.config_path.clone(),
        reason: err.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_over(root: &Path, config_untrusted: bool) -> ServiceDataLayout {
        let mut layout = ServiceDataLayout::new(root);
        layout.config_untrusted = config_untrusted;
        layout
    }

    #[test]
    fn only_a_missing_configuration_uses_defaults() {
        let temp = tempfile::tempdir().expect("tempdir");
        let layout = layout_over(temp.path(), false);

        let config = load_configuration(&layout).expect("a missing file uses defaults");
        assert_eq!(
            config.admin_only_query,
            ServiceConfig::default().admin_only_query
        );
    }

    #[test]
    fn a_corrupt_configuration_fails_instead_of_using_defaults() {
        let temp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            temp.path().join("service.toml"),
            "admin_only_query = not-a-bool\n[[[",
        )
        .expect("write corrupt config");
        let layout = layout_over(temp.path(), false);

        let error = load_configuration(&layout)
            .expect_err("a corrupt configuration must not fall back to defaults");
        assert!(matches!(error, StartupError::Config { .. }), "{error}");
    }

    #[test]
    fn an_untrusted_configuration_fails_even_when_it_parses() {
        let temp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            temp.path().join("service.toml"),
            "admin_only_query = false\n",
        )
        .expect("write config");
        let layout = layout_over(temp.path(), true);

        let error = load_configuration(&layout)
            .expect_err("an untrusted configuration must not be applied");
        assert!(matches!(error, StartupError::Config { .. }), "{error}");
    }

    #[test]
    fn a_corrupt_configuration_fails_before_a_standard_user_queryable_pipe_exists() {
        let temp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            temp.path().join("service.toml"),
            "admin_only_query = not-a-bool\n[[[",
        )
        .expect("write corrupt config");
        let layout = layout_over(temp.path(), false);

        let Err(error) = ServiceRuntime::build_over_layout(&layout) else {
            panic!("the runtime must not be built over a corrupt configuration");
        };
        assert!(matches!(error, StartupError::Config { .. }), "{error}");
        assert!(
            !temp.path().join("index").exists(),
            "the engine must not be built after the configuration was rejected"
        );
    }
}

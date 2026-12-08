// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::MultiVolumeEngine;
use crate::config::ServiceConfig;
use std::fmt;
use std::sync::atomic::Ordering;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigApplyError {
    Rejected(String),
    RevisionConflict {
        expected_revision: u64,
        current_revision: u64,
    },
}

impl fmt::Display for ConfigApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigApplyError::Rejected(reason) => f.write_str(reason),
            ConfigApplyError::RevisionConflict {
                expected_revision,
                current_revision,
            } => write!(
                f,
                "service configuration changed since it was read (expected revision \
                 {expected_revision}, current revision {current_revision}); re-read the \
                 configuration and resubmit"
            ),
        }
    }
}

impl std::error::Error for ConfigApplyError {}

enum ConfigApplyOutcome {
    Changed {
        previous_content_enabled: bool,
        affects_query_results: bool,
        property_scope_changed: bool,
        applied: ServiceConfig,
    },
    Unchanged {
        applied: ServiceConfig,
    },
}

fn config_affects_query_results(previous: &ServiceConfig, next: &ServiceConfig) -> bool {
    let mut prev_norm = previous.clone();
    let mut next_norm = next.clone();
    prev_norm.revision = 0;
    next_norm.revision = 0;
    prev_norm.index_journal_enabled = false;
    next_norm.index_journal_enabled = false;
    prev_norm.folder_rescan_interval_secs = 0;
    next_norm.folder_rescan_interval_secs = 0;
    prev_norm != next_norm
}

impl MultiVolumeEngine {
    fn persist_config(
        &self,
        config: &ServiceConfig,
        path: &std::path::Path,
    ) -> Result<(), ConfigApplyError> {
        config.save_atomic_secure(path).map_err(|e| {
            ConfigApplyError::Rejected(format!("could not persist {}: {e}", path.display()))
        })
    }

    pub fn get_config(&self) -> ServiceConfig {
        self.config.read().unwrap().clone()
    }

    pub fn admin_only_query(&self) -> bool {
        self.config.read().unwrap().admin_only_query
    }

    pub(super) fn apply_config_change(
        &self,
        persist: bool,
        build: impl FnOnce(&ServiceConfig) -> Result<ServiceConfig, String>,
    ) -> Result<(), String> {
        self.apply_config_change_checked(persist, None, build)
            .map_err(|error| error.to_string())
    }

    fn apply_config_change_checked(
        &self,
        persist: bool,
        expected_revision: Option<u64>,
        build: impl FnOnce(&ServiceConfig) -> Result<ServiceConfig, String>,
    ) -> Result<(), ConfigApplyError> {
        let _serialized = self.config_apply_lock.lock().unwrap();
        let path = self.config_path.clone();
        let current = self.config.read().unwrap().clone();
        let mut next = build(&current).map_err(ConfigApplyError::Rejected)?;
        if let Some(expected_revision) = expected_revision
            && expected_revision != current.revision
        {
            return Err(ConfigApplyError::RevisionConflict {
                expected_revision,
                current_revision: current.revision,
            });
        }
        next.revision = current.revision;
        let outcome = if next == current {
            if persist && !self.config_trusted.load(Ordering::SeqCst) {
                self.persist_config(&next, &path)?;
                self.config_trusted.store(true, Ordering::SeqCst);
            }
            ConfigApplyOutcome::Unchanged { applied: current }
        } else {
            next.revision = current.revision.checked_add(1).ok_or_else(|| {
                ConfigApplyError::Rejected("service configuration revision overflow".to_string())
            })?;
            next.validate().map_err(ConfigApplyError::Rejected)?;
            let observed_revision = self.config.read().unwrap().revision;
            if observed_revision != current.revision {
                return Err(ConfigApplyError::RevisionConflict {
                    expected_revision: expected_revision.unwrap_or(current.revision),
                    current_revision: observed_revision,
                });
            }
            if persist {
                self.persist_config(&next, &path)?;
            }
            let mut cfg = self.config.write().unwrap();
            if cfg.revision != current.revision {
                let conflict = ConfigApplyError::RevisionConflict {
                    expected_revision: expected_revision.unwrap_or(current.revision),
                    current_revision: cfg.revision,
                };
                let authoritative = cfg.clone();
                drop(cfg);
                if persist && let Err(rollback_error) = self.persist_config(&authoritative, &path) {
                    tracing::error!(
                        "failed to restore authoritative configuration after revision conflict: {rollback_error}"
                    );
                }
                return Err(conflict);
            }
            let previous_enabled = cfg.content_index_enabled;
            let affects_query_results = config_affects_query_results(&cfg, &next);
            let property_scope_changed = cfg.excluded_drives != next.excluded_drives
                || cfg.excluded_paths != next.excluded_paths
                || cfg.content_excluded_paths != next.content_excluded_paths;
            *cfg = next.clone();
            if persist {
                self.config_trusted.store(true, Ordering::SeqCst);
            }
            ConfigApplyOutcome::Changed {
                previous_content_enabled: previous_enabled,
                affects_query_results,
                property_scope_changed,
                applied: next,
            }
        };
        let (affects_query_results, previous_enabled, property_scope_changed, applied) =
            match outcome {
                ConfigApplyOutcome::Changed {
                    previous_content_enabled,
                    affects_query_results,
                    property_scope_changed,
                    applied,
                } => (
                    affects_query_results,
                    previous_content_enabled,
                    property_scope_changed,
                    applied,
                ),
                ConfigApplyOutcome::Unchanged { applied } => {
                    (false, applied.content_index_enabled, false, applied)
                }
            };
        self.apply_content_switch(previous_enabled, applied.content_index_enabled);
        self.apply_property_config_change(applied.property_index_enabled, property_scope_changed);
        {
            let mut journal = self.index_journal.lock().unwrap();
            journal.set_enabled(applied.index_journal_enabled);
        }
        self.retain_indexed_volumes(&applied);
        self.sync_folder_sources_from_config(&applied.folder_sources, &applied.excluded_paths);
        if affects_query_results {
            self.bump_index_revision();
        }
        self.property_pipeline.wake();
        self.config_changed.notify_waiters();
        Ok(())
    }

    pub fn update_config(&self, new_config: ServiceConfig) {
        let _ = self.apply_config_change(false, |_| Ok(new_config.clone()));
    }

    fn apply_content_switch(&self, previous_enabled: bool, next_enabled: bool) {
        if let Some(command) = self
            .content_pipeline
            .apply_switch(previous_enabled, next_enabled)
        {
            self.send_content_command(command);
        }
    }

    fn retain_indexed_volumes(&self, cfg: &ServiceConfig) {
        let full_path_rules = crate::exclusion::ExclusionRules::uses_full_path(&cfg.excluded_paths);
        let mut lock = self.volumes.write().unwrap();
        lock.retain(|&d, _| !cfg.is_drive_excluded(d));
        for vol in lock.values_mut() {
            vol.set_full_path_exclusion_rules(full_path_rules);
        }
    }

    pub fn reload_config(&self) -> Result<(), String> {
        let path = self.config_path.clone();
        self.reload_config_from(&path)
    }

    pub fn reload_config_from(&self, path: &std::path::Path) -> Result<(), String> {
        if !self.config_trusted.load(Ordering::SeqCst) {
            return Err(
                "the service configuration was not trusted at startup; submit a new configuration"
                    .to_string(),
            );
        }
        self.apply_config_change(false, |_| {
            if path.exists() {
                ServiceConfig::load(path)
                    .map_err(|e| format!("Failed to load config from {}: {}", path.display(), e))
            } else {
                Ok(ServiceConfig::default())
            }
        })
    }

    /// Applies a submitted configuration document under optimistic concurrency: the document
    /// is accepted only while `expected_revision` is still the engine's current revision.
    /// Parsing precedes the lock (it touches no shared state); inside the lock the
    /// administrators-only switch check precedes the revision compare, which precedes
    /// validation and the secured write.
    pub fn apply_config_toml(
        &self,
        config_toml: &str,
        expected_revision: u64,
        allow_admin_only_query_change: bool,
    ) -> Result<(), ConfigApplyError> {
        let parsed: ServiceConfig = toml::from_str(config_toml).map_err(|e| {
            ConfigApplyError::Rejected(format!("invalid service configuration: {e}"))
        })?;
        self.apply_config_change_checked(true, Some(expected_revision), |current| {
            check_admin_only_query_change(current, &parsed, allow_admin_only_query_change)?;
            Ok(parsed.clone())
        })
    }
}

fn check_admin_only_query_change(
    current: &ServiceConfig,
    submitted: &ServiceConfig,
    allow_change: bool,
) -> Result<(), String> {
    if !allow_change && current.admin_only_query != submitted.admin_only_query {
        return Err("admin_only_query can only be changed by an administrator".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ConfigApplyError, MultiVolumeEngine, check_admin_only_query_change};
    use crate::config::ServiceConfig;

    fn config(admin_only_query: bool) -> ServiceConfig {
        ServiceConfig {
            admin_only_query,
            ..Default::default()
        }
    }

    #[test]
    fn an_invalid_configuration_leaves_the_in_memory_config_unchanged() {
        let temp = tempfile::tempdir().expect("tempdir");
        let engine = MultiVolumeEngine::with_index_dir_and_drives(temp.path(), vec![]);
        let before = engine.get_config();
        let mut submitted = before.clone();
        submitted.content_index_max_bytes = u64::MAX;
        let serialized = toml::to_string_pretty(&submitted).expect("serialize config");

        let error = engine
            .apply_config_toml(&serialized, before.revision, true)
            .expect_err("an oversized content index must be rejected");
        assert!(
            error.to_string().contains("content_index_max_bytes"),
            "{error}"
        );

        let after = engine.get_config();
        assert_eq!(
            toml::to_string(&after).expect("serialize current config"),
            toml::to_string(&before).expect("serialize original config")
        );
        assert_eq!(
            after.revision, before.revision,
            "a refused change must not advance the revision"
        );
    }

    #[test]
    fn an_unchanged_submission_succeeds_without_advancing_the_revision() {
        let temp = tempfile::tempdir().expect("tempdir");
        let engine = MultiVolumeEngine::with_index_dir_and_drives(temp.path(), vec![]);
        let before = engine.get_config();
        engine.update_config(before.clone());
        assert_eq!(
            engine.get_config().revision,
            before.revision,
            "a submission without changes must not advance the revision"
        );
        let mut changed = before.clone();
        changed.content_index_max_bytes = 2048;
        engine.update_config(changed);
        assert_eq!(
            engine.get_config().revision,
            before.revision + 1,
            "a later real change advances from the unadvanced revision"
        );
    }

    #[test]
    fn an_unchanged_persisted_submission_neither_rewrites_the_file_nor_advances() {
        let temp = tempfile::tempdir().expect("tempdir");
        let config_path = temp.path().join("service.toml");
        let engine = MultiVolumeEngine::with_paths(
            &temp.path().join("index"),
            &temp.path().join("content"),
            &config_path,
            vec![],
            ServiceConfig::default(),
        );
        let before = engine.get_config();
        let serialized = toml::to_string_pretty(&before).expect("serialize config");
        std::fs::write(&config_path, &serialized).expect("write config file");
        engine
            .apply_config_toml(&serialized, before.revision, true)
            .expect("an unchanged persisted submission succeeds");
        assert_eq!(
            engine.get_config().revision,
            before.revision,
            "an unchanged submission must not advance the revision"
        );
        assert_eq!(
            std::fs::read(&config_path).expect("read config file"),
            serialized.as_bytes(),
            "an unchanged submission must not rewrite the file"
        );
    }

    #[test]
    fn a_persistence_failure_leaves_the_in_memory_config_unchanged() {
        let temp = tempfile::tempdir().expect("tempdir");
        let engine = MultiVolumeEngine::with_paths(
            &temp.path().join("index"),
            &temp.path().join("content"),
            temp.path(),
            vec![],
            ServiceConfig::default(),
        );
        let before = engine.get_config();
        let mut submitted = before.clone();
        submitted.admin_only_query = true;
        submitted.content_index_max_bytes = 2048;
        let serialized = toml::to_string_pretty(&submitted).expect("serialize config");

        let error = engine
            .apply_config_toml(&serialized, before.revision, true)
            .expect_err("a directory cannot be replaced by the configuration file");
        assert!(error.to_string().contains("could not persist"), "{error}");

        let after = engine.get_config();
        assert_eq!(
            toml::to_string(&after).expect("serialize current config"),
            toml::to_string(&before).expect("serialize original config")
        );
        assert_eq!(
            after.revision, before.revision,
            "a refused change must not advance the revision"
        );
        assert!(temp.path().is_dir());
    }

    #[test]
    fn only_an_administrator_may_change_the_administrators_only_query_mode() {
        let off = config(false);
        let on = config(true);
        assert!(
            check_admin_only_query_change(&off, &on, false)
                .expect_err("a standard user must not switch the mode on")
                .contains("administrator")
        );
        assert!(
            check_admin_only_query_change(&on, &off, false)
                .expect_err("a standard user must not switch the mode off")
                .contains("administrator")
        );
        check_admin_only_query_change(&off, &off, false)
            .expect("keeping the mode as it is is not a change");
        check_admin_only_query_change(&on, &on, false)
            .expect("keeping the mode as it is is not a change");
        check_admin_only_query_change(&off, &on, true).expect("an administrator may switch it on");
        check_admin_only_query_change(&on, &off, true).expect("an administrator may switch it off");
    }

    #[test]
    fn a_stale_expected_revision_is_refused_and_the_configuration_is_unchanged() {
        let temp = tempfile::tempdir().expect("tempdir");
        let engine = MultiVolumeEngine::with_index_dir_and_drives(temp.path(), vec![]);
        let before = engine.get_config();

        engine.update_config(ServiceConfig {
            content_index_enabled: true,
            ..before.clone()
        });
        let current = engine.get_config();
        assert_eq!(current.revision, before.revision + 1);

        let error = engine
            .apply_config_toml("content_index_enabled = false\n", before.revision, true)
            .expect_err("a submission based on a superseded revision must be refused");
        assert_eq!(
            error,
            ConfigApplyError::RevisionConflict {
                expected_revision: before.revision,
                current_revision: current.revision,
            }
        );

        let after = engine.get_config();
        assert_eq!(after.revision, current.revision);
        assert!(
            after.content_index_enabled,
            "the refused write must not land"
        );
    }

    #[test]
    fn a_second_submission_at_the_same_revision_is_refused_after_the_first_lands() {
        let temp = tempfile::tempdir().expect("tempdir");
        let engine = MultiVolumeEngine::with_index_dir_and_drives(temp.path(), vec![]);
        let before = engine.get_config();

        engine.update_config(ServiceConfig {
            content_index_enabled: true,
            ..before.clone()
        });
        assert_eq!(engine.get_config().revision, before.revision + 1);

        let error = engine
            .apply_config_toml("content_index_enabled = true\n", before.revision, true)
            .expect_err("the same expected revision must not be accepted twice");
        assert!(matches!(
            error,
            ConfigApplyError::RevisionConflict {
                expected_revision,
                ..
            } if expected_revision == before.revision
        ));
        assert_eq!(engine.get_config().revision, before.revision + 1);
    }

    #[test]
    fn a_matching_revision_is_not_refused_as_a_conflict() {
        let temp = tempfile::tempdir().expect("tempdir");
        let engine = MultiVolumeEngine::with_paths(
            &temp.path().join("index"),
            &temp.path().join("content"),
            &temp.path().join("service.toml"),
            vec![],
            ServiceConfig::default(),
        );
        let before = engine.get_config();

        match engine.apply_config_toml("content_index_enabled = true\n", before.revision, true) {
            Ok(()) => {
                assert_eq!(engine.get_config().revision, before.revision + 1);
                assert!(engine.get_config().content_index_enabled);
            }
            Err(error) => {
                assert!(
                    matches!(error, ConfigApplyError::Rejected(_)),
                    "a matching revision must not conflict: {error}"
                );
                assert!(error.to_string().contains("could not persist"), "{error}");
                assert_eq!(engine.get_config().revision, before.revision);
                assert!(!engine.get_config().content_index_enabled);
            }
        }
    }

    #[test]
    fn an_administrators_only_switch_refusal_precedes_the_revision_check() {
        let temp = tempfile::tempdir().expect("tempdir");
        let engine = MultiVolumeEngine::with_index_dir_and_drives(temp.path(), vec![]);
        let before = engine.get_config();
        engine.update_config(ServiceConfig {
            content_index_enabled: true,
            ..before.clone()
        });

        let error = engine
            .apply_config_toml("admin_only_query = true\n", before.revision, false)
            .expect_err("a standard user must not switch the mode on");
        assert!(
            matches!(error, ConfigApplyError::Rejected(_)),
            "authorization is reported before the stale revision: {error}"
        );
        assert!(error.to_string().contains("administrator"), "{error}");
        assert_eq!(engine.get_config().revision, before.revision + 1);
        assert!(!engine.get_config().admin_only_query);
    }

    #[test]
    fn reload_advances_the_revision_so_pre_reload_submissions_conflict() {
        let temp = tempfile::tempdir().expect("tempdir");
        let config_path = temp.path().join("service.toml");
        let engine = MultiVolumeEngine::with_paths(
            &temp.path().join("index"),
            &temp.path().join("content"),
            &config_path,
            vec![],
            ServiceConfig::default(),
        );
        std::fs::write(&config_path, "content_index_enabled = true\n").expect("write config");
        let before = engine.get_config();

        engine
            .reload_config_from(&config_path)
            .expect("reload the written configuration");

        let current = engine.get_config();
        assert!(current.content_index_enabled);
        assert_eq!(current.revision, before.revision + 1);

        let error = engine
            .apply_config_toml("content_index_enabled = false\n", before.revision, true)
            .expect_err("a submission based on the pre-reload revision must be refused");
        assert!(matches!(error, ConfigApplyError::RevisionConflict { .. }));
        assert!(engine.get_config().content_index_enabled);
    }

    #[test]
    fn untrusted_config_remains_untrusted_when_submission_conflicts() {
        use std::sync::atomic::Ordering;

        let temp = tempfile::tempdir().expect("tempdir");
        let config_path = temp.path().join("service.toml");
        let engine = MultiVolumeEngine::with_paths(
            &temp.path().join("index"),
            &temp.path().join("content"),
            &config_path,
            vec![],
            ServiceConfig::default(),
        );
        engine.config_trusted.store(false, Ordering::SeqCst);
        let before = engine.get_config();
        engine.update_config(ServiceConfig {
            content_index_enabled: true,
            ..before.clone()
        });

        let err = engine
            .apply_config_toml("content_index_enabled = false\n", before.revision, true)
            .expect_err("stale revision must conflict");
        assert!(matches!(err, ConfigApplyError::RevisionConflict { .. }));
        assert!(
            !engine.config_trusted.load(Ordering::SeqCst),
            "rejected submission must not flip config_trusted to true"
        );
    }
}

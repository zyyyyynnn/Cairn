// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Loading, watching, adding, removing and rescanning directory-backed folder sources.

use super::*;

impl MultiVolumeEngine {
    /// Ensures configured directory sources are loaded and watched in memory.
    pub fn ensure_folder_sources_loaded(&self) {
        let cfg = self.config.read().unwrap().clone();
        self.sync_folder_sources_from_config(&cfg.folder_sources, &cfg.excluded_paths);
    }

    pub fn folder_source_snapshot(&self) -> FolderSourceSnapshot {
        let excluded_drives = self.config.read().unwrap().excluded_drives.clone();
        let volumes = self.volumes.read().unwrap();
        let folders = self.folder_sources.read().unwrap();
        let sources = Self::summarize_sources(&excluded_drives, &volumes, &folders);
        let property_refresh = folders
            .iter()
            .map(|(&source_id, source)| (source_id, source.property_refresh.clone()))
            .collect();
        FolderSourceSnapshot {
            sources,
            property_refresh,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn wait_for_folder_source_snapshot(
        &self,
        mut predicate: impl FnMut(&FolderSourceSnapshot) -> bool,
        timeout: Duration,
    ) -> Result<FolderSourceSnapshot, String> {
        let deadline = Instant::now() + timeout;
        loop {
            let generation = self.folder_status_sync.changed.lock().unwrap().generation;
            let snapshot = self.folder_source_snapshot();
            if predicate(&snapshot) {
                return Ok(snapshot);
            }
            let mut changed = self.folder_status_sync.changed.lock().unwrap();
            if changed.generation != generation {
                continue;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!("folder source state did not settle: {snapshot:?}"));
            }
            changed = self
                .folder_status_sync
                .ready
                .wait_timeout(changed, remaining)
                .expect("folder status condvar")
                .0;
        }
    }

    pub(crate) fn notify_folder_source_changed(&self) {
        #[cfg(any(test, feature = "test-support"))]
        self.folder_status_sync.notify();
    }

    pub(super) fn sync_folder_sources_from_config(
        &self,
        configured_roots: &[String],
        excluded_paths: &[String],
    ) {
        let mut desired: Vec<(PathBuf, String)> = Vec::new();
        let mut desired_keys: HashSet<String> = HashSet::new();
        for raw in configured_roots {
            let normalized = folder_source::normalize_folder_root(Path::new(raw));
            let (path, display_root) = match normalized {
                Ok(normalized) => normalized,
                Err(err) => {
                    if let Ok(unreachable) =
                        folder_source::normalize_folder_root_syntax(Path::new(raw))
                    {
                        tracing::warn!(
                            root = %unreachable,
                            error = %err,
                            "folder source is currently unreachable; keeping its index"
                        );
                        desired_keys.insert(unreachable.to_ascii_lowercase());
                    } else {
                        tracing::warn!(root = ?raw, "folder source ignored: invalid path");
                    }
                    continue;
                }
            };
            if let Some(drive) = self.folder_source_volume_conflict(&path) {
                tracing::warn!(
                    root = %display_root,
                    drive = %drive,
                    "folder source ignored: path is inside an indexed volume"
                );
                continue;
            }
            let key = display_root.to_ascii_lowercase();
            if desired_keys.insert(key) {
                desired.push((path, display_root));
            }
        }
        if desired.len() > MAX_FOLDER_SOURCES {
            tracing::warn!(
                configured = desired.len(),
                limit = MAX_FOLDER_SOURCES,
                "folder source list truncated"
            );
            desired.truncate(MAX_FOLDER_SOURCES);
        }

        let (removed_ids, dropped_handles, present_keys) = {
            let mut folders = self.folder_sources.write().unwrap();
            let mut removed = Vec::new();
            folders.retain(|&sid, src| {
                let keep = desired_keys.contains(&src.display_root().to_ascii_lowercase());
                if !keep {
                    removed.push(sid);
                }
                keep
            });
            let mut present = HashSet::new();
            for src in folders.values_mut() {
                src.set_excluded_paths(excluded_paths);
                present.insert(src.display_root().to_ascii_lowercase());
            }
            let dropped_handles: Vec<folder_source::FolderWatcherHandle> = if removed.is_empty() {
                Vec::new()
            } else {
                let mut watchers = self.folder_watchers.lock().unwrap();
                removed
                    .iter()
                    .filter_map(|sid| watchers.remove(sid))
                    .collect()
            };
            (removed, dropped_handles, present)
        };

        drop(dropped_handles);
        if !removed_ids.is_empty() {
            self.property_pipeline.clear_sources(&removed_ids);
        }

        let mut added_any = false;
        for (root_path, display) in desired {
            let key = display.to_ascii_lowercase();
            if present_keys.contains(&key) {
                continue;
            }
            let sid = SourceId(self.next_folder_source_id.fetch_add(1, Ordering::Relaxed));
            let Ok(mut source) = folder_source::FolderSource::new(sid, &root_path) else {
                continue;
            };
            if !folder_source::reserve_scan(&self.folder_scanning, sid) {
                continue;
            }
            source.set_excluded_paths(excluded_paths);
            source.begin_scan();
            let inserted = {
                let mut folders = self.folder_sources.write().unwrap();
                if folders
                    .values()
                    .any(|s| s.display_root().eq_ignore_ascii_case(&display))
                {
                    false
                } else {
                    folders.insert(sid, source);
                    true
                }
            };
            if !inserted {
                folder_source::release_scan(&self.folder_scanning, sid);
                continue;
            }
            added_any = true;
            self.start_folder_watcher_for(sid, root_path);
            self.folder_scan_context()
                .spawn_reserved_scan(sid, unix_now_secs());
        }
        if !removed_ids.is_empty() || added_any {
            self.bump_index_revision();
        }
        self.notify_folder_source_changed();
    }

    fn folder_scan_context(&self) -> folder_source::FolderScanContext {
        let index_change = Arc::clone(&self.index_change);
        folder_source::FolderScanContext {
            sources: Arc::clone(&self.folder_sources),
            property_handles: self.property_refresh_handles(),
            scanning: Arc::clone(&self.folder_scanning),
            journal: Arc::clone(&self.index_journal),
            on_index_changed: Arc::new(move || {
                index_change.bump();
            }),
            #[cfg(any(test, feature = "test-support"))]
            status_sync: Arc::clone(&self.folder_status_sync),
        }
    }

    fn folder_source_volume_conflict(&self, root: &Path) -> Option<char> {
        let display = root.to_string_lossy();
        let drive = cairn_core::path_cache::drive_letter_prefix(&display)?.to_ascii_uppercase();
        let excluded = self.config.read().unwrap().is_drive_excluded(drive);
        if excluded {
            return None;
        }
        self.volumes
            .read()
            .unwrap()
            .contains_key(&drive)
            .then_some(drive)
    }

    fn start_folder_scan(&self, source_id: SourceId) -> Result<bool, String> {
        if !folder_source::reserve_scan(&self.folder_scanning, source_id) {
            return Ok(false);
        }
        let (root, live) = {
            let mut folders = self.folder_sources.write().unwrap();
            let Some(source) = folders.get_mut(&source_id) else {
                folder_source::release_scan(&self.folder_scanning, source_id);
                return Err(format!("source {} is not indexed", source_id.0));
            };
            source.begin_scan();
            (source.root_path.clone(), source.live_watch_enabled())
        };
        let has_watcher = {
            let mut watchers = self.folder_watchers.lock().unwrap();
            watchers.retain(|_, handle| !handle.is_finished());
            watchers.contains_key(&source_id)
        };
        if !live || !has_watcher {
            let previous = self.folder_watchers.lock().unwrap().remove(&source_id);
            drop(previous);
            self.start_folder_watcher_for(source_id, root);
        }
        if self
            .folder_scan_context()
            .spawn_reserved_scan(source_id, unix_now_secs())
        {
            Ok(true)
        } else {
            Err(format!("could not start a scan for source {}", source_id.0))
        }
    }

    fn start_folder_watcher_for(&self, source_id: SourceId, root_path: PathBuf) {
        if !root_path.is_dir() {
            let mut folders = self.folder_sources.write().unwrap();
            if let Some(src) = folders.get_mut(&source_id) {
                src.set_live_watch_enabled(false);
            }
            drop(folders);
            self.notify_folder_source_changed();
            return;
        }
        let handle_opt = {
            #[cfg(windows)]
            {
                let scan_ctx = self.folder_scan_context();
                folder_source::spawn_folder_watcher(root_path, move |events| {
                    if events
                        .iter()
                        .any(|event| matches!(event, folder_source::FolderWatchEvent::WatchFailed))
                    {
                        let mut folders = scan_ctx.sources.write().unwrap();
                        if let Some(source) = folders.get_mut(&source_id) {
                            source.set_live_watch_enabled(false);
                        }
                        tracing::warn!(
                            source = source_id.0,
                            "folder watcher stopped; source is now snapshot-only"
                        );
                        drop(folders);
                        scan_ctx.bump_index_revision();
                        scan_ctx.notify_status_changed();
                        return;
                    }
                    let outcome = {
                        let mut folders = scan_ctx.sources.write().unwrap();
                        let Some(source) = folders.get_mut(&source_id) else {
                            return;
                        };
                        let mut journal_lock = scan_ctx.journal.lock().unwrap();
                        source.apply_folder_events(
                            &events,
                            Some(&mut *journal_lock),
                            unix_now_secs(),
                        )
                    };
                    let mutated = outcome.mutated || !outcome.changed_records.is_empty();
                    if !outcome.changed_records.is_empty() {
                        scan_ctx
                            .property_handles
                            .enqueue_records_and_wake(source_id, outcome.changed_records);
                        scan_ctx.mark_property_refreshed(source_id);
                    }
                    if mutated {
                        scan_ctx.bump_index_revision();
                    }
                    if outcome.needs_rescan {
                        scan_ctx.reserve_and_spawn_scan(source_id, unix_now_secs());
                    }
                    scan_ctx.notify_status_changed();
                })
            }
            #[cfg(not(windows))]
            {
                let _ = &root_path;
                None::<folder_source::FolderWatcherHandle>
            }
        };
        let active = handle_opt.is_some();
        if !active {
            tracing::warn!(
                source = source_id.0,
                "folder watcher could not start; source stays snapshot-only"
            );
        }
        let (previous, orphan) = {
            let mut folders = self.folder_sources.write().unwrap();
            let mut watchers = self.folder_watchers.lock().unwrap();
            if let Some(src) = folders.get_mut(&source_id) {
                src.set_live_watch_enabled(active);
                let prev = if let Some(handle) = handle_opt {
                    watchers.insert(source_id, handle)
                } else {
                    watchers.remove(&source_id)
                };
                (prev, None)
            } else {
                (watchers.remove(&source_id), handle_opt)
            }
        };
        drop((previous, orphan));
        self.notify_folder_source_changed();
    }

    pub fn add_folder_source(
        &self,
        path: &Path,
        persist: bool,
    ) -> Result<SourceStatusSummary, String> {
        let (root_path, display) = folder_source::normalize_folder_root(path)?;
        let meta = std::fs::symlink_metadata(&root_path)
            .map_err(|err| format!("folder source {} is invalid: {err}", root_path.display()))?;
        if !meta.is_dir() {
            return Err(format!(
                "folder source {} is not a directory",
                root_path.display()
            ));
        }
        if let Some(drive) = self.folder_source_volume_conflict(&root_path) {
            return Err(format!(
                "folder source {display} is inside indexed volume {drive}:"
            ));
        }

        self.apply_config_change(persist, |current| {
            let mut next = current.clone();
            let already_listed = next.folder_sources.iter().any(|existing| {
                folder_source::normalize_folder_root(Path::new(existing))
                    .is_ok_and(|(_, norm)| norm.eq_ignore_ascii_case(&display))
            });
            if !already_listed {
                if next.folder_sources.len() >= MAX_FOLDER_SOURCES {
                    return Err(format!(
                        "folder source limit is {MAX_FOLDER_SOURCES}; remove one before adding {display}"
                    ));
                }
                next.folder_sources.push(display.clone());
            }
            Ok(next)
        })?;

        let folders = self.folder_sources.read().unwrap();
        folders
            .values()
            .find(|src| src.display_root().eq_ignore_ascii_case(&display))
            .map(folder_source::FolderSource::to_summary)
            .ok_or_else(|| format!("folder source {display} was not registered"))
    }

    pub fn remove_folder_source(&self, path: &Path, persist: bool) -> Result<bool, String> {
        let display = folder_source::normalize_folder_root(path)
            .map(|(_, display)| display)
            .or_else(|_| folder_source::normalize_folder_root_syntax(path))?;
        let mut removed = false;
        self.apply_config_change(persist, |current| {
            let mut next = current.clone();
            let before = next.folder_sources.len();
            next.folder_sources.retain(|existing| {
                folder_source::normalize_folder_root(Path::new(existing))
                    .map_or(!existing.eq_ignore_ascii_case(&display), |(_, norm)| {
                        !norm.eq_ignore_ascii_case(&display)
                    })
            });
            removed = next.folder_sources.len() != before;
            Ok(next)
        })?;
        Ok(removed)
    }

    pub fn active_drives(&self) -> Vec<char> {
        self.volumes.read().unwrap().keys().copied().collect()
    }

    pub fn rescan_source(&self, source_id: SourceId) -> Result<usize, String> {
        if let Some(drive) = source_id.drive_letter() {
            return self.rescan_volume(drive);
        }
        if !self.folder_sources.read().unwrap().contains_key(&source_id) {
            return Err(format!("source {} is not indexed", source_id.0));
        }
        self.start_folder_scan(source_id).map(|_| 0)
    }

    pub fn rescan_folder_sources(&self) -> usize {
        let ids: Vec<SourceId> = self
            .folder_sources
            .read()
            .unwrap()
            .keys()
            .copied()
            .collect();
        ids.into_iter()
            .filter(|&id| self.start_folder_scan(id).is_ok())
            .count()
    }

    pub fn get_sources(&self) -> Vec<SourceStatusSummary> {
        let excluded_drives = self.config.read().unwrap().excluded_drives.clone();
        let volumes = self.volumes.read().unwrap();
        let folders = self.folder_sources.read().unwrap();
        Self::summarize_sources(&excluded_drives, &volumes, &folders)
    }

    fn summarize_sources(
        excluded_drives: &[char],
        volumes: &HashMap<char, VolumeIndex>,
        folders: &HashMap<SourceId, folder_source::FolderSource>,
    ) -> Vec<SourceStatusSummary> {
        let mut summaries: Vec<SourceStatusSummary> = volumes
            .values()
            .filter(|vol| {
                !excluded_drives
                    .iter()
                    .any(|&ex| ex.eq_ignore_ascii_case(&vol.drive_letter))
            })
            .map(VolumeIndex::to_source_summary)
            .collect();
        summaries.extend(
            folders
                .values()
                .map(folder_source::FolderSource::to_summary),
        );
        summaries.sort_by_key(|s| s.source_id.0);
        summaries
    }

    /// Whether `source_id` names an indexed source a query may address. A folder source that is
    /// still scanning is known but has no rows yet; the query answers empty and the shell refreshes
    /// when the scan completes. Only an unknown or excluded source is refused.
    pub fn is_known_source(&self, source_id: SourceId) -> bool {
        if let Some(drive) = source_id.drive_letter() {
            let excluded_drives = self.config.read().unwrap().excluded_drives.clone();
            return self.volumes.read().unwrap().get(&drive).is_some_and(|_| {
                !excluded_drives
                    .iter()
                    .any(|d| d.eq_ignore_ascii_case(&drive))
            });
        }
        self.folder_sources.read().unwrap().contains_key(&source_id)
    }
}

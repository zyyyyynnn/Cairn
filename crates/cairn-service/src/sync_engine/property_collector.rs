// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Selects eligible files for extended-property extraction.

use crate::config::ServiceConfig;
use crate::exclusion::{ExclusionPath, ExclusionRules};
use cairn_core::SourceView;
use cairn_core::model::FileRecord;
use cairn_core::property_store::{PROPERTY_INDEX_EXTENSIONS, SourceId};
use cairn_protocol::status::PropertyExtractTask;
use std::collections::HashSet;
use std::path::PathBuf;

pub fn is_property_eligible_extension(ext: &str) -> bool {
    !ext.is_empty()
        && PROPERTY_INDEX_EXTENSIONS
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(ext))
}

pub(super) struct PlannedPropertyRefresh {
    pub(super) tasks: Vec<PropertyExtractTask>,
    pub(super) source_live_keys: Vec<(SourceId, HashSet<u64>)>,
    pub(super) stale_records: Vec<(SourceId, u64)>,
    pub(super) present_sources: Option<HashSet<u32>>,
}

pub(super) fn drive_is_indexed(cfg: &ServiceConfig, drive: char) -> bool {
    !cfg.excluded_drives
        .iter()
        .any(|excluded| excluded.eq_ignore_ascii_case(&drive))
}

pub(super) struct PropertyCollector {
    path_rules: ExclusionRules,
    content_rules: ExclusionRules,
    self_dirs: Vec<String>,
}

impl PropertyCollector {
    pub(super) fn new(cfg: &ServiceConfig, self_data_dirs: &[PathBuf]) -> Self {
        Self {
            path_rules: ExclusionRules::parse(&cfg.excluded_paths),
            content_rules: ExclusionRules::parse(&cfg.content_excluded_paths),
            self_dirs: self_data_dirs
                .iter()
                .map(|dir| {
                    let lower = dir.to_string_lossy().to_ascii_lowercase();
                    if lower.ends_with('\\') {
                        lower
                    } else {
                        format!("{lower}\\")
                    }
                })
                .collect(),
        }
    }

    pub(super) fn collect_source(
        &self,
        source_id: SourceId,
        view: &SourceView<'_>,
        seen: &mut HashSet<(u32, u64)>,
        selected_sources: &mut HashSet<u32>,
        planned: &mut PlannedPropertyRefresh,
    ) {
        selected_sources.insert(source_id.0);
        if let Some(present_sources) = &mut planned.present_sources {
            present_sources.insert(source_id.0);
        }
        let mut live_keys = HashSet::new();
        for (index, record) in view.records.iter().enumerate() {
            if let Some(task) = self.task_for_source(source_id, view, index as u32, record)
                && seen.insert((source_id.0, record.frn))
            {
                live_keys.insert(record.frn);
                planned.tasks.push(task);
            }
        }
        planned.source_live_keys.push((source_id, live_keys));
    }

    pub(super) fn task_for_frn(
        &self,
        source_id: SourceId,
        view: &SourceView<'_>,
        indices: Option<&[u32]>,
    ) -> Option<PropertyExtractTask> {
        indices?.iter().find_map(|&index| {
            view.records
                .get(index as usize)
                .filter(|record| !record.is_tombstone())
                .and_then(|record| self.task_for_source(source_id, view, index, record))
        })
    }

    fn task_for_source(
        &self,
        source_id: SourceId,
        view: &SourceView<'_>,
        index: u32,
        record: &FileRecord,
    ) -> Option<PropertyExtractTask> {
        if !is_property_candidate(record) {
            return None;
        }
        let ext = view
            .arena
            .get_ext(record.name_offset, record.name_len, record.ext_offset);
        if !is_property_eligible_extension(ext) {
            return None;
        }
        let path = view.path_cache.get_full_path_with_root(
            view.records,
            view.arena,
            view.root_prefix,
            index,
        );
        if self.is_excluded(&path) {
            return None;
        }
        Some(PropertyExtractTask {
            source_id,
            record_key: record.frn,
            modified_ts: record.modified_ts,
            path,
        })
    }

    fn is_excluded(&self, path: &str) -> bool {
        let prepared = ExclusionPath::new(path);
        let lower = path.to_ascii_lowercase();
        self.path_rules.excludes(&prepared)
            || self.content_rules.excludes(&prepared)
            || self.self_dirs.iter().any(|dir| {
                let root = dir.trim_end_matches('\\');
                lower == root || lower.starts_with(dir)
            })
    }
}

fn is_property_candidate(rec: &FileRecord) -> bool {
    !rec.is_tombstone() && !rec.is_dir() && !rec.is_reparse_point() && rec.size > 0
}

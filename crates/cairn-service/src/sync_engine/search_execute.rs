// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::folder_source::FolderSource;
use super::path_exclusions::PathExclusions;
use super::search::*;
use super::volume_index::BitSet;
use super::volume_index::presort::orders_for;
use super::*;
use crate::session::{QueryOwner, RowsError, SessionManager, SourceTables};
use cairn_content::{CONTENT_RESULT_TOP_K, ContentSearcher};
use cairn_core::engine::CancellationToken;
use cairn_core::property_store::SourceId;
use cairn_core::query::{QueryPolicy, detect_degraded_properties, execute_query};
use cairn_core::sort::{SortContext, SortSpec, compare_cross_source_records};
use cairn_core::syntax::{QueryDefaults, parse_query_with_extensions};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

pub(crate) struct SessionScopedQuery<'a> {
    pub sessions: &'a SessionManager,
    pub owner: &'a QueryOwner,
    pub first_page_limit: usize,
}

type SnippetRequest = (Arc<ContentSearcher>, Vec<(u64, u64)>, Vec<String>);

impl MultiVolumeEngine {
    /// Evaluates metadata and optional content search uniformly across active NTFS volumes and
    /// folder sources.
    pub fn execute_search_multi(
        &self,
        raw_query: &str,
        defaults: &QueryDefaults,
        sort_spec: &SortSpec,
        cancel: &CancellationToken,
    ) -> SearchOutcome {
        self.execute_search_multi_scoped(raw_query, defaults, sort_spec, cancel, None)
    }

    fn prepare_search(
        &self,
        raw_query: &str,
        defaults: &QueryDefaults,
        sort_spec: &SortSpec,
        cancel: &CancellationToken,
        source_scope: Option<SourceId>,
    ) -> Result<PreparedSearch, Box<SearchOutcome>> {
        let (excluded_drives, excluded_paths, quick_filter_extensions) = {
            let cfg = self.config.read().unwrap();
            (
                cfg.excluded_drives.clone(),
                cfg.excluded_paths.clone(),
                cfg.quick_filter_extensions.clone(),
            )
        };
        let query_expr = parse_query_with_extensions(raw_query, defaults, &quick_filter_extensions);
        let highlight_terms = query_expr.collect_highlight_terms();
        let mut applied_sort = query_expr
            .extract_sort_spec()
            .unwrap_or_else(|| sort_spec.clone());
        if applied_sort.keys.is_empty() {
            applied_sort = SortSpec::default();
        }
        let content_queries = query_expr.extract_content_queries();

        let drive_scope = query_expr.drive_scope();
        let presorted_source = if content_queries.is_empty()
            && applied_sort.keys.len() == 1
            && applied_sort.primary().column.supports_presorted()
        {
            match source_scope {
                Some(source) if query_expr.is_empty() => Some(source),
                None if query_expr.is_empty() || drive_scope.is_some() => self
                    .all_files_view_drive(drive_scope)
                    .and_then(SourceId::for_drive),
                _ => None,
            }
        } else {
            None
        };
        if let Some(source) = presorted_source {
            match source.drive_letter() {
                Some(drive) if !excluded_drives.contains(&drive) => {
                    self.ensure_presorted_column_for(drive, applied_sort.primary().column)
                }
                None => {
                    self.ensure_folder_presorted_column_for(source, applied_sort.primary().column)
                }
                Some(_) => {}
            }
        }

        let mut content_plan: Option<(Arc<ContentSearcher>, ContentHits, Vec<String>)> = None;
        if !content_queries.is_empty() {
            let searcher = if self.content_index_status().state.is_ready() {
                self.get_or_create_content_searcher()
            } else {
                None
            };
            let Some(searcher) = searcher else {
                let props = self.property_pipeline.read_tables();
                let degraded = detect_degraded_properties(&props, &query_expr, &applied_sort);
                return Err(Box::new(SearchOutcome::empty(
                    highlight_terms,
                    applied_sort,
                    degraded,
                )));
            };
            let Some((hits, snippet_terms)) =
                collect_content_hits(&searcher, &query_expr, &content_queries, cancel)
            else {
                let props = self.property_pipeline.read_tables();
                let degraded = detect_degraded_properties(&props, &query_expr, &applied_sort);
                return Err(Box::new(SearchOutcome::empty(
                    highlight_terms,
                    applied_sort,
                    degraded,
                )));
            };
            content_plan = Some((searcher, hits, snippet_terms));
        }

        Ok(PreparedSearch {
            excluded_drives,
            excluded_paths,
            query_expr,
            highlight_terms,
            applied_sort,
            drive_scope,
            presorted_source,
            content_plan,
            source_scope,
        })
    }

    pub fn execute_search_multi_scoped(
        &self,
        raw_query: &str,
        defaults: &QueryDefaults,
        sort_spec: &SortSpec,
        cancel: &CancellationToken,
        source_scope: Option<SourceId>,
    ) -> SearchOutcome {
        match self.prepare_search(raw_query, defaults, sort_spec, cancel, source_scope) {
            Ok(prepared) => self.with_sources_for_rows(|tables| {
                self.execute_prepared_search(prepared, &tables, cancel)
            }),
            Err(empty) => *empty,
        }
    }

    pub(crate) fn execute_search_session_scoped(
        &self,
        raw_query: &str,
        defaults: &QueryDefaults,
        sort_spec: &SortSpec,
        cancel: &CancellationToken,
        source_scope: Option<SourceId>,
        scoped: SessionScopedQuery<'_>,
    ) -> Result<SessionQueryOutcome, RowsError> {
        let prepared =
            match self.prepare_search(raw_query, defaults, sort_spec, cancel, source_scope) {
                Err(empty) => {
                    let SearchOutcome {
                        rows,
                        total: total_matches,
                        highlight_terms,
                        snippets,
                        total_bytes,
                        applied_sort,
                        degraded,
                    } = *empty;
                    let prepared_session = scoped.sessions.prepare_session(
                        scoped.owner.clone(),
                        rows,
                        &highlight_terms,
                    );
                    let (session_id, session) = prepared_session.finish(snippets, &mut []);
                    if !cancel.is_cancelled() {
                        scoped.sessions.insert_session(session_id, session);
                    }
                    return Ok(SessionQueryOutcome {
                        session_id,
                        total_matches,
                        total_bytes,
                        applied_sort,
                        degraded,
                        first_page: Vec::new(),
                    });
                }
                Ok(prepared) => prepared,
            };
        let (prepared_session, mut first_page, snippet_request, meta) = self
            .with_sources_for_rows(|tables| {
                let (outcome, snippet_request) =
                    self.execute_prepared_search_pending(prepared, &tables, cancel);
                let SearchOutcome {
                    rows,
                    total: total_matches,
                    highlight_terms,
                    total_bytes,
                    applied_sort,
                    degraded,
                    ..
                } = outcome;
                let prepared_session =
                    scoped
                        .sessions
                        .prepare_session(scoped.owner.clone(), rows, &highlight_terms);
                let first_page = scoped.sessions.first_page_for(
                    &prepared_session,
                    crate::session::SessionPage {
                        sources: &tables,
                        offset: 0,
                        limit: scoped.first_page_limit,
                    },
                )?;
                Ok((
                    prepared_session,
                    first_page,
                    snippet_request,
                    (total_matches, total_bytes, applied_sort, degraded),
                ))
            })?;
        let (total_matches, total_bytes, applied_sort, degraded) = meta;
        let snippets = compute_snippets(snippet_request, cancel);
        let (session_id, session) = prepared_session.finish(snippets, &mut first_page);
        if !cancel.is_cancelled() {
            scoped.sessions.insert_session(session_id, session);
        }
        Ok(SessionQueryOutcome {
            session_id,
            total_matches,
            total_bytes,
            applied_sort,
            degraded,
            first_page,
        })
    }

    fn execute_prepared_search(
        &self,
        prepared: PreparedSearch,
        tables: &SourceTables<'_>,
        cancel: &CancellationToken,
    ) -> SearchOutcome {
        let (mut outcome, snippet_request) =
            self.execute_prepared_search_pending(prepared, tables, cancel);
        outcome.snippets = compute_snippets(snippet_request, cancel);
        outcome
    }

    fn execute_prepared_search_pending(
        &self,
        prepared: PreparedSearch,
        tables: &SourceTables<'_>,
        cancel: &CancellationToken,
    ) -> (SearchOutcome, Option<SnippetRequest>) {
        let PreparedSearch {
            excluded_drives,
            excluded_paths,
            query_expr,
            highlight_terms,
            applied_sort,
            drive_scope,
            presorted_source,
            content_plan,
            source_scope,
        } = prepared;
        let mut snippet_request: Option<SnippetRequest> = None;
        let mut all_results = Vec::new();
        let mut single_rows = None;
        let mut total_bytes = 0u64;
        let volumes = tables.volumes;
        let folders = tables.folders;
        let properties = tables.properties;
        let degraded = detect_degraded_properties(properties, &query_expr, &applied_sort);
        let exclusions = PathExclusions::new(volumes, &excluded_paths);

        let active_vols: Vec<&VolumeIndex> = volumes
            .values()
            .filter(|vol| vol.is_active(&excluded_drives))
            .filter(|vol| {
                source_scope
                    .is_none_or(|scope| SourceId::for_drive(vol.drive_letter) == Some(scope))
            })
            .collect();
        let active_folders: Vec<&FolderSource> = folders
            .values()
            .filter(|f| f.is_active())
            .filter(|f| source_scope.is_none_or(|scope| f.source_id == scope))
            .collect();

        if let Some(drive) = presorted_source.and_then(SourceId::drive_letter) {
            let folder_conflict = active_folders.iter().any(|f| folder_is_on_drive(f, drive));
            let view_allowed = !folder_conflict
                && match drive_scope {
                    Some(_) => active_vols.iter().any(|vol| vol.drive_letter == drive),
                    None => {
                        active_folders.is_empty()
                            && active_vols.len() == 1
                            && active_vols[0].drive_letter == drive
                    }
                };
            if view_allowed
                && degraded.is_none()
                && let Some(volume) = volumes.get(&drive)
                && volume
                    .presorted_order(applied_sort.primary().column)
                    .is_some()
            {
                return (
                    Self::all_files_outcome(
                        volume,
                        applied_sort,
                        exclusions,
                        cancel,
                        highlight_terms,
                        degraded,
                    ),
                    None,
                );
            }
        }

        if let Some(scope) = presorted_source.filter(|id| id.drive_letter().is_none())
            && degraded.is_none()
            && let Some(folder) = active_folders
                .iter()
                .copied()
                .find(|folder| folder.source_id == scope)
            && folder
                .presorted_order(applied_sort.primary().column)
                .is_some()
        {
            return (
                Self::folder_all_files_outcome(
                    folder,
                    applied_sort,
                    cancel,
                    highlight_terms,
                    degraded,
                ),
                None,
            );
        }

        let single_source = active_vols.len() + active_folders.len() == 1;
        let presorted_orders =
            orders_for(&applied_sort, single_source, &active_vols, &active_folders);

        let mut sources: Vec<QuerySource<'_>> =
            Vec::with_capacity(active_vols.len() + active_folders.len());
        for vol in active_vols {
            sources.push(QuerySource::from_source(vol));
        }
        for folder in active_folders {
            sources.push(QuerySource::from_source(folder));
        }
        let content_only_plan = content_plan.as_ref().map(|(_, hits, _)| hits);

        for src in &sources {
            if cancel.is_cancelled() {
                return (
                    SearchOutcome::empty(highlight_terms, applied_sort, degraded),
                    None,
                );
            }
            let sid = src.view.source_id;
            let generation = src.view.generation;
            let presorted_order = presorted_orders.get(&sid).copied();
            let mut matched = match content_only_plan {
                Some(ContentHits::Disjunction(by_source) | ContentHits::Conjunction(by_source)) => {
                    let Some(frns) = by_source.get(&sid) else {
                        continue;
                    };
                    let bits = hit_bitset_for_source(src, frns, cancel);
                    if cancel.is_cancelled() {
                        return (
                            SearchOutcome::empty(highlight_terms, applied_sort, degraded),
                            None,
                        );
                    }
                    let resolver = |_term: &str, idx: u32| bits.contains(idx as usize);
                    let policy = QueryPolicy {
                        sort: applied_sort.clone(),
                        content_hit: Some(&resolver),
                        skip_sort: !single_source,
                        presorted_order,
                    };
                    execute_query(&src.view, properties, &query_expr, &policy, cancel).rows
                }
                Some(ContentHits::General {
                    term_index,
                    by_source,
                }) => {
                    let sets: Vec<BitSet> = by_source
                        .get(&sid)
                        .map(|frns_by_term| {
                            frns_by_term
                                .iter()
                                .map(|frns| hit_bitset_for_source(src, frns, cancel))
                                .collect()
                        })
                        .unwrap_or_default();
                    if cancel.is_cancelled() {
                        return (
                            SearchOutcome::empty(highlight_terms, applied_sort, degraded),
                            None,
                        );
                    }
                    let resolver = |term: &str, idx: u32| {
                        term_index.get(term).is_some_and(|&slot| {
                            sets.get(slot)
                                .is_some_and(|bits| bits.contains(idx as usize))
                        })
                    };
                    let policy = QueryPolicy {
                        sort: applied_sort.clone(),
                        content_hit: Some(&resolver),
                        skip_sort: !single_source,
                        presorted_order,
                    };
                    execute_query(&src.view, properties, &query_expr, &policy, cancel).rows
                }
                None => {
                    let policy = QueryPolicy {
                        sort: applied_sort.clone(),
                        content_hit: None,
                        skip_sort: !single_source,
                        presorted_order,
                    };
                    execute_query(&src.view, properties, &query_expr, &policy, cancel).rows
                }
            };

            let Some(src_bytes) =
                filter_unique_source_matches(&src.view, &mut matched, &exclusions, cancel)
            else {
                return (
                    SearchOutcome::empty(highlight_terms, applied_sort, degraded),
                    None,
                );
            };
            total_bytes = total_bytes.saturating_add(src_bytes);
            if single_source {
                single_rows = Some(MatchedRows::SingleSource {
                    source_id: sid,
                    generation,
                    indices: matched.into_boxed_slice(),
                });
                break;
            }
            all_results.reserve(matched.len());
            for record_idx in matched {
                all_results.push(SearchResultItem {
                    source_id: sid,
                    record_idx,
                    generation,
                });
            }
        }

        if !single_source && all_results.len() > 1 && !cancel.is_cancelled() {
            let ctx_by_id: HashMap<SourceId, SortContext<'_>> = sources
                .iter()
                .map(|s| (s.view.source_id, s.view.sort_context(Some(properties))))
                .collect();
            all_results.par_sort_unstable_by(|a, b| {
                let ctx_a = &ctx_by_id[&a.source_id];
                let ctx_b = &ctx_by_id[&b.source_id];
                compare_cross_source_records(
                    ctx_a,
                    a.record_idx,
                    ctx_b,
                    b.record_idx,
                    &applied_sort,
                )
                .then_with(|| a.source_id.0.cmp(&b.source_id.0))
                .then_with(|| a.record_idx.cmp(&b.record_idx))
            });
        }

        if cancel.is_cancelled() {
            return (
                SearchOutcome::empty(highlight_terms, applied_sort, degraded),
                None,
            );
        }

        let rows =
            single_rows.unwrap_or_else(|| MatchedRows::Merged(all_results.into_boxed_slice()));
        if let Some((searcher, _, snippet_terms)) = content_plan
            && !rows.is_empty()
            && !snippet_terms.is_empty()
        {
            let src_by_id: HashMap<SourceId, &QuerySource<'_>> =
                sources.iter().map(|s| (s.view.source_id, s)).collect();
            let limit = rows.len().min(CONTENT_RESULT_TOP_K);
            let mut keys = Vec::with_capacity(limit);
            for item in rows.iter().take(limit) {
                if let Some(src) = src_by_id.get(&item.source_id)
                    && let Some(rec) = src.view.records.get(item.record_idx as usize)
                {
                    keys.push((item.source_id.0 as u64, rec.frn));
                }
            }
            if !keys.is_empty() {
                snippet_request = Some((searcher, keys, snippet_terms));
            }
        }

        let total = rows.len();
        (
            SearchOutcome {
                rows: MatchSet::Items(rows),
                total,
                highlight_terms,
                snippets: HashMap::new(),
                total_bytes,
                applied_sort,
                degraded,
            },
            snippet_request,
        )
    }
}

fn compute_snippets(
    request: Option<SnippetRequest>,
    cancel: &CancellationToken,
) -> HashMap<(u32, u64), Vec<String>> {
    let mut snippets = HashMap::new();
    if let Some((searcher, keys, snippet_terms)) = request
        && !cancel.is_cancelled()
    {
        match searcher.snippets_for_keys(&keys, &snippet_terms) {
            Ok(by_key) => {
                for ((vol_id, frn), list) in by_key {
                    if let Ok(sid) = u32::try_from(vol_id) {
                        snippets.insert((sid, frn), list);
                    }
                }
            }
            Err(err) => {
                tracing::warn!("snippet extraction failed: {err}");
            }
        }
    }
    snippets
}

#[cfg(test)]
mod tests {
    use super::SessionScopedQuery;
    use crate::session::{DEFAULT_SESSION_TTL, QueryOwner, RowsError, SessionManager, SystemClock};
    use crate::sync_engine::{MultiVolumeEngine, VolumeIndex};
    use cairn_core::engine::CancellationToken;
    use cairn_core::sort::SortSpec;
    use cairn_core::syntax::QueryDefaults;
    use cairn_ntfs::mft::ExtractedItem;

    #[test]
    fn cancelled_session_query_does_not_insert_or_evict_active_sessions() {
        let temp = tempfile::tempdir().expect("tempdir");
        let engine = MultiVolumeEngine::with_index_dir_and_drives(temp.path(), Vec::new());
        let mut vol = VolumeIndex::new('C');
        vol.ingest_items(vec![ExtractedItem {
            frn: 10,
            parent_frn: 5,
            name: "alpha.txt".to_string(),
            is_dir: false,
            size: 16,
            created_ts: 1,
            modified_ts: 1,
            flags: 0,
            is_reparse_point: false,
        }]);
        engine.volumes.write().unwrap().insert('C', vol);

        let sessions = SessionManager::new(1, DEFAULT_SESSION_TTL, SystemClock::new());
        let owner = QueryOwner::default();
        let live_cancel = CancellationToken::new();
        let live = engine
            .execute_search_session_scoped(
                "alpha",
                &QueryDefaults::default(),
                &SortSpec::default(),
                &live_cancel,
                None,
                SessionScopedQuery {
                    sessions: &sessions,
                    owner: &owner,
                    first_page_limit: 10,
                },
            )
            .expect("live query succeeds");

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let skipped = engine
            .execute_search_session_scoped(
                "alpha",
                &QueryDefaults::default(),
                &SortSpec::default(),
                &cancelled,
                None,
                SessionScopedQuery {
                    sessions: &sessions,
                    owner: &owner,
                    first_page_limit: 10,
                },
            )
            .expect("cancelled query returns cleanly");

        assert!(
            engine
                .with_sources_for_rows(|tables| {
                    sessions.get_rows_multi(&owner, live.session_id, 0, 10, &tables)
                })
                .is_ok(),
            "active session must not be evicted by a cancelled query"
        );
        assert_eq!(
            engine.with_sources_for_rows(|tables| {
                sessions.get_rows_multi(&owner, skipped.session_id, 0, 10, &tables)
            }),
            Err(RowsError::UnknownSession),
            "cancelled query must not be stored in SessionManager"
        );
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use cairn_core::arena::NamePool;
use cairn_core::engine::CancellationToken;
use cairn_core::model::{FLAG_DIRECTORY, FileRecord};
use cairn_core::path_cache::{DirectoryPathCache, normalize_root};
use cairn_core::property_store::PropertySideTables;
use cairn_core::query::{QueryPolicy, SourceView, detect_degraded_properties, execute_query};
use cairn_core::sort::{SortContext, SortSpec, compare_cross_source_records};
use cairn_core::syntax::{MAX_CHILD_FILTERS, MAX_CONTENT_TERMS, parse_query_with};
use cairn_protocol::framed::FramedPipeStream;
use cairn_protocol::message::{
    ClientRequest, ERROR_CODE_CONFIG_REVISION_CONFLICT, ERROR_CODE_INVALID_REQUEST,
    ERROR_CODE_QUERY_TOO_COMPLEX, Envelope, FileRowData, IndexCursor, MAX_SORT_KEYS,
    PROTOCOL_VERSION, ResponsePayload, SourceId, config_revision_conflict_message,
    folder_source_not_configured_message,
};
use cairn_protocol::status::{
    ContentIndexState, ContentIndexStatus, INDEX_JOURNAL_MAX_BYTES, INDEX_JOURNAL_MAX_ENTRIES,
    IndexJournalEntry, IndexJournalStatus, JournalChangeKind, PropertyIndexStatus, SourceKind,
    SourceStatusSummary, VolumeState, VolumeStatusSummary,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::windows::named_pipe::ServerOptions;

const JOURNAL_RESIDENT_BYTES: usize = 512;

fn property_index_status(enabled: bool) -> PropertyIndexStatus {
    PropertyIndexStatus {
        state: if enabled {
            ContentIndexState::Ready
        } else {
            ContentIndexState::Disabled
        },
        enabled,
        ..PropertyIndexStatus::default()
    }
}

fn journal_status(enabled: bool, entries: &[IndexJournalEntry]) -> IndexJournalStatus {
    IndexJournalStatus {
        enabled,
        entry_count: entries.len(),
        resident_bytes: JOURNAL_RESIDENT_BYTES,
        max_entries: INDEX_JOURNAL_MAX_ENTRIES,
        max_bytes: INDEX_JOURNAL_MAX_BYTES,
        oldest_seq: entries.first().map_or(0, |entry| entry.seq),
        newest_seq: entries.last().map_or(0, |entry| entry.seq),
    }
}

fn config_switch(config_toml: &str, key: &str) -> bool {
    toml::from_str::<toml::Value>(config_toml)
        .ok()
        .and_then(|config| config.get(key).and_then(toml::Value::as_bool))
        .unwrap_or(false)
}

struct ProjectedSource {
    source_id: SourceId,
    root_prefix: Arc<str>,
    records: Vec<FileRecord>,
    arena: NamePool,
    path_cache: DirectoryPathCache,
    row_by_record: Vec<Option<usize>>,
}

impl ProjectedSource {
    fn view(&self) -> SourceView<'_> {
        SourceView {
            source_id: self.source_id,
            root_prefix: &self.root_prefix,
            records: &self.records,
            arena: &self.arena,
            path_cache: &self.path_cache,
            generation: 1,
        }
    }
}

fn normalize_directory_path(path: &str) -> String {
    let mut normalized = path.trim().replace('/', "\\");
    if !normalized.ends_with('\\') {
        normalized.push('\\');
    }
    normalized
}

fn parent_directory_path(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('\\');
    let slash = trimmed.rfind('\\')?;
    Some(trimmed[..=slash].replace('/', "\\"))
}

fn last_segment(path: &str) -> &str {
    path.trim_end_matches('\\')
        .rsplit('\\')
        .next()
        .unwrap_or(path)
}

fn row_full_directory_path(row: &FileRowData) -> String {
    format!("{}{}\\", normalize_directory_path(&row.path), row.name)
}

struct ProjectionBuilder<'a> {
    rows: &'a [FileRowData],
    dir_rows: HashMap<String, usize>,
    root_prefix: Arc<str>,
    root_key: String,
    volume_id: u16,
    records: Vec<FileRecord>,
    row_by_record: Vec<Option<usize>>,
    dir_nodes: HashMap<String, u32>,
    arena: NamePool,
    next_structural_frn: u64,
}

impl<'a> ProjectionBuilder<'a> {
    fn new(source_root: &str, rows: &'a [FileRowData], source_rows: &[usize]) -> Self {
        let root_prefix = normalize_root(source_root);
        let root_key = root_prefix.to_ascii_lowercase();
        let volume_id = root_prefix
            .chars()
            .next()
            .and_then(FileRecord::volume_id_from_drive)
            .unwrap_or(0);
        let mut dir_rows = HashMap::new();
        for &row_idx in source_rows {
            let row = &rows[row_idx];
            if row.is_dir {
                dir_rows
                    .entry(row_full_directory_path(row).to_ascii_lowercase())
                    .or_insert(row_idx);
            }
        }
        Self {
            rows,
            dir_rows,
            root_prefix,
            root_key,
            volume_id,
            records: Vec::new(),
            row_by_record: Vec::new(),
            dir_nodes: HashMap::new(),
            arena: NamePool::default(),
            next_structural_frn: u64::MAX,
        }
    }

    fn ensure_dir(&mut self, dir_path: &str) -> u32 {
        let normalized = normalize_directory_path(dir_path);
        let key = normalized.to_ascii_lowercase();
        if key == self.root_key {
            return FileRecord::ROOT_PARENT;
        }
        if let Some(&idx) = self.dir_nodes.get(&key) {
            return idx;
        }
        let parent = parent_directory_path(&normalized);
        let parent_idx = match parent.as_deref() {
            Some(parent) if parent.to_ascii_lowercase() == self.root_key => FileRecord::ROOT_PARENT,
            Some(parent) => self.ensure_dir(parent),
            None => FileRecord::ROOT_PARENT,
        };
        let row_idx = self.dir_rows.get(&key).copied();
        let (frn, flags, size, modified_ts, created_ts) = if let Some(row_idx) = row_idx {
            let row = &self.rows[row_idx];
            (
                row.frn,
                row.flags | FLAG_DIRECTORY,
                row.size,
                row.modified_ts,
                row.created_ts,
            )
        } else {
            let frn = self.next_structural_frn;
            self.next_structural_frn = self.next_structural_frn.wrapping_sub(1);
            (frn, FLAG_DIRECTORY, 0, 0, 0)
        };
        let name = row_idx
            .map(|row_idx| self.rows[row_idx].name.as_str())
            .unwrap_or_else(|| last_segment(&normalized));
        let (name_offset, name_len, ext_offset) = self.arena.insert(name);
        let index = u32::try_from(self.records.len()).expect("synthetic records fit u32");
        self.records.push(FileRecord {
            frn,
            parent_idx,
            name_offset,
            name_len,
            ext_offset,
            volume_id: self.volume_id,
            flags,
            size,
            modified_ts,
            created_ts,
        });
        self.row_by_record.push(row_idx);
        self.dir_nodes.insert(key, index);
        index
    }

    fn add_row(&mut self, row_idx: usize, parent_idx: u32) -> u32 {
        let row = &self.rows[row_idx];
        let (name_offset, name_len, ext_offset) = self.arena.insert(&row.name);
        let index = u32::try_from(self.records.len()).expect("synthetic records fit u32");
        let flags = row.flags | if row.is_dir { FLAG_DIRECTORY } else { 0 };
        self.records.push(FileRecord {
            frn: row.frn,
            parent_idx,
            name_offset,
            name_len,
            ext_offset,
            volume_id: self.volume_id,
            flags,
            size: row.size,
            modified_ts: row.modified_ts,
            created_ts: row.created_ts,
        });
        self.row_by_record.push(Some(row_idx));
        index
    }
}

fn project_source(source: &SourceStatusSummary, rows: &[FileRowData]) -> ProjectedSource {
    let source_rows: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter_map(|(idx, row)| (row.source_id == source.source_id).then_some(idx))
        .collect();
    let mut builder = ProjectionBuilder::new(&source.root_path, rows, &source_rows);
    for &row_idx in &source_rows {
        let row = &rows[row_idx];
        if row.is_dir {
            builder.ensure_dir(&row_full_directory_path(row));
        } else {
            let parent_idx = builder.ensure_dir(&row.path);
            builder.add_row(row_idx, parent_idx);
        }
    }
    ProjectedSource {
        source_id: source.source_id,
        root_prefix: builder.root_prefix,
        records: builder.records,
        arena: builder.arena,
        path_cache: DirectoryPathCache::new(),
        row_by_record: builder.row_by_record,
    }
}

struct SyntheticState {
    rows: Vec<FileRowData>,
    sessions: HashMap<u64, Vec<FileRowData>>,
    next_session: u64,
    next_folder_source_id: Option<u32>,
    content_enabled: bool,
    property_enabled: bool,
    config_revision: u64,
    journal_enabled: bool,
    sources: Vec<SourceStatusSummary>,
    journal: Vec<IndexJournalEntry>,
}

impl SyntheticState {
    fn new() -> Self {
        let mut rows = Vec::with_capacity(260);
        let base_ts = 1_760_000_000i64;
        let special = [
            ("Cargo.toml", r"C:\Workspace\Cairn\", 4_096u64, false),
            (
                "cairn_nsh_migration.md",
                r"C:\Workspace\Cairn\docs\",
                12_288,
                false,
            ),
            ("Cairn", r"C:\Workspace\", 0, true),
            ("架构设计.md", r"C:\Workspace\Cairn\docs\", 8_192, false),
        ];
        for (idx, (name, path, size, is_dir)) in special.into_iter().enumerate() {
            rows.push(FileRowData {
                frn: (idx + 1) as u64,
                name: name.to_owned(),
                path: path.to_owned(),
                size,
                modified_ts: base_ts + (idx as i64) * 60,
                created_ts: base_ts - 3_600 + (idx as i64) * 60,
                is_dir,
                source_id: SourceId(0),
                ..FileRowData::default()
            });
        }
        for idx in 0..256u64 {
            let name = format!("item-{idx:03}.txt");
            let path = if idx % 2 == 0 {
                r"C:\Workspace\Cairn\fixtures\".to_owned()
            } else {
                r"C:\Projects\Alpha\".to_owned()
            };
            rows.push(FileRowData {
                frn: 100 + idx,
                name,
                path,
                size: (idx + 1) * 1_024,
                modified_ts: base_ts + (idx as i64) * 120,
                created_ts: base_ts - 86_400 + (idx as i64) * 120,
                is_dir: false,
                source_id: if idx % 2 == 0 {
                    SourceId(0)
                } else {
                    SourceId(10_000)
                },
                ..FileRowData::default()
            });
        }
        let sources = vec![
            SourceStatusSummary {
                source_id: SourceId(0),
                kind: SourceKind::NtfsVolume,
                root_path: r"C:\".to_owned(),
                volume_guid: "{synthetic-c}".to_owned(),
                status: VolumeState::Synced,
                indexed_count: 132,
                live_watch_enabled: true,
            },
            SourceStatusSummary {
                source_id: SourceId(10_000),
                kind: SourceKind::Folder,
                root_path: r"C:\Projects\Alpha".to_owned(),
                volume_guid: String::new(),
                status: VolumeState::Synced,
                indexed_count: 128,
                live_watch_enabled: true,
            },
        ];
        let journal = vec![
            IndexJournalEntry {
                seq: 1,
                timestamp_ts: base_ts,
                source_id: SourceId(0),
                frn: 1,
                kind: JournalChangeKind::Created,
                path: r"C:\Workspace\Cairn\Cargo.toml".to_owned(),
                old_path: None,
            },
            IndexJournalEntry {
                seq: 2,
                timestamp_ts: base_ts + 60,
                source_id: SourceId(10_000),
                frn: 101,
                kind: JournalChangeKind::Renamed,
                path: r"C:\Projects\Alpha\item-001.txt".to_owned(),
                old_path: Some(r"C:\Projects\Alpha\draft-001.txt".to_owned()),
            },
        ];
        Self {
            rows,
            sessions: HashMap::new(),
            next_session: 1,
            next_folder_source_id: Some(10_001),
            content_enabled: false,
            property_enabled: false,
            config_revision: 1,
            journal_enabled: true,
            sources,
            journal,
        }
    }

    fn property_tables(&self) -> PropertySideTables {
        let mut tables = PropertySideTables::new(self.property_enabled);
        if self.property_enabled {
            for row in &self.rows {
                if let Some(properties) = &row.properties {
                    tables.upsert(row.source_id, row.frn, properties, row.modified_ts);
                }
            }
        }
        tables
    }

    fn volumes(&self) -> Vec<VolumeStatusSummary> {
        vec![VolumeStatusSummary {
            drive_letter: 'C',
            volume_guid: "{synthetic-c}".to_owned(),
            status: VolumeState::Synced,
            indexed_count: self.rows.len() as u64,
            usn_enabled: true,
        }]
    }

    fn handle(&mut self, request: ClientRequest) -> ResponsePayload {
        match request {
            ClientRequest::Hello { .. } => ResponsePayload::HelloAck {
                server_protocol_version: u32::from(PROTOCOL_VERSION),
                caller_is_admin: true,
            },
            ClientRequest::Query {
                query_id,
                raw_query,
                defaults,
                mut sort_spec,
                first_page_limit,
                source_scope,
            } => {
                if let Some(source_id) = source_scope
                    && !self
                        .sources
                        .iter()
                        .any(|source| source.source_id == source_id)
                {
                    return ResponsePayload::Error {
                        code: ERROR_CODE_INVALID_REQUEST,
                        message: format!(
                            "query source_scope {} is not an active indexed source",
                            source_id.0
                        ),
                    };
                }
                let parsed = parse_query_with(&raw_query, &defaults);
                let content_terms = parsed.content_term_count();
                if content_terms > MAX_CONTENT_TERMS {
                    return ResponsePayload::Error {
                        code: ERROR_CODE_QUERY_TOO_COMPLEX,
                        message: format!(
                            "query carries {content_terms} content terms; the limit is {MAX_CONTENT_TERMS}"
                        ),
                    };
                }
                let child_filters = parsed.child_filter_count();
                if child_filters > MAX_CHILD_FILTERS {
                    return ResponsePayload::Error {
                        code: ERROR_CODE_QUERY_TOO_COMPLEX,
                        message: format!(
                            "query carries {child_filters} child filters; the limit is {MAX_CHILD_FILTERS}"
                        ),
                    };
                }
                sort_spec.keys.truncate(MAX_SORT_KEYS);
                let mut applied_sort = parsed
                    .extract_sort_spec()
                    .unwrap_or_else(|| sort_spec.clone());
                if applied_sort.keys.is_empty() {
                    applied_sort = SortSpec::default();
                }
                let properties = self.property_tables();
                let degraded = detect_degraded_properties(&properties, &parsed, &applied_sort);
                let matched: Vec<FileRowData> = if content_terms > 0 {
                    Vec::new()
                } else {
                    let active_sources: Vec<&SourceStatusSummary> = self
                        .sources
                        .iter()
                        .filter(|source| source_scope.is_none_or(|scope| source.source_id == scope))
                        .collect();
                    let single_source = active_sources.len() == 1;
                    let projections: Vec<ProjectedSource> = active_sources
                        .iter()
                        .map(|source| project_source(source, &self.rows))
                        .collect();
                    let cancel = CancellationToken::new();
                    let mut matches = Vec::new();
                    for (projection_index, projection) in projections.iter().enumerate() {
                        let view = projection.view();
                        let policy = QueryPolicy {
                            sort: applied_sort.clone(),
                            content_hit: None,
                            skip_sort: !single_source,
                            presorted_order: None,
                        };
                        let result = execute_query(&view, &properties, &parsed, &policy, &cancel);
                        matches.extend(
                            result
                                .rows
                                .into_iter()
                                .filter(|&record_idx| {
                                    projection
                                        .row_by_record
                                        .get(record_idx as usize)
                                        .copied()
                                        .flatten()
                                        .is_some()
                                })
                                .map(|record_idx| (projection_index, record_idx)),
                        );
                    }
                    if !single_source && matches.len() > 1 {
                        let contexts: Vec<SortContext<'_>> = projections
                            .iter()
                            .map(|projection| projection.view().sort_context(Some(&properties)))
                            .collect();
                        matches.sort_unstable_by(
                            |&(left_source, left_record), &(right_source, right_record)| {
                                compare_cross_source_records(
                                    &contexts[left_source],
                                    left_record,
                                    &contexts[right_source],
                                    right_record,
                                    &applied_sort,
                                )
                                .then_with(|| {
                                    projections[left_source]
                                        .source_id
                                        .0
                                        .cmp(&projections[right_source].source_id.0)
                                })
                                .then_with(|| left_record.cmp(&right_record))
                            },
                        );
                    }
                    matches
                        .into_iter()
                        .filter_map(|(projection_index, record_idx)| {
                            let row_idx = projections[projection_index]
                                .row_by_record
                                .get(record_idx as usize)
                                .copied()
                                .flatten()?;
                            Some(self.rows[row_idx].clone())
                        })
                        .collect()
                };
                let total_matches = matched.len();
                let total_bytes = matched.iter().map(|row| row.size).sum();
                let first_page: Vec<FileRowData> =
                    matched.iter().take(first_page_limit).cloned().collect();
                let session_id = self.next_session;
                self.next_session += 1;
                self.sessions.insert(session_id, matched);
                ResponsePayload::QueryResult {
                    query_id,
                    session_id,
                    total_matches,
                    total_bytes,
                    first_page,
                    applied_sort,
                    degraded,
                    index_cursor: IndexCursor {
                        epoch: 1,
                        revision: 1,
                    },
                }
            }
            ClientRequest::GetRows {
                session_id,
                offset,
                limit,
            } => {
                let rows = self
                    .sessions
                    .get(&session_id)
                    .map(|rows| rows.iter().skip(offset).take(limit).cloned().collect())
                    .unwrap_or_default();
                ResponsePayload::RowsResult {
                    session_id,
                    offset,
                    rows,
                }
            }
            ClientRequest::Cancel { .. } => ResponsePayload::CancelAck,
            ClientRequest::GetStatus => ResponsePayload::StatusAck,
            ClientRequest::GetSources => ResponsePayload::SourcesResult {
                sources: self.sources.clone(),
            },
            ClientRequest::AddFolderSource { path } => {
                let Some(next_id) = self.next_folder_source_id else {
                    return ResponsePayload::Error {
                        code: ERROR_CODE_INVALID_REQUEST,
                        message: "folder source identifier space exhausted".to_owned(),
                    };
                };
                self.next_folder_source_id = next_id.checked_add(1);
                self.sources.push(SourceStatusSummary {
                    source_id: SourceId(next_id),
                    kind: SourceKind::Folder,
                    root_path: path,
                    volume_guid: String::new(),
                    status: VolumeState::Synced,
                    indexed_count: 0,
                    live_watch_enabled: true,
                });
                ResponsePayload::SourcesResult {
                    sources: self.sources.clone(),
                }
            }
            ClientRequest::RemoveFolderSource { path } => {
                let before = self.sources.len();
                self.sources.retain(|source| {
                    !(matches!(source.kind, SourceKind::Folder) && source.root_path == path)
                });
                if self.sources.len() == before {
                    return ResponsePayload::Error {
                        code: ERROR_CODE_INVALID_REQUEST,
                        message: folder_source_not_configured_message(&path),
                    };
                }
                ResponsePayload::SourcesResult {
                    sources: self.sources.clone(),
                }
            }
            ClientRequest::Rescan { volume_id } => ResponsePayload::RescanAck {
                volume_id,
                success: true,
            },
            ClientRequest::RescanSource { source_id } => ResponsePayload::RescanSourceAck {
                source_id,
                success: true,
            },
            ClientRequest::GetConfig => ResponsePayload::ConfigResult {
                config_toml: format!(
                    "content_index_enabled = {}\nproperty_index_enabled = {}\n",
                    self.content_enabled, self.property_enabled
                ),
                revision: self.config_revision,
            },
            ClientRequest::SetConfig {
                config_toml,
                expected_revision,
            } => {
                let content_enabled = config_switch(&config_toml, "content_index_enabled");
                let property_enabled = config_switch(&config_toml, "property_index_enabled");
                if expected_revision != self.config_revision {
                    return ResponsePayload::Error {
                        code: ERROR_CODE_CONFIG_REVISION_CONFLICT,
                        message: config_revision_conflict_message(
                            expected_revision,
                            self.config_revision,
                        ),
                    };
                }
                if content_enabled != self.content_enabled
                    || property_enabled != self.property_enabled
                {
                    self.content_enabled = content_enabled;
                    self.property_enabled = property_enabled;
                    self.config_revision += 1;
                }
                ResponsePayload::SetConfigAck {
                    success: true,
                    message: "Service configuration applied".to_owned(),
                }
            }
            ClientRequest::ReloadConfig => ResponsePayload::ReloadConfigAck {
                success: true,
                message: "reloaded".to_owned(),
            },
            ClientRequest::GetContentIndexStatus => ResponsePayload::ContentIndexStatus {
                status: ContentIndexStatus {
                    state: if self.content_enabled {
                        ContentIndexState::Ready
                    } else {
                        ContentIndexState::Disabled
                    },
                    ..ContentIndexStatus::default()
                },
            },
            ClientRequest::CancelContentIndex => {
                ResponsePayload::CancelContentIndexAck { success: true }
            }
            ClientRequest::ClearContentIndex => {
                self.content_enabled = false;
                ResponsePayload::ClearContentIndexAck { success: true }
            }
            ClientRequest::GetPropertyIndexStatus => ResponsePayload::PropertyIndexStatus {
                status: property_index_status(self.property_enabled),
            },
            ClientRequest::SetPropertyIndexEnabled { enabled } => {
                self.property_enabled = enabled;
                ResponsePayload::PropertyIndexStatus {
                    status: property_index_status(enabled),
                }
            }
            ClientRequest::GetIndexJournal { after_seq, limit } => {
                let entries: Vec<IndexJournalEntry> = self
                    .journal
                    .iter()
                    .filter(|entry| entry.seq > after_seq)
                    .take(limit)
                    .cloned()
                    .collect();
                ResponsePayload::IndexJournalResult {
                    status: journal_status(self.journal_enabled, &self.journal),
                    entries,
                }
            }
            ClientRequest::SetIndexJournalEnabled { enabled } => {
                self.journal_enabled = enabled;
                ResponsePayload::IndexJournalStatus {
                    status: journal_status(enabled, &self.journal),
                }
            }
            ClientRequest::WaitForIndexChange { .. } => ResponsePayload::IndexRevision {
                cursor: IndexCursor {
                    epoch: 1,
                    revision: 1,
                },
            },
        }
    }
}

pub(super) struct SyntheticPipe {
    name: String,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl SyntheticPipe {
    pub(super) fn start() -> Result<Self, String> {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let name = format!(
            r"\\.\pipe\cairn-desktop-test-{}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed),
            stamp & 0xffff
        );
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(SyntheticState::new()));
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), String>>(1);

        let thread_name = name.clone();
        let thread_stop = Arc::clone(&stop);
        let join = thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = ready_tx.send(Err(format!("create desktop test runtime: {error}")));
                    return;
                }
            };
            runtime.block_on(async move {
                let mut first = true;
                loop {
                    if thread_stop.load(Ordering::Acquire) {
                        break;
                    }
                    let server = match ServerOptions::new()
                        .first_pipe_instance(first)
                        .create(&thread_name)
                    {
                        Ok(server) => server,
                        Err(error) => {
                            if first {
                                let _ = ready_tx.send(Err(format!(
                                    "create desktop test pipe {thread_name}: {error}"
                                )));
                            }
                            break;
                        }
                    };
                    if first {
                        first = false;
                        let _ = ready_tx.send(Ok(()));
                    }
                    let connected = tokio::select! {
                        res = server.connect() => res.is_ok(),
                        _ = async {
                            while !thread_stop.load(Ordering::Acquire) {
                                tokio::time::sleep(Duration::from_millis(20)).await;
                            }
                        } => false,
                    };
                    if !connected || thread_stop.load(Ordering::Acquire) {
                        break;
                    }
                    let conn_state = Arc::clone(&state);
                    let conn_stop = Arc::clone(&thread_stop);
                    tokio::spawn(async move {
                        let mut stream = FramedPipeStream::new(server);
                        let mut buf = [0u8; 8192];
                        loop {
                            if conn_stop.load(Ordering::Acquire) {
                                break;
                            }
                            let request = loop {
                                match stream.try_decode::<ClientRequest>() {
                                    Ok(Some(req)) => break Some(req),
                                    Ok(None) => {}
                                    Err(_) => break None,
                                }
                                match stream.read_more(&mut buf).await {
                                    Ok(0) | Err(_) => break None,
                                    Ok(_) => {}
                                }
                            };
                            let Some(request) = request else {
                                break;
                            };
                            let (volumes, payload) = match request {
                                ClientRequest::WaitForIndexChange { since, timeout_ms }
                                    if since != IndexCursor::ZERO =>
                                {
                                    let wait =
                                        Duration::from_millis(u64::from(timeout_ms.min(5_000)));
                                    let elapsed = tokio::time::Instant::now() + wait;
                                    while !conn_stop.load(Ordering::Acquire)
                                        && tokio::time::Instant::now() < elapsed
                                    {
                                        tokio::time::sleep(Duration::from_millis(25)).await;
                                    }
                                    let Ok(guard) = conn_state.lock() else {
                                        break;
                                    };
                                    (
                                        guard.volumes(),
                                        ResponsePayload::IndexRevision {
                                            cursor: IndexCursor {
                                                epoch: 1,
                                                revision: 1,
                                            },
                                        },
                                    )
                                }
                                other => {
                                    let Ok(mut guard) = conn_state.lock() else {
                                        break;
                                    };
                                    let payload = guard.handle(other);
                                    (guard.volumes(), payload)
                                }
                            };
                            let envelope = Envelope { volumes, payload };
                            if stream.stage_frame(PROTOCOL_VERSION, &envelope).is_err()
                                || stream.write_staged_frame().await.is_err()
                            {
                                break;
                            }
                        }
                    });
                }
            });
        });

        let ready = match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(error),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                Err(format!("timed out starting desktop test pipe {name}"))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(format!("desktop test pipe {name} stopped before ready"))
            }
        };
        if let Err(error) = ready {
            stop.store(true, Ordering::Release);
            let _ = join.join();
            return Err(error);
        }
        Ok(Self {
            name,
            stop,
            join: Some(join),
        })
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for SyntheticPipe {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cairn_core::property_store::{PropertyKind, RecordPropertyData};
    use cairn_core::query::QueryDegradedReason;
    use cairn_core::sort::{SortColumn, SortDirection, SortKey};
    use cairn_core::syntax::QueryDefaults;
    use std::collections::HashSet;

    fn config_revision(state: &mut SyntheticState) -> u64 {
        let ResponsePayload::ConfigResult { revision, .. } = state.handle(ClientRequest::GetConfig)
        else {
            panic!("expected config result");
        };
        revision
    }

    fn query_response(
        state: &mut SyntheticState,
        raw_query: &str,
        defaults: QueryDefaults,
        sort_spec: SortSpec,
        source_scope: Option<SourceId>,
    ) -> ResponsePayload {
        state.handle(ClientRequest::Query {
            query_id: 1,
            raw_query: raw_query.to_owned(),
            defaults,
            sort_spec,
            first_page_limit: 1_000,
            source_scope,
        })
    }

    fn query_page(
        state: &mut SyntheticState,
        raw_query: &str,
        defaults: QueryDefaults,
        sort_spec: SortSpec,
        source_scope: Option<SourceId>,
    ) -> (Vec<FileRowData>, SortSpec, Option<QueryDegradedReason>) {
        match query_response(state, raw_query, defaults, sort_spec, source_scope) {
            ResponsePayload::QueryResult {
                first_page,
                applied_sort,
                degraded,
                ..
            } => (first_page, applied_sort, degraded),
            _ => panic!("expected query result"),
        }
    }

    fn row(
        name: &str,
        path: &str,
        size: u64,
        modified_ts: i64,
        properties: Option<RecordPropertyData>,
    ) -> FileRowData {
        FileRowData {
            frn: 1,
            name: name.to_owned(),
            path: path.to_owned(),
            size,
            modified_ts,
            created_ts: modified_ts,
            properties,
            source_id: SourceId(0),
            ..FileRowData::default()
        }
    }

    #[test]
    fn projections_expose_only_real_rows_and_hide_structural_directories() {
        let mut state = SyntheticState::new();
        let (all, _, _) = query_page(
            &mut state,
            "",
            QueryDefaults::default(),
            SortSpec::default(),
            None,
        );
        assert_eq!(all.len(), 260);
        assert!(
            all.iter()
                .all(|row| row.name != "Workspace" && row.name != "docs" && row.name != "fixtures")
        );

        let (volume, _, _) = query_page(
            &mut state,
            "",
            QueryDefaults::default(),
            SortSpec::default(),
            Some(SourceId(0)),
        );
        assert_eq!(volume.len(), 132);
        let (folder, _, _) = query_page(
            &mut state,
            "",
            QueryDefaults::default(),
            SortSpec::default(),
            Some(SourceId(10_000)),
        );
        assert_eq!(folder.len(), 128);
    }

    #[test]
    fn queries_use_canonical_filters_and_content_requests_return_empty_metadata() {
        let mut state = SyntheticState::new();
        let (rows, _, _) = query_page(
            &mut state,
            "ext:txt item-00",
            QueryDefaults::default(),
            SortSpec::default(),
            None,
        );
        assert_eq!(rows.len(), 10);
        assert!(rows.iter().all(|row| row.name.starts_with("item-00")));

        let path_defaults = QueryDefaults {
            match_path: true,
            ..QueryDefaults::default()
        };
        let (rows, _, _) = query_page(
            &mut state,
            "fixtures",
            path_defaults,
            SortSpec::default(),
            None,
        );
        assert_eq!(rows.len(), 128);

        state.content_enabled = true;
        let (rows, applied_sort, degraded) = query_page(
            &mut state,
            "content:needle",
            QueryDefaults::default(),
            SortSpec::single(SortColumn::Length, SortDirection::Descending),
            Some(SourceId(0)),
        );
        assert!(rows.is_empty());
        assert_eq!(
            applied_sort,
            SortSpec::single(SortColumn::Length, SortDirection::Descending)
        );
        assert_eq!(
            degraded,
            Some(QueryDegradedReason::PropertyIndexDisabled {
                requested: vec![PropertyKind::Length],
            })
        );
    }

    #[test]
    fn sorting_and_property_filters_follow_canonical_semantics() {
        let mut state = SyntheticState::new();
        state.sources.truncate(1);
        state.property_enabled = true;
        let mut a = row("a.txt", r"C:\Data\", 2, 200, None);
        a.frn = 1;
        let mut b = row(
            "b.txt",
            r"C:\Data\",
            2,
            200,
            Some(RecordPropertyData {
                length_ms: Some(500),
                dimensions: Some((640, 480)),
                ..RecordPropertyData::default()
            }),
        );
        b.frn = 2;
        let mut c = row(
            "c.txt",
            r"C:\Other\",
            1,
            100,
            Some(RecordPropertyData {
                length_ms: Some(50),
                ..RecordPropertyData::default()
            }),
        );
        c.frn = 3;
        state.rows = vec![b, a, c];

        let (rows, _, degraded) = query_page(
            &mut state,
            "",
            QueryDefaults::default(),
            SortSpec::single(SortColumn::Size, SortDirection::Ascending),
            None,
        );
        assert_eq!(
            rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
            vec!["c.txt", "a.txt", "b.txt"]
        );
        assert!(degraded.is_none());

        let (rows, _, _) = query_page(
            &mut state,
            "",
            QueryDefaults::default(),
            SortSpec::single(SortColumn::Length, SortDirection::Ascending),
            None,
        );
        assert_eq!(
            rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
            vec!["c.txt", "b.txt", "a.txt"]
        );

        let (rows, _, _) = query_page(
            &mut state,
            "",
            QueryDefaults::default(),
            SortSpec::single(SortColumn::Length, SortDirection::Descending),
            None,
        );
        assert_eq!(
            rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
            vec!["b.txt", "c.txt", "a.txt"]
        );

        let (rows, _, _) = query_page(
            &mut state,
            "dimensions:640x480",
            QueryDefaults::default(),
            SortSpec::default(),
            None,
        );
        assert_eq!(
            rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
            vec!["b.txt"]
        );

        state.property_enabled = false;
        let (rows, _, degraded) = query_page(
            &mut state,
            "dimensions:640x480",
            QueryDefaults::default(),
            SortSpec::default(),
            None,
        );
        assert!(rows.is_empty());
        assert_eq!(
            degraded,
            Some(QueryDegradedReason::PropertyIndexDisabled {
                requested: vec![PropertyKind::Dimensions],
            })
        );
    }

    #[test]
    fn cross_source_merging_uses_canonical_comparators_and_tiebreaks() {
        let mut state = SyntheticState::new();
        state.rows = vec![
            FileRowData {
                source_id: SourceId(0),
                ..row("same.txt", r"C:\", 100, 10, None)
            },
            FileRowData {
                source_id: SourceId(10_000),
                ..row("same.txt", r"C:\", 100, 10, None)
            },
        ];
        let (rows, _, _) = query_page(
            &mut state,
            "",
            QueryDefaults::default(),
            SortSpec::single(SortColumn::Size, SortDirection::Ascending),
            None,
        );
        assert_eq!(
            rows.iter().map(|row| row.source_id).collect::<Vec<_>>(),
            vec![SourceId(0), SourceId(10_000)]
        );

        state.rows = vec![
            row("big.txt", r"C:\", 100, 10, None),
            FileRowData {
                source_id: SourceId(10_000),
                ..row("small.txt", r"C:\", 1, 10, None)
            },
        ];
        let (rows, _, _) = query_page(
            &mut state,
            "",
            QueryDefaults::default(),
            SortSpec::single(SortColumn::Size, SortDirection::Ascending),
            None,
        );
        assert_eq!(
            rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
            vec!["small.txt", "big.txt"]
        );
    }

    #[test]
    fn query_validation_matches_service_limits() {
        let mut state = SyntheticState::new();
        let defaults = QueryDefaults::default();
        let sort = SortSpec::default();

        match query_response(
            &mut state,
            "",
            defaults,
            sort.clone(),
            Some(SourceId(9_999)),
        ) {
            ResponsePayload::Error { code, message } => {
                assert_eq!(code, ERROR_CODE_INVALID_REQUEST);
                assert_eq!(
                    message,
                    "query source_scope 9999 is not an active indexed source"
                );
            }
            _ => panic!("expected invalid source error"),
        }

        let repeated_content = std::iter::repeat_n("content:same", MAX_CONTENT_TERMS + 1)
            .collect::<Vec<_>>()
            .join(" ");
        match query_response(&mut state, &repeated_content, defaults, sort.clone(), None) {
            ResponsePayload::Error { code, message } => {
                assert_eq!(code, ERROR_CODE_QUERY_TOO_COMPLEX);
                assert_eq!(
                    message,
                    format!(
                        "query carries {} content terms; the limit is {MAX_CONTENT_TERMS}",
                        MAX_CONTENT_TERMS + 1
                    )
                );
            }
            _ => panic!("expected content term limit error"),
        }

        let child_filters = (0..=MAX_CHILD_FILTERS)
            .map(|index| format!("child:t{index}"))
            .collect::<Vec<_>>()
            .join(" ");
        match query_response(&mut state, &child_filters, defaults, sort, None) {
            ResponsePayload::Error { code, message } => {
                assert_eq!(code, ERROR_CODE_QUERY_TOO_COMPLEX);
                assert_eq!(
                    message,
                    format!(
                        "query carries {} child filters; the limit is {MAX_CHILD_FILTERS}",
                        MAX_CHILD_FILTERS + 1
                    )
                );
            }
            _ => panic!("expected child filter limit error"),
        }

        let mut long_sort = SortSpec {
            keys: (0..MAX_SORT_KEYS + 2)
                .map(|_| SortKey::new(SortColumn::Name, SortDirection::Ascending))
                .collect(),
        };
        let (_, applied_sort, _) = query_page(&mut state, "", defaults, long_sort.clone(), None);
        assert_eq!(applied_sort.keys.len(), MAX_SORT_KEYS);
        long_sort.keys.truncate(MAX_SORT_KEYS);
        assert_eq!(applied_sort, long_sort);
    }

    #[test]
    fn folder_source_ids_stay_unique_across_additions_and_removals() {
        let mut state = SyntheticState::new();
        let initial = state.sources.len();
        let beta = match state.handle(ClientRequest::AddFolderSource {
            path: r"C:\Projects\Beta".to_owned(),
        }) {
            ResponsePayload::SourcesResult { sources } => {
                assert_eq!(sources.len(), initial + 1);
                sources.last().expect("beta source").source_id
            }
            _ => panic!("expected beta folder source"),
        };
        match state.handle(ClientRequest::RemoveFolderSource {
            path: r"C:\Projects\Alpha".to_owned(),
        }) {
            ResponsePayload::SourcesResult { sources } => {
                assert_eq!(sources.len(), initial);
                assert!(
                    !sources
                        .iter()
                        .any(|source| source.root_path == r"C:\Projects\Alpha")
                );
                assert!(
                    sources
                        .iter()
                        .any(|source| matches!(source.kind, SourceKind::NtfsVolume))
                );
            }
            _ => panic!("expected alpha folder source removal"),
        }
        let gamma = match state.handle(ClientRequest::AddFolderSource {
            path: r"C:\Projects\Gamma".to_owned(),
        }) {
            ResponsePayload::SourcesResult { sources } => {
                assert_eq!(sources.len(), initial + 1);
                sources.last().expect("gamma source").source_id
            }
            _ => panic!("expected gamma folder source"),
        };
        assert_ne!(beta, gamma);
        let ids = state
            .sources
            .iter()
            .map(|source| source.source_id)
            .collect::<HashSet<_>>();
        assert_eq!(ids.len(), state.sources.len());
    }

    #[test]
    fn config_updates_enforce_revision_conflict_and_advance_only_on_change() {
        let mut state = SyntheticState::new();
        let revision = config_revision(&mut state);
        match state.handle(ClientRequest::SetConfig {
            config_toml: "content_index_enabled = true\n".to_owned(),
            expected_revision: revision + 1,
        }) {
            ResponsePayload::Error { code, message } => {
                assert_eq!(code, ERROR_CODE_CONFIG_REVISION_CONFLICT);
                assert_eq!(
                    message,
                    format!(
                        "service configuration changed since it was read (expected revision {}, current revision {revision}); re-read the configuration and resubmit",
                        revision + 1
                    )
                );
            }
            _ => panic!("expected config revision conflict"),
        }
        assert!(!state.content_enabled);
        match state.handle(ClientRequest::SetConfig {
            config_toml: "content_index_enabled = true\n".to_owned(),
            expected_revision: revision,
        }) {
            ResponsePayload::SetConfigAck {
                success: true,
                message,
            } => assert_eq!(message, "Service configuration applied"),
            _ => panic!("expected config acknowledgement"),
        }
        assert!(state.content_enabled);
        assert_eq!(config_revision(&mut state), revision + 1);
        match state.handle(ClientRequest::SetConfig {
            config_toml: "content_index_enabled = true\n".to_owned(),
            expected_revision: revision + 1,
        }) {
            ResponsePayload::SetConfigAck { success: true, .. } => {}
            _ => panic!("expected unchanged config acknowledgement"),
        }
        assert_eq!(config_revision(&mut state), revision + 1);
    }

    #[test]
    fn folder_source_management_rejects_volume_removal_and_identifier_exhaustion() {
        let mut state = SyntheticState::new();
        let initial = state.sources.len();
        match state.handle(ClientRequest::RemoveFolderSource {
            path: r"C:\".to_owned(),
        }) {
            ResponsePayload::Error { code, message } => {
                assert_eq!(code, ERROR_CODE_INVALID_REQUEST);
                assert_eq!(message, r"folder source is not configured: C:\");
            }
            _ => panic!("expected missing folder source error"),
        }
        assert_eq!(state.sources.len(), initial);
        assert!(
            state
                .sources
                .iter()
                .any(|source| matches!(source.kind, SourceKind::NtfsVolume))
        );

        state.next_folder_source_id = Some(u32::MAX);
        let last = state.handle(ClientRequest::AddFolderSource {
            path: r"C:\Projects\Last".to_owned(),
        });
        match last {
            ResponsePayload::SourcesResult { sources } => {
                assert_eq!(
                    sources.last().expect("last source").source_id,
                    SourceId(u32::MAX)
                );
            }
            _ => panic!("expected last folder source result"),
        }
        match state.handle(ClientRequest::AddFolderSource {
            path: r"C:\Projects\Overflow".to_owned(),
        }) {
            ResponsePayload::Error { code, message } => {
                assert_eq!(code, ERROR_CODE_INVALID_REQUEST);
                assert_eq!(message, "folder source identifier space exhausted");
            }
            _ => panic!("expected folder source exhaustion error"),
        }
        assert_eq!(state.sources.len(), initial + 1);
    }
}

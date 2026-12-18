// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use cairn_client::{ServiceSession, client::ClientError};
use cairn_desktop::index_settings::{self, SettingsError};
use cairn_desktop::index_watch::{WatchUpdate, watch_index};
use cairn_desktop::volume_alerts::{DegradedVolumeAlertKind, VolumeAlertMonitor};
use cairn_protocol::message::{Envelope, IndexCursor, ResponsePayload, SourceId};
use cairn_protocol::status::{IndexJournalStatus, VolumeState};
use nsh_core::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

pub(crate) fn version(cursor: IndexCursor) -> String {
    format!("{}:{}", cursor.epoch, cursor.revision)
}

/// Owns a dedicated long poll while the search window displays indexed results.
#[class]
pub struct IndexWatch(tokio::task::AbortHandle);

#[class]
impl IndexWatch {}

impl Drop for IndexWatch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone, Copy, PropEnum)]
pub enum VolumeIssue {
    Offline,
    Snapshot,
    Rebuilding,
}

fn subscribe(
    alerts: Rc<RefCell<VolumeAlertMonitor>>,
    alert: Callback<(String, VolumeIssue)>,
    changed: Callback<(String, bool)>,
    disconnected: Callback<String>,
) -> IndexWatch {
    let (tx, mut rx) = tokio::sync::watch::channel(None);
    let task = background(watch_index(crate::default_service_session(), tx));
    spawn(async move {
        let mut last = None;
        while rx.changed().await.is_ok() {
            let event = rx.borrow_and_update().clone();
            match event.as_deref() {
                Some(WatchUpdate::Revision {
                    cursor,
                    baseline,
                    volumes,
                }) => {
                    let mut monitor = alerts.borrow_mut();
                    monitor.observe(volumes, Instant::now());
                    while let Some(notice) = monitor.pop_next() {
                        let issue = match notice.kind {
                            DegradedVolumeAlertKind::Offline => VolumeIssue::Offline,
                            DegradedVolumeAlertKind::SnapshotMode => VolumeIssue::Snapshot,
                            DegradedVolumeAlertKind::RebuildingStalled => VolumeIssue::Rebuilding,
                        };
                        alert.post((format!("{}:", notice.drive), issue));
                    }
                    let loading = volumes.iter().any(|v| {
                        matches!(
                            v.status,
                            VolumeState::CatchingUp(_) | VolumeState::Rebuilding
                        )
                    });
                    if *baseline || last != Some((*cursor, loading)) {
                        last = Some((*cursor, loading));
                        changed.post((version(*cursor), loading));
                    }
                }
                Some(WatchUpdate::Error(error)) => {
                    disconnected.post(error.to_string());
                    return;
                }
                None => continue,
            }
        }
    });
    IndexWatch(task.abort_handle())
}

#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct Source {
    pub id: u32,
    pub kind: String,
    pub root: String,
    pub state: String,
    pub progress: Option<u32>,
    pub count: String,
    pub watching: bool,
}

fn sources(reply: Result<Envelope<ResponsePayload>, ClientError>) -> Result<Vec<Source>, String> {
    let ResponsePayload::SourcesResult { sources } =
        reply.map_err(|error| error.to_string())?.payload
    else {
        return Err("Unexpected sources response".to_owned());
    };
    Ok(sources
        .into_iter()
        .map(|source| Source {
            id: source.source_id.0,
            kind: source.kind.key().to_owned(),
            root: source.root_path,
            state: source.status.state_key().to_owned(),
            progress: source.status.progress_percent().map(u32::from),
            count: source.indexed_count.to_string(),
            watching: source.live_watch_enabled,
        })
        .collect())
}

#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct JournalStatus {
    pub enabled: bool,
    pub count: String,
    pub size: String,
    pub newest: String,
}

impl From<IndexJournalStatus> for JournalStatus {
    fn from(status: IndexJournalStatus) -> Self {
        Self {
            enabled: status.enabled,
            count: cairn_core::format_count(status.entry_count),
            size: cairn_core::format_size_bytes(status.resident_bytes as u64),
            newest: status.newest_seq.to_string(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct JournalEntry {
    pub seq: String,
    pub timestamp: String,
    pub kind: String,
    pub path: String,
    pub old_path: Option<String>,
    pub source: u32,
}

#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct JournalPage {
    pub status: JournalStatus,
    pub entries: Vec<JournalEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct IndexSettings {
    pub content: bool,
    pub property: bool,
}

#[derive(Clone, Copy, PropEnum)]
pub enum IndexChange {
    EnableContent,
    DisableContent,
    EnableProperty,
    DisableProperty,
    ClearContent,
}

#[derive(Clone, Copy, PropEnum)]
pub enum IndexOutcome {
    Applied,
    Conflict,
    Unauthorized,
    Unreachable,
    Failed,
}

async fn apply_settings(
    service: &ServiceSession,
    change: IndexChange,
) -> Result<(), SettingsError> {
    match change {
        IndexChange::EnableContent | IndexChange::DisableContent => {
            index_settings::set_content(service, matches!(change, IndexChange::EnableContent)).await
        }
        IndexChange::EnableProperty | IndexChange::DisableProperty => {
            service
                .set_property_index_enabled(matches!(change, IndexChange::EnableProperty))
                .await?;
            Ok(())
        }
        IndexChange::ClearContent => index_settings::clear_content(service).await,
    }
}

/// Index settings, sources and the bounded index journal.
#[class]
pub struct IndexClient {
    service: ServiceSession,
    alerts: Rc<RefCell<VolumeAlertMonitor>>,
}

impl Default for IndexClient {
    fn default() -> Self {
        Self {
            service: crate::default_service_session(),
            alerts: Rc::new(RefCell::new(VolumeAlertMonitor::default())),
        }
    }
}

#[class]
impl IndexClient {
    /// Opens a management session when the first command is sent.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reports committed index revisions and changes in drive health.
    pub async fn watch(
        this: Instance<Self>,
        #[args(version, loading)] changed: Callback<(String, bool)>,
        #[args(drive, issue)] alert: Callback<(String, VolumeIssue)>,
        #[args(reason)] disconnected: Callback<String>,
    ) -> IndexWatch {
        let alerts = this.with(|client| client.alerts.clone());
        subscribe(alerts, alert, changed, disconnected)
    }

    /// Releases the source and journal connections when their window hides.
    pub fn release(&mut self) {
        self.service = crate::default_service_session();
    }

    /// Reads both switches from a single service configuration revision.
    pub async fn settings(this: Instance<Self>) -> Result<IndexSettings, String> {
        let service = this.with(|client| client.service.clone());
        let settings = index_settings::read(&service)
            .await
            .map_err(|error| error.to_string())?;
        Ok(IndexSettings {
            content: settings.content_index_enabled,
            property: settings.property_index_enabled,
        })
    }

    /// Applies one explicit change and reports the service's acknowledgement.
    pub async fn change_settings(this: Instance<Self>, change: IndexChange) -> IndexOutcome {
        let service = this.with(|client| client.service.clone());
        match apply_settings(&service, change).await {
            Ok(()) => IndexOutcome::Applied,
            Err(SettingsError::Client(ClientError::ConfigRevisionConflict { .. })) => {
                IndexOutcome::Conflict
            }
            Err(SettingsError::Client(ClientError::Unauthorized { .. })) => {
                IndexOutcome::Unauthorized
            }
            Err(SettingsError::Client(
                ClientError::ConnectFailed(_)
                | ClientError::Timeout
                | ClientError::ConnectionClosed
                | ClientError::ConnectionPoisoned,
            )) => IndexOutcome::Unreachable,
            Err(_) => IndexOutcome::Failed,
        }
    }

    /// Lists all searchable sources, including NTFS volumes.
    pub async fn sources(this: Instance<Self>) -> Result<Vec<Source>, String> {
        let service = this.with(|client| client.service.clone());
        sources(service.get_sources().await)
    }

    /// Adds a folder and returns the service's resulting source list.
    pub async fn add_folder(this: Instance<Self>, path: String) -> Result<Vec<Source>, String> {
        let service = this.with(|client| client.service.clone());
        sources(service.add_folder_source(&path).await)
    }

    /// Removes a folder from the index and returns the resulting source list.
    pub async fn remove_folder(this: Instance<Self>, path: String) -> Result<Vec<Source>, String> {
        let service = this.with(|client| client.service.clone());
        sources(service.remove_folder_source(&path).await)
    }

    /// Requests a scan for one source.
    pub async fn rescan(this: Instance<Self>, id: u32) -> Result<bool, String> {
        let service = this.with(|client| client.service.clone());
        match service
            .rescan_source(SourceId(id))
            .await
            .map_err(|error| error.to_string())?
            .payload
        {
            ResponsePayload::RescanSourceAck { success, .. } => Ok(success),
            _ => Err("Unexpected rescan response".into()),
        }
    }

    /// Reads the most recent 200 entries, using the last observed cursor to avoid a second request.
    pub async fn journal(
        this: Instance<Self>,
        newest: Option<String>,
    ) -> Result<JournalPage, String> {
        const LIMIT: usize = 200;
        let service = this.with(|client| client.service.clone());
        let cursor = newest
            .map(|value| value.parse::<u64>())
            .transpose()
            .map_err(|error| error.to_string())?
            .unwrap_or(0);
        let after = cursor.saturating_sub(LIMIT as u64);
        let fetch = |after| service.get_index_journal(after, LIMIT);
        let mut payload = fetch(after)
            .await
            .map_err(|error| error.to_string())?
            .payload;
        if let ResponsePayload::IndexJournalResult { status, .. } = &payload {
            let latest = status.newest_seq.saturating_sub(LIMIT as u64);
            if latest > after {
                payload = fetch(latest)
                    .await
                    .map_err(|error| error.to_string())?
                    .payload;
            }
        }
        let ResponsePayload::IndexJournalResult { status, entries } = payload else {
            return Err("Unexpected index journal response".into());
        };
        Ok(JournalPage {
            status: status.into(),
            entries: entries
                .into_iter()
                .map(|entry| JournalEntry {
                    seq: entry.seq.to_string(),
                    timestamp: super::display_time(entry.timestamp_ts),
                    kind: entry.kind.key().to_owned(),
                    path: entry.path,
                    old_path: entry.old_path,
                    source: entry.source_id.0,
                })
                .collect(),
        })
    }

    /// Sets journal recording and returns the service's acknowledged status.
    pub async fn set_journal_enabled(
        this: Instance<Self>,
        enabled: bool,
    ) -> Result<JournalStatus, String> {
        let service = this.with(|client| client.service.clone());
        match service
            .set_index_journal_enabled(enabled)
            .await
            .map_err(|error| error.to_string())?
            .payload
        {
            ResponsePayload::IndexJournalStatus { status } => Ok(status.into()),
            _ => Err("Unexpected journal status response".into()),
        }
    }
}

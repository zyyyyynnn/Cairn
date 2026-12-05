// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Deduplicated toast notification queueing for degraded volume states.

use crate::app::CairnApp;
use cairn_protocol::status::{VolumeState, VolumeStatusSummary};
use fluent_bundle::FluentArgs;
use gpui_kit::gpui::Context;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

pub(crate) const REBUILD_ALERT_GRACE: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DegradedVolumeAlertKind {
    Offline,
    SnapshotMode,
    RebuildingStalled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DegradedVolumeNotice {
    pub drive: char,
    pub kind: DegradedVolumeAlertKind,
}

#[derive(Default)]
pub(crate) struct VolumeAlertMonitor {
    rebuilding_since: HashMap<char, Instant>,
    announced: HashMap<char, DegradedVolumeAlertKind>,
    pending: VecDeque<DegradedVolumeNotice>,
}

impl VolumeAlertMonitor {
    pub(crate) fn observe(&mut self, volumes: &[VolumeStatusSummary], now: Instant) {
        let mut active_drives = HashSet::with_capacity(volumes.len());

        for vol in volumes {
            let drive = vol.drive_letter.to_ascii_uppercase();
            active_drives.insert(drive);
            match vol.status {
                VolumeState::Synced | VolumeState::CatchingUp(_) => {
                    self.rebuilding_since.remove(&drive);
                    self.announced.remove(&drive);
                    self.pending.retain(|notice| notice.drive != drive);
                }
                VolumeState::Offline => {
                    self.rebuilding_since.remove(&drive);
                    self.enqueue_once(drive, DegradedVolumeAlertKind::Offline);
                }
                VolumeState::SnapshotMode => {
                    self.rebuilding_since.remove(&drive);
                    self.enqueue_once(drive, DegradedVolumeAlertKind::SnapshotMode);
                }
                VolumeState::Rebuilding => {
                    let started = *self.rebuilding_since.entry(drive).or_insert(now);
                    if now.saturating_duration_since(started) >= REBUILD_ALERT_GRACE {
                        self.enqueue_once(drive, DegradedVolumeAlertKind::RebuildingStalled);
                    }
                }
            }
        }

        self.rebuilding_since
            .retain(|drive, _| active_drives.contains(drive));
        self.announced
            .retain(|drive, _| active_drives.contains(drive));
        self.pending
            .retain(|notice| active_drives.contains(&notice.drive));
    }

    pub(crate) fn pop_next(&mut self) -> Option<DegradedVolumeNotice> {
        self.pending.pop_front()
    }

    fn enqueue_once(&mut self, drive: char, kind: DegradedVolumeAlertKind) {
        if self.announced.get(&drive).copied() != Some(kind) {
            self.announced.insert(drive, kind);
            self.pending.retain(|notice| notice.drive != drive);
            self.pending.push_back(DegradedVolumeNotice { drive, kind });
        }
    }
}

impl CairnApp {
    pub(crate) fn apply_volume_statuses(
        &mut self,
        volumes: Vec<VolumeStatusSummary>,
        cx: &mut Context<'_, Self>,
    ) {
        self.service.status.update_volumes(volumes);
        self.volume_alerts
            .observe(&self.service.status.volumes, Instant::now());
        if self.toast.is_hidden() {
            self.flush_next_volume_alert(cx);
        }
    }

    pub(crate) fn flush_next_volume_alert(&mut self, cx: &mut Context<'_, Self>) {
        if !self.toast.is_hidden() {
            return;
        }
        let Some(notice) = self.volume_alerts.pop_next() else {
            return;
        };
        let mut args = FluentArgs::new();
        args.set("drive", format!("{}:", notice.drive));
        match notice.kind {
            DegradedVolumeAlertKind::Offline => {
                let title = self.i18n.get_text_with_args("volume_offline_title", &args);
                let body = self.i18n.get_text("volume_offline_body");
                self.show_error_toast(title, body, cx);
            }
            DegradedVolumeAlertKind::SnapshotMode => {
                let title = self.i18n.get_text_with_args("volume_snapshot_title", &args);
                let body = self.i18n.get_text("volume_snapshot_body");
                self.show_info_toast(title, body, cx);
            }
            DegradedVolumeAlertKind::RebuildingStalled => {
                let title = self
                    .i18n
                    .get_text_with_args("volume_rebuilding_title", &args);
                let body = self.i18n.get_text("volume_rebuilding_body");
                self.show_error_toast(title, body, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(drive_letter: char, status: VolumeState) -> VolumeStatusSummary {
        VolumeStatusSummary {
            drive_letter,
            volume_guid: format!("guid-{drive_letter}"),
            status,
            indexed_count: 1,
            usn_enabled: true,
        }
    }

    #[test]
    fn degraded_volume_monitor_suppresses_brief_rebuilds_and_deduplicates_alerts() {
        let mut monitor = VolumeAlertMonitor::default();
        let t0 = Instant::now();

        monitor.observe(&[volume('C', VolumeState::CatchingUp(25))], t0);
        assert_eq!(monitor.pop_next(), None);

        monitor.observe(&[volume('C', VolumeState::Rebuilding)], t0);
        assert_eq!(
            monitor.pop_next(),
            None,
            "normal brief startup rebuild must stay silent"
        );

        monitor.observe(
            &[volume('C', VolumeState::Rebuilding)],
            t0 + Duration::from_secs(10),
        );
        assert_eq!(monitor.pop_next(), None);

        monitor.observe(
            &[volume('C', VolumeState::Rebuilding)],
            t0 + REBUILD_ALERT_GRACE,
        );
        assert_eq!(
            monitor.pop_next(),
            Some(DegradedVolumeNotice {
                drive: 'C',
                kind: DegradedVolumeAlertKind::RebuildingStalled,
            })
        );

        monitor.observe(
            &[volume('C', VolumeState::Rebuilding)],
            t0 + Duration::from_secs(30),
        );
        assert_eq!(
            monitor.pop_next(),
            None,
            "stalled alert must fire once per occurrence"
        );

        monitor.observe(
            &[volume('C', VolumeState::Synced)],
            t0 + Duration::from_secs(31),
        );
        assert_eq!(monitor.pop_next(), None);

        monitor.observe(
            &[volume('C', VolumeState::Offline)],
            t0 + Duration::from_secs(32),
        );
        assert_eq!(
            monitor.pop_next(),
            Some(DegradedVolumeNotice {
                drive: 'C',
                kind: DegradedVolumeAlertKind::Offline,
            })
        );

        monitor.observe(
            &[volume('C', VolumeState::SnapshotMode)],
            t0 + Duration::from_secs(33),
        );
        assert_eq!(
            monitor.pop_next(),
            Some(DegradedVolumeNotice {
                drive: 'C',
                kind: DegradedVolumeAlertKind::SnapshotMode,
            })
        );
    }

    #[test]
    fn simultaneously_degraded_volumes_queue_without_dropping_and_prune_on_recovery() {
        let mut monitor = VolumeAlertMonitor::default();
        let t0 = Instant::now();

        monitor.observe(
            &[
                volume('C', VolumeState::Offline),
                volume('D', VolumeState::SnapshotMode),
                volume('E', VolumeState::Offline),
            ],
            t0,
        );

        assert_eq!(
            monitor.pop_next(),
            Some(DegradedVolumeNotice {
                drive: 'C',
                kind: DegradedVolumeAlertKind::Offline,
            })
        );

        monitor.observe(
            &[
                volume('C', VolumeState::Offline),
                volume('D', VolumeState::Synced),
                volume('E', VolumeState::Offline),
            ],
            t0 + Duration::from_secs(1),
        );

        assert_eq!(
            monitor.pop_next(),
            Some(DegradedVolumeNotice {
                drive: 'E',
                kind: DegradedVolumeAlertKind::Offline,
            })
        );
        assert_eq!(monitor.pop_next(), None);
    }
}

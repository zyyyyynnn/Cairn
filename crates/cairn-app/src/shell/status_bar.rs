// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Index status model: the volume states that decide when the index is still loading (UI-01,
//! IDX-07). The presented result set's count and bytes live with the results
//! ([`crate::app::ResultSummary`]); the status band composes both.

use cairn_protocol::status::{VolumeState, VolumeStatusSummary};

#[derive(Default)]
pub struct StatusBarModel {
    pub volumes: Vec<VolumeStatusSummary>,
}

impl StatusBarModel {
    pub fn update_volumes(&mut self, volumes: Vec<VolumeStatusSummary>) -> usize {
        self.volumes = volumes;
        self.total_indexed()
    }

    pub fn total_indexed(&self) -> usize {
        self.volumes.iter().fold(0usize, |acc, v| {
            acc.saturating_add(v.indexed_count as usize)
        })
    }

    pub fn is_any_loading(&self) -> bool {
        self.volumes.iter().any(|volume| {
            matches!(
                volume.status,
                VolumeState::CatchingUp(_) | VolumeState::Rebuilding
            )
        })
    }
}

pub(crate) fn format_count(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(status: VolumeState) -> VolumeStatusSummary {
        volume_with_count(status, 1)
    }

    fn volume_with_count(status: VolumeState, indexed_count: u64) -> VolumeStatusSummary {
        VolumeStatusSummary {
            drive_letter: 'C',
            volume_guid: "guid".to_string(),
            status,
            indexed_count,
            usn_enabled: true,
        }
    }

    #[test]
    fn million_scale_counts_are_grouped() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1000), "1,000");
        assert_eq!(format_count(1_437_236), "1,437,236");
    }

    #[test]
    fn only_building_or_catching_up_volumes_count_as_loading() {
        let mut model = StatusBarModel {
            volumes: vec![volume(VolumeState::Synced)],
        };
        assert!(
            !model.is_any_loading(),
            "a synced index is idle, not loading"
        );

        model.volumes.push(volume(VolumeState::CatchingUp(0)));
        assert!(model.is_any_loading());

        model.volumes = vec![volume(VolumeState::Offline)];
        assert!(
            !model.is_any_loading(),
            "offline is a failure state, not a loading one"
        );
    }

    #[test]
    fn update_volumes_sums_the_indexed_total_of_both_lists() {
        let mut model = StatusBarModel::default();
        let vol_c = VolumeStatusSummary {
            drive_letter: 'C',
            volume_guid: "guid-c".to_string(),
            status: VolumeState::Synced,
            indexed_count: 50_000,
            usn_enabled: true,
        };
        let vol_d = VolumeStatusSummary {
            drive_letter: 'D',
            volume_guid: "guid-d".to_string(),
            status: VolumeState::CatchingUp(10),
            indexed_count: 25_000,
            usn_enabled: true,
        };

        let total = model.update_volumes(vec![vol_c.clone(), vol_d.clone()]);
        assert_eq!(total, 75_000);
        assert!(model.is_any_loading());

        let mut vol_d_updated = vol_d;
        vol_d_updated.indexed_count = 26_000;
        let total_updated = model.update_volumes(vec![vol_c, vol_d_updated]);
        assert_eq!(total_updated, 76_000);
    }

    #[test]
    fn update_volumes_handles_empty_or_zero_counts() {
        let mut model = StatusBarModel::default();
        let total = model.update_volumes(Vec::new());
        assert_eq!(total, 0);
        assert!(!model.is_any_loading());

        let total = model.update_volumes(vec![volume_with_count(VolumeState::Synced, 0)]);
        assert_eq!(total, 0);
        assert!(!model.is_any_loading());
    }
}

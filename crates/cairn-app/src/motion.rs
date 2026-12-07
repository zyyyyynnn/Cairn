// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! App-owned motion timing and the shared dissolving-mask state.

use std::time::Duration;

pub use cairn_ui::motion::MASK_DISSOLVE_CLEANUP;

pub const TOAST_TIMEOUT: Duration = Duration::from_secs(4);

pub const RESIZE_QUIET: Duration = Duration::from_millis(150);
pub const RESIZE_MAX_WAIT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DissolveMask {
    epoch: Option<u64>,
}

impl DissolveMask {
    pub(crate) fn begin(&mut self, epoch: u64) {
        self.epoch = Some(epoch);
    }

    pub(crate) fn cancel(&mut self) {
        self.epoch = None;
    }

    pub(crate) fn epoch(&self) -> Option<u64> {
        self.epoch
    }

    pub(crate) fn is_dissolving(&self) -> bool {
        self.epoch.is_some()
    }

    pub(crate) fn clear(&mut self, epoch: u64) -> bool {
        if self.epoch == Some(epoch) {
            self.epoch = None;
            true
        } else {
            false
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TableRevealPhase {
    Initial,
    Waiting,
    Settled,
}

pub struct TableRevealState {
    phase: TableRevealPhase,
    epoch: u64,
    mask: DissolveMask,
}

impl TableRevealState {
    pub fn new() -> Self {
        Self {
            phase: TableRevealPhase::Initial,
            epoch: 0,
            mask: DissolveMask::default(),
        }
    }

    pub(crate) fn begin_session(&mut self) {
        self.phase = TableRevealPhase::Waiting;
        self.mask.cancel();
    }

    pub(crate) fn start_reveal(&mut self, reduce_motion: bool) -> Option<u64> {
        if self.phase != TableRevealPhase::Waiting || self.mask.is_dissolving() {
            return None;
        }
        self.epoch = self.epoch.wrapping_add(1);
        if reduce_motion {
            self.phase = TableRevealPhase::Settled;
            None
        } else {
            self.mask.begin(self.epoch);
            Some(self.epoch)
        }
    }

    pub(crate) fn finish_reveal(&mut self, epoch: u64) -> bool {
        if self.mask.clear(epoch) {
            self.phase = TableRevealPhase::Settled;
            true
        } else {
            false
        }
    }

    pub(crate) fn is_initial(&self) -> bool {
        self.phase == TableRevealPhase::Initial
    }

    pub(crate) fn is_waiting(&self) -> bool {
        self.phase == TableRevealPhase::Waiting && !self.mask.is_dissolving()
    }

    pub(crate) fn is_revealing(&self) -> bool {
        self.mask.is_dissolving()
    }

    #[cfg(test)]
    pub(crate) fn is_settled(&self) -> bool {
        self.phase == TableRevealPhase::Settled
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }
}

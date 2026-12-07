// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use crate::motion::{DissolveMask, RESIZE_MAX_WAIT, RESIZE_QUIET};
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub(crate) struct WindowResizeTracker {
    observed: Option<(f32, f32)>,
    active: Option<Active>,
    mask: DissolveMask,
    epoch: u64,
}

#[derive(Debug)]
struct Active {
    epoch: u64,
    started: Instant,
    last_change: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Observed {
    Unchanged,
    Started(u64),
    Continued,
}

impl WindowResizeTracker {
    pub(crate) fn observe(&mut self, size: (f32, f32), now: Instant) -> Observed {
        let changed = self.observed.is_some_and(|previous| {
            (previous.0 - size.0).abs() > 0.5 || (previous.1 - size.1).abs() > 0.5
        });
        self.observed = Some(size);
        if self.epoch == 0 {
            self.epoch = 1;
            return Observed::Unchanged;
        }
        if !changed {
            return Observed::Unchanged;
        }
        match &mut self.active {
            Some(active) => {
                active.last_change = now;
                Observed::Continued
            }
            None => {
                self.epoch += 1;
                self.active = Some(Active {
                    epoch: self.epoch,
                    started: now,
                    last_change: now,
                });
                self.mask.cancel();
                Observed::Started(self.epoch)
            }
        }
    }

    pub(crate) fn is_covered(&self) -> bool {
        self.active.is_some()
    }

    pub(crate) fn past_max_wait(&self, now: Instant) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| now.saturating_duration_since(active.started) >= RESIZE_MAX_WAIT)
    }

    pub(crate) fn settle_remaining(&self, now: Instant) -> Option<Duration> {
        let active = self.active.as_ref()?;
        let quiet_left =
            RESIZE_QUIET.saturating_sub(now.saturating_duration_since(active.last_change));
        let max_left =
            RESIZE_MAX_WAIT.saturating_sub(now.saturating_duration_since(active.started));
        Some(quiet_left.min(max_left))
    }

    pub(crate) fn is_quiet(&self, now: Instant) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| now.saturating_duration_since(active.last_change) >= RESIZE_QUIET)
    }

    pub(crate) fn active_epoch(&self) -> Option<u64> {
        self.active.as_ref().map(|active| active.epoch)
    }

    pub(crate) fn settle(&mut self, epoch: u64, reduce_motion: bool) -> bool {
        if self.active_epoch() != Some(epoch) {
            return false;
        }
        self.active = None;
        if !reduce_motion {
            self.mask.begin(epoch);
        }
        true
    }

    pub(crate) fn fading_epoch(&self) -> Option<u64> {
        self.mask.epoch()
    }

    pub(crate) fn clear_fade(&mut self, epoch: u64) -> bool {
        self.mask.clear(epoch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_first_size_the_window_reports_is_its_starting_geometry() {
        let start = Instant::now();
        let mut tracker = WindowResizeTracker::default();
        assert_eq!(tracker.observe((1280.0, 800.0), start), Observed::Unchanged);
        assert!(!tracker.is_covered());
    }

    #[test]
    fn a_changing_size_covers_and_a_stopped_size_settles() {
        let start = Instant::now();
        let mut tracker = WindowResizeTracker::default();
        tracker.observe((1280.0, 800.0), start);

        assert_eq!(
            tracker.observe((1200.0, 800.0), start),
            Observed::Started(2)
        );
        assert!(tracker.is_covered());
        assert_eq!(
            tracker.observe((1100.0, 800.0), start + Duration::from_millis(100)),
            Observed::Continued
        );
        assert!(!tracker.is_quiet(start + Duration::from_millis(200)));

        let epoch = tracker.active_epoch().expect("resize still running");
        assert!(!tracker.settle(epoch + 1, false));
        assert!(
            tracker.is_covered(),
            "a stale settle must not drop the cover"
        );
        assert!(tracker.settle(epoch, false));
        assert!(!tracker.is_covered());
        assert_eq!(tracker.fading_epoch(), Some(epoch));
        assert!(tracker.clear_fade(epoch));
        assert_eq!(tracker.fading_epoch(), None);
    }

    #[test]
    fn a_quiet_drag_settles_only_after_the_quiet_window_elapses() {
        let start = Instant::now();
        let mut tracker = WindowResizeTracker::default();
        tracker.observe((1280.0, 800.0), start);
        tracker.observe((1200.0, 800.0), start);
        assert!(tracker.is_covered());
        assert!(!tracker.is_quiet(start + Duration::from_millis(140)));
        assert!(tracker.is_quiet(start + RESIZE_QUIET));
    }

    #[test]
    fn rounding_noise_is_not_a_drag() {
        let start = Instant::now();
        let mut tracker = WindowResizeTracker::default();
        tracker.observe((1280.0, 800.0), start);
        assert_eq!(
            tracker.observe((1280.4, 800.0), start),
            Observed::Unchanged,
            "sub-pixel movement must not start a cover"
        );
    }

    #[test]
    fn a_second_drag_starts_a_fresh_generation() {
        let start = Instant::now();
        let mut tracker = WindowResizeTracker::default();
        tracker.observe((1280.0, 800.0), start);
        let first = tracker.observe((1200.0, 800.0), start);
        let first_epoch = match first {
            Observed::Started(epoch) => epoch,
            other => panic!("expected a started resize, got {other:?}"),
        };
        assert!(tracker.settle(first_epoch, false));
        assert_eq!(
            tracker.observe((1100.0, 800.0), start + Duration::from_millis(400)),
            Observed::Started(3)
        );
        assert!(tracker.is_covered());
    }

    #[test]
    fn an_old_dissolve_cannot_clear_a_new_cover() {
        let start = Instant::now();
        let mut tracker = WindowResizeTracker::default();
        tracker.observe((1280.0, 800.0), start);
        let first = tracker.observe((1200.0, 800.0), start);
        let first_epoch = match first {
            Observed::Started(epoch) => epoch,
            other => panic!("expected a started resize, got {other:?}"),
        };
        assert!(tracker.settle(first_epoch, false));
        assert_eq!(tracker.fading_epoch(), Some(first_epoch));

        assert_eq!(
            tracker.observe((1100.0, 800.0), start + Duration::from_millis(200)),
            Observed::Started(3)
        );
        assert!(!tracker.clear_fade(first_epoch));
        assert!(tracker.is_covered());
        assert_eq!(tracker.active_epoch(), Some(3));
    }

    #[test]
    fn reduced_motion_removes_a_settled_cover_without_a_dissolve() {
        let start = Instant::now();
        let mut tracker = WindowResizeTracker::default();
        tracker.observe((1280.0, 800.0), start);
        let epoch = match tracker.observe((1200.0, 800.0), start) {
            Observed::Started(epoch) => epoch,
            other => panic!("expected a started resize, got {other:?}"),
        };

        assert!(tracker.settle(epoch, true));
        assert!(!tracker.is_covered());
        assert_eq!(tracker.fading_epoch(), None);
    }
    #[test]
    fn a_continuous_drag_is_capped_by_max_wait() {
        let start = Instant::now();
        let mut tracker = WindowResizeTracker::default();
        tracker.observe((1280.0, 800.0), start);
        tracker.observe((1200.0, 800.0), start);
        let before_cap = start + Duration::from_secs(59);
        tracker.observe((1150.0, 800.0), before_cap);
        assert!(
            !tracker.past_max_wait(before_cap),
            "cap must not trigger early"
        );
        let at_cap = start + RESIZE_MAX_WAIT;
        tracker.observe((1100.0, 800.0), at_cap);
        assert!(!tracker.is_quiet(at_cap), "still changing at the cap");
        assert!(tracker.past_max_wait(at_cap), "the cap forces a settle");
    }
}

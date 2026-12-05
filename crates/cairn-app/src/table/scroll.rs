// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Result-viewport scroll adapters: the paired scroll handle the rows band tracks, and the
//! [`ScrollbarHandle`] the overlay scrollbar drives while recording drag and programmatic-offset
//! state for the deferred commit.

use gpui_kit::component::scroll::ScrollbarHandle;
use gpui_kit::gpui::{Bounds, Pixels, Point, ScrollHandle, Size};
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone, Copy, Default)]
struct ScrollbarSyncState {
    dragging: bool,
    offset_changed: bool,
}

#[derive(Clone)]
pub(crate) struct ScrollbarSyncHandle {
    handle: ScrollHandle,
    state: Rc<Cell<ScrollbarSyncState>>,
}

#[derive(Clone)]
pub(crate) struct ScrollSync {
    pub(crate) handle: ScrollHandle,
    pub(crate) sync: ScrollbarSyncHandle,
}

impl ScrollSync {
    pub(crate) fn new(handle: ScrollHandle) -> Self {
        let sync = ScrollbarSyncHandle::new(handle.clone());
        Self { handle, sync }
    }
}

impl ScrollbarSyncHandle {
    fn new(handle: ScrollHandle) -> Self {
        Self {
            handle,
            state: Rc::new(Cell::new(ScrollbarSyncState::default())),
        }
    }

    pub(crate) fn is_dragging(&self) -> bool {
        self.state.get().dragging
    }

    pub(crate) fn take_offset_changed(&self) -> bool {
        let mut state = self.state.get();
        let changed = state.offset_changed;
        state.offset_changed = false;
        self.state.set(state);
        changed
    }

    pub(crate) fn reset_drag(&self) {
        let mut state = self.state.get();
        state.dragging = false;
        self.state.set(state);
    }
}

impl ScrollbarHandle for ScrollbarSyncHandle {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.handle.bounds()
    }

    fn offset(&self) -> Point<Pixels> {
        self.handle.offset()
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        if self.handle.offset() != offset {
            self.handle.set_offset(offset);
            let mut state = self.state.get();
            state.offset_changed = true;
            self.state.set(state);
        }
    }

    fn content_size(&self) -> Size<Pixels> {
        (self.handle.max_offset() + self.handle.bounds().size.into()).into()
    }

    fn start_drag(&self) {
        let mut state = self.state.get();
        state.dragging = true;
        self.state.set(state);
    }

    fn end_drag(&self) {
        let mut state = self.state.get();
        state.dragging = false;
        self.state.set(state);
    }
}

#[cfg(test)]
mod tests {
    use super::ScrollSync;
    use gpui_kit::component::scroll::ScrollbarHandle as _;
    use gpui_kit::gpui::{Point, ScrollHandle, point, px};

    #[test]
    fn a_programmatic_offset_is_reported_once_and_drag_state_resets() {
        let handle = ScrollHandle::new();
        let scroll = ScrollSync::new(handle.clone());

        assert!(!scroll.sync.is_dragging());
        assert!(
            !scroll.sync.take_offset_changed(),
            "a fresh handle has no offset change to commit"
        );

        scroll.sync.set_offset(point(px(0.0), px(-40.0)));
        assert_eq!(handle.offset(), Point::new(px(0.0), px(-40.0)));
        assert!(scroll.sync.take_offset_changed());
        assert!(
            !scroll.sync.take_offset_changed(),
            "one offset change is consumed by one commit"
        );

        scroll.sync.set_offset(point(px(0.0), px(-40.0)));
        assert!(
            !scroll.sync.take_offset_changed(),
            "writing the current offset changes nothing"
        );

        scroll.sync.start_drag();
        assert!(scroll.sync.is_dragging());
        scroll.sync.end_drag();
        assert!(!scroll.sync.is_dragging());

        scroll.sync.start_drag();
        scroll.sync.reset_drag();
        assert!(
            !scroll.sync.is_dragging(),
            "a drag whose release was missed still ends"
        );
    }
}

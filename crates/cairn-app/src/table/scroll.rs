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

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum DragState {
    #[default]
    Idle,
    Dragging,
    Ended,
}

#[derive(Clone, Copy, Default)]
struct ScrollbarSyncState {
    drag: DragState,
    offset_changed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ScrollEvents {
    pub(crate) offset_changed: bool,
    pub(crate) drag_ended: bool,
    pub(crate) dragging: bool,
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
        self.state.get().drag == DragState::Dragging
    }

    pub(crate) fn take_events(&self) -> ScrollEvents {
        let mut state = self.state.get();
        let events = ScrollEvents {
            offset_changed: state.offset_changed,
            drag_ended: state.drag == DragState::Ended,
            dragging: state.drag == DragState::Dragging,
        };
        state.offset_changed = false;
        if state.drag == DragState::Ended {
            state.drag = DragState::Idle;
        }
        self.state.set(state);
        events
    }

    pub(crate) fn reset_drag(&self) {
        self.finish_drag();
    }

    fn finish_drag(&self) {
        let mut state = self.state.get();
        if state.drag == DragState::Dragging {
            state.drag = DragState::Ended;
        }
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
        state.drag = DragState::Dragging;
        self.state.set(state);
    }

    fn end_drag(&self) {
        self.finish_drag();
    }
}

#[cfg(test)]
mod tests {
    use super::ScrollSync;
    use gpui_kit::component::scroll::ScrollbarHandle as _;
    use gpui_kit::gpui::{Point, ScrollHandle, point, px};

    #[test]
    fn an_offset_change_is_committed_once_and_a_missed_release_ends_the_drag() {
        let handle = ScrollHandle::new();
        let scroll = ScrollSync::new(handle.clone());

        scroll.sync.set_offset(point(px(0.0), px(-40.0)));
        assert_eq!(handle.offset(), Point::new(px(0.0), px(-40.0)));
        assert!(scroll.sync.take_events().offset_changed);
        assert!(
            !scroll.sync.take_events().offset_changed,
            "one offset change is consumed by one commit"
        );

        scroll.sync.set_offset(point(px(0.0), px(-40.0)));
        assert!(
            !scroll.sync.take_events().offset_changed,
            "writing the current offset changes nothing"
        );

        scroll.sync.start_drag();
        scroll.sync.reset_drag();
        assert!(
            !scroll.sync.is_dragging(),
            "a drag whose release was missed still ends"
        );
        assert!(
            scroll.sync.take_events().drag_ended,
            "ending a drag is reported once so the deferred commit can run"
        );
        assert!(
            !scroll.sync.take_events().drag_ended,
            "a consumed drag end is not reported twice"
        );
    }
}

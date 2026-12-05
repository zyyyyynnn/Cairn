// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! App-owned motion timing and directional transitions.

use std::time::Duration;

pub use cairn_ui::motion::{MASK_DISSOLVE, MASK_DISSOLVE_CLEANUP, SIDEBAR, TOAST};
use cairn_ui::motion::{enter, flow_enter, flow_exit};
use gpui_kit::base::motion::{Easing, Transition};
use gpui_kit::gpui::{Animation, App};

pub const TOAST_TIMEOUT: Duration = Duration::from_secs(4);
pub const MENU_BADGE: Duration = TOAST;

pub const RESIZE_QUIET: Duration = Duration::from_millis(150);
pub const RESIZE_POLL: Duration = Duration::from_millis(16);
pub const RESIZE_MAX_WAIT: Duration = Duration::from_secs(60);

pub fn sidebar() -> Transition {
    flow_enter(SIDEBAR)
}

pub fn toast_enter() -> Transition {
    flow_enter(TOAST)
}

pub fn toast_exit() -> Transition {
    flow_exit(TOAST)
}

pub fn menu_badge_enter(cx: &App) -> Transition {
    enter(MENU_BADGE, cx)
}

pub fn mask_dissolve_animation() -> Animation {
    let easing =
        Easing::cubic_bezier(0.4, 0.0, 1.0, 1.0).expect("static mask-dissolve curve is valid");
    Animation::new(MASK_DISSOLVE).with_easing(move |progress| easing.sample(progress))
}

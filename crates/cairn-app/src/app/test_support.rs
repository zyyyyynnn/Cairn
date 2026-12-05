// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use gpui_kit::gpui::{App, HeadlessAppContext, PlatformTextSystem};
use std::sync::Arc;

pub(crate) fn with_test_app(test: impl FnOnce(&mut App)) {
    thread_local! {
        static TEXT_SYSTEM: Arc<dyn PlatformTextSystem> = {
            #[cfg(windows)]
            {
                gpui_kit::platform::current_platform(false).text_system()
            }
            #[cfg(not(windows))]
            {
                gpui_kit::platform::current_platform(true).text_system()
            }
        };
    }

    let text_system = TEXT_SYSTEM.with(std::clone::Clone::clone);
    let mut cx = HeadlessAppContext::new(text_system);
    cx.update(test);
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! The operating-system language every Cairn window follows.

pub const LANGUAGE_ZH_CN: &str = "zh-CN";
pub const LANGUAGE_EN_US: &str = "en-US";

/// The OS UI language, reduced to the two locales Cairn ships. Any non-Chinese UI language uses
/// the English bundle rather than showing a half-translated third locale.
pub fn system_language() -> &'static str {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
        // SAFETY: `GetUserDefaultUILanguage` takes no arguments and reads process/user UI language state.
        let langid = unsafe { GetUserDefaultUILanguage() };
        if langid & 0x03ff == 0x04 {
            LANGUAGE_ZH_CN
        } else {
            LANGUAGE_EN_US
        }
    }
    #[cfg(not(windows))]
    {
        LANGUAGE_EN_US
    }
}

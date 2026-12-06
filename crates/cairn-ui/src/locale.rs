// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! The two operating-system preferences every Cairn window follows.

pub const LANGUAGE_ZH_CN: &str = "zh-CN";
pub const LANGUAGE_EN_US: &str = "en-US";

/// Forces left-to-right layout globally after `gpui_kit::init` because Cairn only ships
/// `zh-CN` and `en-US` interfaces.
pub fn init_layout_direction(cx: &mut gpui_kit::gpui::App) {
    gpui_kit::base::LayoutDirection::set_global(gpui_kit::base::LayoutDirection::Ltr, cx);
}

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

/// Whether Windows is currently using its dark app appearance.
///
/// `AppsUseLightTheme` is the per-user switch the Settings app writes; a missing or unreadable value
/// falls back to the light palette rather than guessing.
pub fn system_prefers_dark() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW,
        };
        use windows_sys::w;

        let mut light_theme = 1u32;
        let mut size = size_of::<u32>() as u32;
        // SAFETY: the key and value names are static null-terminated strings, the destination is a
        // live u32 and its size is passed with the pointer.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&raw mut light_theme).cast::<core::ffi::c_void>(),
                &raw mut size,
            )
        };
        status == ERROR_SUCCESS && light_theme == 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::init_layout_direction;
    use gpui_kit::base::LayoutDirection;

    #[test]
    fn init_layout_direction_forces_ltr_from_rtl() {
        gpui_kit::application().run(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            LayoutDirection::set_global(LayoutDirection::Rtl, cx);
            assert_eq!(LayoutDirection::global(cx), LayoutDirection::Rtl);

            init_layout_direction(cx);
            assert_eq!(LayoutDirection::global(cx), LayoutDirection::Ltr);
            cx.quit();
        });
    }
}

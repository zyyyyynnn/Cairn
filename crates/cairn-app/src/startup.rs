// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Startup preparation: parses process arguments once, then builds the initial
//! bundle from the settings and operating-system theme preference the caller
//! loaded once, avoiding blocking disk probes before the first window paints.

use std::rc::Rc;

use cairn_client::ServiceSession;

use crate::shell::i18n::I18nManager;
use crate::shell::settings::{AUTOSTART_FLAG, AppSettings};
use crate::shell::theme;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LaunchPlan {
    pub initial_query: Option<String>,
    pub sidebar_collapsed: bool,
    pub open_match: bool,
    pub start_hidden: bool,
}

impl LaunchPlan {
    pub fn parse(raw_args: &[String]) -> Self {
        let mut initial_query: Option<String> = None;
        let mut sidebar_collapsed = false;
        let mut open_match = false;
        let mut start_hidden = false;

        for arg in raw_args {
            if arg == "--collapsed" || arg == "--sidebar-collapsed" {
                sidebar_collapsed = true;
            } else if arg == "--open-match" {
                open_match = true;
            } else if arg == AUTOSTART_FLAG {
                start_hidden = true;
            } else if !arg.starts_with('-') && initial_query.is_none() {
                initial_query = Some(arg.clone());
            }
        }

        Self {
            initial_query,
            sidebar_collapsed,
            open_match,
            start_hidden,
        }
    }
}

pub(crate) struct StartupBundle {
    pub plan: LaunchPlan,
    pub settings: AppSettings,
    pub system_dark: bool,
    pub i18n: Rc<I18nManager>,
    pub session: ServiceSession,
}

impl StartupBundle {
    pub fn is_dark(&self) -> bool {
        self.settings.is_dark(self.system_dark)
    }
}

pub(crate) fn startup_bundle(
    raw_args: &[String],
    settings: AppSettings,
    system_dark: bool,
) -> StartupBundle {
    let plan = LaunchPlan::parse(raw_args);
    let i18n = Rc::new(I18nManager::new(&settings.effective_language()));
    let session = ServiceSession::new();
    StartupBundle {
        plan,
        settings,
        system_dark,
        i18n,
        session,
    }
}

pub(crate) fn prepare_startup(raw_args: &[String]) -> StartupBundle {
    startup_bundle(raw_args, AppSettings::load(), theme::system_prefers_dark())
}

pub(crate) fn save_app_settings(settings: &AppSettings) -> std::io::Result<()> {
    #[cfg(test)]
    {
        let _ = settings;
        Ok(())
    }
    #[cfg(not(test))]
    {
        settings.save_to_path(&crate::shell::settings::default_settings_path())
    }
}

#[cfg(windows)]
pub(crate) fn register_global_hotkey() -> Result<Option<crate::shell::hotkey::GlobalHotkey>, String>
{
    #[cfg(test)]
    {
        Ok(None)
    }
    #[cfg(not(test))]
    {
        crate::shell::hotkey::register().map(Some)
    }
}

pub(crate) fn take_pending_update_target() -> Option<String> {
    #[cfg(test)]
    {
        None
    }
    #[cfg(not(test))]
    {
        crate::shell::update::take_pending_update_target()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_plan_parses_flags_and_first_positional_query_once() {
        let plan = LaunchPlan::parse(&[
            "--autostart".to_string(),
            "--collapsed".to_string(),
            "--unknown".to_string(),
            "cargo.toml".to_string(),
            "--open-match".to_string(),
            "ignored-second".to_string(),
        ]);
        assert!(plan.start_hidden);
        assert!(plan.sidebar_collapsed);
        assert!(plan.open_match);
        assert_eq!(plan.initial_query.as_deref(), Some("cargo.toml"));
    }

    #[test]
    fn startup_bundle_uses_given_settings_and_theme_without_loading_secondary_locale() {
        let settings = AppSettings {
            language: "zh-CN".to_string(),
            ..AppSettings::default()
        };
        let bundle = startup_bundle(&["*.rs".to_string()], settings, true);

        assert!(bundle.is_dark());
        assert_eq!(bundle.plan.initial_query.as_deref(), Some("*.rs"));
        assert!(!bundle.i18n.messages.is_loaded("zh-CN"));
        assert!(!bundle.i18n.messages.is_loaded("en-US"));

        let tray_show = bundle.i18n.get_text("tray_show");
        assert!(!tray_show.is_empty());
        assert!(bundle.i18n.messages.is_loaded("zh-CN"));
        assert!(!bundle.i18n.messages.is_loaded("en-US"));
    }
}

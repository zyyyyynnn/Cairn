// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Settings dialog for the preferences that apply immediately.

use crate::app::{CairnApp, layout};
use crate::shell::dialogs;
use crate::shell::i18n::I18nManager;
use crate::shell::settings::{
    LANGUAGE_EN_US, LANGUAGE_SYSTEM, LANGUAGE_ZH_CN, THEME_DARK, THEME_LIGHT, THEME_SYSTEM,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogEntrance, DialogFooter};
use gpui_kit::component::radio::RadioGroup;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::gpui::*;

const THEMES: [&str; 3] = [THEME_SYSTEM, THEME_LIGHT, THEME_DARK];
const LANGUAGES: [&str; 3] = [LANGUAGE_SYSTEM, LANGUAGE_ZH_CN, LANGUAGE_EN_US];

pub(crate) struct SettingsDialogView {
    app: Entity<CairnApp>,
    _app_changes: Subscription,
}

impl SettingsDialogView {
    pub(crate) fn new(app: Entity<CairnApp>, cx: &mut Context<'_, Self>) -> Self {
        let app_changes = cx.observe(&app, |_, _, cx| cx.notify());
        Self {
            app,
            _app_changes: app_changes,
        }
    }

    fn render_theme(
        &self,
        i18n: &I18nManager,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let app = self.app.clone();
        let selected = THEMES
            .iter()
            .position(|theme| self.app.read(cx).settings.theme == *theme)
            .unwrap_or(0);
        v_flex()
            .w_full()
            .gap_y(rems(layout::SPACE_8))
            .child(dialogs::title(i18n.get_text("settings_theme"), window))
            .child(
                RadioGroup::horizontal("settings-theme")
                    .selected_index(Some(selected))
                    .children([
                        i18n.get_text("settings_theme_system"),
                        i18n.get_text("settings_theme_light"),
                        i18n.get_text("settings_theme_dark"),
                    ])
                    .on_change(move |index, _, cx| {
                        if let Some(theme) = THEMES.get(*index) {
                            app.update(cx, |app, cx| app.set_theme_mode(theme, cx));
                        }
                    }),
            )
            .into_any_element()
    }

    fn render_language(
        &self,
        i18n: &I18nManager,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let app = self.app.clone();
        let selected = LANGUAGES
            .iter()
            .position(|language| self.app.read(cx).settings.language == *language)
            .unwrap_or(0);
        v_flex()
            .w_full()
            .gap_y(rems(layout::SPACE_8))
            .child(dialogs::title(
                i18n.get_text("settings_section_language"),
                window,
            ))
            .child(
                RadioGroup::horizontal("settings-language")
                    .selected_index(Some(selected))
                    .children([
                        i18n.get_text("settings_language_system"),
                        i18n.get_text("settings_language_zh"),
                        i18n.get_text("settings_language_en"),
                    ])
                    .on_change(move |index, _, cx| {
                        if let Some(language) = LANGUAGES.get(*index) {
                            app.update(cx, |app, cx| app.set_language(language, cx));
                        }
                    }),
            )
            .into_any_element()
    }

    fn render_zoom(
        &self,
        i18n: &I18nManager,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let app = self.app.clone();
        let selected = crate::shell::command_groups::ZoomPreset::ALL
            .iter()
            .position(|preset| preset.value() == self.app.read(cx).zoom_level)
            .unwrap_or(1);
        v_flex()
            .w_full()
            .gap_y(rems(layout::SPACE_8))
            .child(dialogs::title(
                i18n.get_text("settings_section_zoom"),
                window,
            ))
            .child(
                RadioGroup::horizontal("settings-zoom")
                    .selected_index(Some(selected))
                    .children([
                        i18n.get_text("settings_zoom_compact"),
                        i18n.get_text("settings_zoom_standard"),
                        i18n.get_text("settings_zoom_relaxed"),
                    ])
                    .on_change(move |index, _, cx| {
                        if let Some(preset) =
                            crate::shell::command_groups::ZoomPreset::ALL.get(*index)
                        {
                            app.update(cx, |app, cx| app.set_zoom(preset.value(), cx));
                        }
                    }),
            )
            .into_any_element()
    }

    fn render_autostart(
        &self,
        i18n: &I18nManager,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let app = self.app.clone();
        let enabled = self.app.read(cx).settings.autostart;
        let label = i18n.get_text("settings_autostart");
        v_flex()
            .w_full()
            .gap_y(rems(layout::SPACE_8))
            .child(dialogs::title(
                i18n.get_text("settings_section_startup"),
                window,
            ))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_x(rems(layout::SPACE_12))
                    .child(label.clone())
                    .child(
                        Switch::new("settings-autostart")
                            .checked(enabled)
                            .accessibility_label(label)
                            .on_change(move |enabled, _, cx| {
                                app.update(cx, |app, cx| app.set_autostart(*enabled, cx));
                            }),
                    ),
            )
            .into_any_element()
    }
}

impl Render for SettingsDialogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let i18n = self.app.read(cx).i18n.clone();
        v_flex()
            .w_full()
            .pt(rems(layout::SPACE_8))
            .gap_y(rems(layout::SPACE_12))
            .child(self.render_theme(&i18n, window, cx))
            .child(self.render_language(&i18n, window, cx))
            .child(self.render_zoom(&i18n, window, cx))
            .child(self.render_autostart(&i18n, window, cx))
    }
}

impl CairnApp {
    pub(crate) fn open_settings_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.close_group();
        let app = cx.entity();
        let content = cx.new(|cx| SettingsDialogView::new(app.clone(), cx));
        window.open_dialog(cx, move |dialog, window, cx| {
            let i18n = app.read(cx).i18n.clone();
            let title = i18n.get_text("settings_title");
            let close_label = i18n.get_text("window_close");
            let done_label = i18n.get_text("settings_done");
            let surface = cairn_ui::theme::dialog_surface(cx.theme());
            let title_row = h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_x(rems(layout::SPACE_8))
                .child(dialogs::title(title.clone(), window))
                .child(
                    Button::new("settings-close")
                        .ghost()
                        .small()
                        .icon(IconName::X)
                        .accessibility_label(close_label.clone())
                        .tooltip(close_label.clone())
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                );
            let footer = DialogFooter::new().child(
                Button::new("settings-done")
                    .primary()
                    .label(done_label.clone())
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            );
            dialog
                .width(window.rem_size() * layout::DIALOG_FORM_WIDTH)
                .centered()
                .bg(surface)
                .entrance(DialogEntrance::FadeSlide)
                .close_button(false)
                .title(title_row)
                .footer(footer)
                .child(content.clone())
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::app::CairnApp;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::gpui::{AppContext as _, WindowOptions};

    #[test]
    fn settings_dialog_opens_and_closes_through_the_window_seam() {
        gpui_kit::application().run(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let (handle, app) = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    ..WindowOptions::default()
                },
                cx,
                |window, cx| cx.new(|cx| CairnApp::new(window, cx)),
            )
            .expect("settings test window opens");

            handle
                .update(cx, |_, window, cx| {
                    app.update(cx, |app, cx| app.open_settings_dialog(window, cx));
                    assert!(window.has_active_dialog(cx));
                    window.close_dialog(cx);
                    assert!(!window.has_active_dialog(cx));
                })
                .expect("window update succeeds");
            cx.quit();
        });
    }
}

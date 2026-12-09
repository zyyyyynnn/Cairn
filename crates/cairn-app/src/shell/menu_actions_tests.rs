// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;
#[cfg(test)]
mod confirmation_tests {
    use crate::service::SubsystemState;
    #[test]
    fn a_content_action_failure_marks_the_menu_failed() {
        let mut state: SubsystemState<()> = SubsystemState::default();
        assert!(!state.has_failure());
        let load_gen = state.begin_load().expect("idle subsystem starts load");
        assert!(state.fail_load_if_current(load_gen, "status"));
        assert!(state.has_failure());
        let load_gen = state.begin_load().expect("cleared subsystem loads again");
        assert!(state.finish_load_if_current(load_gen, ()));
        assert!(!state.has_failure());
        state.finish_action_err("action");
        assert!(state.has_failure());
        state.finish_action_ok();
        assert!(!state.has_failure());
    }
}

#[cfg(test)]
mod visibility_tests {
    use super::CairnApp;
    use crate::search::ResultSetChange;
    use crate::shell::commands::{EscapeQuery, SelectNextRow};
    use gpui_kit::gpui::{AnyWindowHandle, AppContext as _, Entity, WindowOptions};

    fn open_test_app(cx: &mut gpui_kit::gpui::App) -> (AnyWindowHandle, Entity<CairnApp>) {
        gpui_kit::open_window(
            WindowOptions {
                show: false,
                focus: false,
                ..WindowOptions::default()
            },
            cx,
            |window, cx| cx.new(|cx| CairnApp::new(window, cx)),
        )
        .expect("test window opens")
    }

    fn bin_item(name: &str) -> crate::shell::os::RecycleBinItem {
        crate::shell::os::RecycleBinItem {
            name: name.to_string(),
            name_lower: name.to_lowercase(),
            extension_lower: crate::shell::os::extract_extension_lower(name),
            original_dir: r"C:\Docs".to_string(),
            original_dir_lower: r"c:\docs".to_string(),
            fs_path: format!(r"C:\$Recycle.Bin\S-1-5-21\$R{name}"),
            deleted_ts: 1,
            size: 2,
            is_dir: false,
        }
    }

    #[test]
    fn local_listing_replaces_hidden_created_sort() {
        use crate::table::columns::{SortColumn, SortDirection, SortSpec};

        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let _ = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..gpui_kit::gpui::WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let app = cx.new(|cx| CairnApp::new(window, cx));
                    app.update(cx, |this, _cx| {
                        this.results.table.sort_spec =
                            SortSpec::single(SortColumn::Length, SortDirection::Descending);
                        this.normalize_local_listing_sort();
                        assert_eq!(
                            this.results.table.primary_sort(),
                            (SortColumn::DateModified, false)
                        );
                        assert_eq!(this.settings.columns.sort_spec, "modified-desc");
                    });
                    cx.quit();
                    app
                },
            );
        });
    }

    #[test]
    fn escape_cancels_queries_and_hides_to_tray() {
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let _ = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..gpui_kit::gpui::WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let app = cx.new(|cx| CairnApp::new(window, cx));

                    app.update(cx, |this, cx| {
                        this.query.search_input.set_text("report");
                        this.request_result_set(ResultSetChange::InPlace, cx);
                        assert!(this.query.is_searching(), "the narrowed query is running");
                        this.escape_query(&EscapeQuery, window, cx);
                        assert!(!this.query.is_searching());
                        assert!(this.query.is_cancelled());

                        this.query.search_input.clear();
                        this.request_result_set(ResultSetChange::Replace, cx);
                        assert!(!this.query.is_cancelled());
                        this.escape_query(&EscapeQuery, window, cx);
                        assert!(!this.query.is_searching());
                        assert!(this.query.is_cancelled());
                        assert_eq!(this.lifecycle, crate::app::WindowLifecycle::Hidden);
                        assert_eq!(this.results.table.total_rows(), 0);
                    });

                    cx.quit();
                    app
                },
            );
        });
    }

    #[test]
    fn closing_to_tray_releases_rows_and_keeps_the_query_text() {
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let (handle, app) = open_test_app(cx);
            handle
                .update(cx, |_, window, cx| {
                    app.update(cx, |this, cx| {
                        this.query.search_input.set_text("report");
                        this.results
                            .table
                            .set_rows(vec![cairn_protocol::message::FileRowData::default()], 1);
                        this.query.active_session_id = Some(7);
                        this.lifecycle = crate::app::WindowLifecycle::Visible;
                        this.tooltip_suppression.suppress();
                        let generation = this.tray_disconnect_generation;

                        this.request_window_close(cx);

                        assert!(this.tray_disconnect_generation > generation);

                        assert_eq!(this.lifecycle, crate::app::WindowLifecycle::Hidden);
                        assert!(!this.tooltip_suppression.is_suppressed());
                        assert_eq!(this.results.table.total_rows(), 0);
                        assert_eq!(this.query.search_input.text, "report");
                        assert!(this.query.active_session_id.is_none());

                        this.show_from_tray(window, cx);
                        assert_eq!(this.lifecycle, crate::app::WindowLifecycle::Visible);
                    });
                })
                .expect("window update succeeds");
            cx.quit();
        });
    }

    #[test]
    fn closing_to_tray_restores_the_recycle_bin_listing() {
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let (handle, app) = open_test_app(cx);
            handle
                .update(cx, |_, window, cx| {
                    app.update(cx, |this, cx| {
                        this.recycle_bin
                            .install_listing(vec![std::sync::Arc::new(bin_item("report.txt"))]);
                        this.apply_recycle_bin_filter(true, cx);
                        assert_eq!(this.results.table.total_rows(), 1);

                        this.request_window_close(cx);

                        assert_eq!(this.lifecycle, crate::app::WindowLifecycle::Hidden);
                        assert_eq!(this.results.table.total_rows(), 0);

                        this.show_from_tray(window, cx);

                        assert_eq!(this.lifecycle, crate::app::WindowLifecycle::Visible);
                        assert_eq!(this.results.table.total_rows(), 1);
                    });
                })
                .expect("window update succeeds");
            cx.quit();
        });
    }

    #[test]
    fn tray_commands_are_ignored_while_exiting() {
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let _ = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..gpui_kit::gpui::WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let app = cx.new(|cx| CairnApp::new(window, cx));
                    app.update(cx, |this, cx| {
                        this.lifecycle = crate::app::WindowLifecycle::Exiting;
                        this.handle_tray_command(
                            crate::shell::tray::TrayCommand::Settings,
                            window,
                            cx,
                        );
                        assert_eq!(this.lifecycle, crate::app::WindowLifecycle::Exiting);
                        assert!(!this.scope_popover_open);
                    });
                    cx.quit();
                    app
                },
            );
        });
    }

    #[test]
    fn a_hidden_recycle_bin_load_does_not_install_rows() {
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let (handle, app) = open_test_app(cx);
            handle
                .update(cx, |_, window, cx| {
                    app.update(cx, |this, cx| {
                        this.lifecycle = crate::app::WindowLifecycle::Hidden;
                        let generation = this.recycle_bin.begin_load();
                        this.finish_recycle_bin_load(
                            generation,
                            Ok(vec![bin_item("report.txt")]),
                            true,
                            None,
                            cx,
                        );

                        assert_eq!(this.results.table.total_rows(), 0);

                        this.show_from_tray(window, cx);

                        assert_eq!(this.results.table.total_rows(), 1);
                    });
                })
                .expect("window update succeeds");
            cx.quit();
        });
    }

    #[test]
    fn arrow_selection_moves_the_keyboard_into_the_table() {
        crate::app::test_support::with_test_app(|cx: &mut gpui_kit::gpui::App| {
            gpui_kit::init(cx);
            let _ = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..gpui_kit::gpui::WindowOptions::default()
                },
                cx,
                |window, cx| {
                    let app = cx.new(|cx| CairnApp::new(window, cx));

                    app.update(cx, |this, cx| {
                        this.results.table.set_rows(
                            vec![cairn_protocol::message::FileRowData {
                                frn: 0,
                                name: "a.txt".to_string(),
                                path: r"C:\work".to_string(),
                                size: 1,
                                modified_ts: 0,
                                created_ts: 0,
                                is_dir: false,
                                flags: 0,
                                name_highlights: Vec::new(),
                                path_highlights: Vec::new(),
                                snippets: Vec::new(),
                                properties: None,
                                source_id: cairn_protocol::message::SourceId(0),
                            }],
                            1,
                        );
                        this.query.search_focus.focus(window, cx);
                        this.select_next_row(&SelectNextRow, window, cx);
                        assert_eq!(this.results.table.focused_idx, Some(0));
                        assert!(this.results.results_focus.is_focused(window));
                    });

                    cx.quit();
                    app
                },
            );
        });
    }
}

#[cfg(test)]
mod confirmation_i18n_tests {
    use crate::shell::i18n::I18nManager;

    #[test]
    fn confirmation_copy_interpolates_and_resolves_in_both_locales() {
        for locale in ["zh-CN", "en-US"] {
            let i18n = I18nManager::new(locale);
            for key in [
                "delete_confirm_description",
                "delete_confirm_description_many",
                "delete_confirm_action",
                "delete_confirm_cancel",
                "recycle_bin_delete_confirm_description",
                "recycle_bin_delete_confirm_description_many",
                "recycle_bin_delete_confirm_action",
                "recycle_bin_restore_all_confirm_title",
                "recycle_bin_restore_all_confirm_description",
                "recycle_bin_restore_all_confirm_action",
                "ctx_delete",
                "ctx_delete_permanently",
            ] {
                let resolved = i18n
                    .try_text(key)
                    .unwrap_or_else(|| panic!("{key} missing in {locale}"));
                assert_ne!(resolved, key, "{key} fell back to raw key in {locale}");
                assert!(
                    !resolved.ends_with('…') && !resolved.ends_with("..."),
                    "{key} carries a redundant ellipsis in {locale}: {resolved}"
                );
            }

            let mut name = fluent_bundle::FluentArgs::new();
            name.set("name", "report.txt");
            let title = i18n.get_text_with_args("delete_confirm_title", &name);
            let mut count = fluent_bundle::FluentArgs::new();
            count.set("count", 2i64);
            let title_many = i18n.get_text_with_args("delete_confirm_title_many", &count);
            assert!(
                title.contains("report.txt"),
                "{locale} title drops the name: {title}"
            );
            assert!(
                title_many.contains('2'),
                "{locale} title drops the count: {title_many}"
            );
            let description = i18n.get_text("delete_confirm_description");
            let action = i18n.get_text("delete_confirm_action");
            let cancel = i18n.get_text("delete_confirm_cancel");
            let description_many = i18n.get_text("delete_confirm_description_many");
            if locale.starts_with("zh") {
                assert_eq!(action, "删除");
                assert_eq!(cancel, "取消");
                assert!(
                    description_many.contains("这些项目"),
                    "zh many description loses the items: {description_many}"
                );
            } else {
                assert_eq!(action, "Delete");
                assert_eq!(cancel, "Cancel");
                assert!(
                    description_many.contains("These items"),
                    "en many description loses the items: {description_many}"
                );
            }
            if locale.starts_with("zh") {
                assert!(title.contains("删除"), "zh title loses the verb: {title}");
                assert!(
                    description.contains("回收站"),
                    "zh description loses recovery: {description}"
                );
            } else {
                assert!(title.contains("Delete"), "en title loses the verb: {title}");
                assert!(
                    description.contains("Recycle Bin"),
                    "en description loses recovery: {description}"
                );
            }
        }
    }
}

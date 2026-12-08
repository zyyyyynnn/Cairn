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
        state.finish_load(());
        assert!(!state.has_failure());
        state.finish_action_err("action");
        assert!(state.has_failure());
        state.finish_action_ok();
        assert!(!state.has_failure());
    }
}

#[cfg(test)]
mod visibility_tests {
    use super::{CairnApp, ContentIndexState, GroupCommand};
    use crate::search::ResultSetChange;
    use crate::shell::commands::{EscapeQuery, SelectNextRow};
    use crate::shell::menu_popup::menu_entries;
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
    fn clear_content_follows_content_or_failure_not_only_state() {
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
                        let mut status = cairn_protocol::status::ContentIndexStatus {
                            state: ContentIndexState::Ready,
                            indexed_documents: 0,
                            index_bytes: 0,
                            last_updated_ts: 0,
                        };
                        this.service.content.value = status.clone();
                        assert!(this.command_is_hidden(GroupCommand::ClearContentSearch));

                        status.state = ContentIndexState::Disabled;
                        status.indexed_documents = 10;
                        status.index_bytes = 0;
                        this.service.content.value = status.clone();
                        assert!(!this.command_is_hidden(GroupCommand::ClearContentSearch));

                        status.indexed_documents = 0;
                        status.index_bytes = 10;
                        this.service.content.value = status.clone();
                        assert!(!this.command_is_hidden(GroupCommand::ClearContentSearch));

                        status.state = ContentIndexState::Backfilling {
                            processed: 0,
                            total: 10,
                        };
                        this.service.content.value = status.clone();
                        assert!(this.command_is_hidden(GroupCommand::ClearContentSearch));

                        status.state = ContentIndexState::Error("failed".to_string());
                        status.indexed_documents = 0;
                        this.service.content.value = status;
                        assert!(!this.command_is_hidden(GroupCommand::ClearContentSearch));
                    });
                    cx.quit();
                    app
                },
            );
        });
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
    fn check_updates_menu_row_tracks_all_four_update_states() {
        use crate::shell::update::{ReleaseInfo, UpdateState};
        use crate::view::MenuTrailing;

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
                        let view = cx.entity();
                        let release = ReleaseInfo {
                            version: "9.9.9".to_string(),
                            setup_url: "https://example.invalid/CairnSetup.exe".to_string(),
                            sums_url: "https://example.invalid/SHA256SUMS.txt".to_string(),
                        };

                        this.update_state = UpdateState::Idle;
                        let entries =
                            menu_entries(this, &view, &[GroupCommand::CheckForUpdates], window, cx);
                        assert_eq!(
                            entries[0].label.as_ref(),
                            this.i18n.get_text("menu_check_updates")
                        );
                        assert_eq!(entries[0].trailing, MenuTrailing::None);
                        assert!(!entries[0].disabled);

                        this.update_state = UpdateState::Checking;
                        let entries =
                            menu_entries(this, &view, &[GroupCommand::CheckForUpdates], window, cx);
                        assert_eq!(
                            entries[0].label.as_ref(),
                            this.i18n.get_text("menu_check_updates")
                        );
                        assert_eq!(entries[0].trailing, MenuTrailing::Loading);
                        assert!(entries[0].disabled);

                        this.update_state = UpdateState::Available(release.clone());
                        let entries =
                            menu_entries(this, &view, &[GroupCommand::CheckForUpdates], window, cx);
                        assert_eq!(
                            entries[0].label.as_ref(),
                            this.i18n.get_text("menu_download_update")
                        );
                        assert_eq!(entries[0].trailing, MenuTrailing::Download);
                        assert!(!entries[0].disabled);

                        this.update_state = UpdateState::Downloading(release.clone());
                        let entries =
                            menu_entries(this, &view, &[GroupCommand::CheckForUpdates], window, cx);
                        assert_eq!(
                            entries[0].label.as_ref(),
                            this.i18n.get_text("menu_updating")
                        );
                        assert_eq!(entries[0].trailing, MenuTrailing::Loading);
                        assert!(entries[0].disabled);

                        this.update_state = UpdateState::Installing(release.clone());
                        let entries =
                            menu_entries(this, &view, &[GroupCommand::CheckForUpdates], window, cx);
                        assert_eq!(
                            entries[0].label.as_ref(),
                            this.i18n.get_text("menu_updating")
                        );
                        assert_eq!(entries[0].trailing, MenuTrailing::Loading);
                        assert!(entries[0].disabled);

                        this.update_state = UpdateState::ReadyToInstall {
                            release,
                            path: std::path::PathBuf::from("CairnSetup.exe"),
                            expected_sha256: "abc".to_string(),
                        };
                        let entries =
                            menu_entries(this, &view, &[GroupCommand::CheckForUpdates], window, cx);
                        assert_eq!(
                            entries[0].label.as_ref(),
                            this.i18n.get_text("menu_restart_to_install")
                        );
                        assert_eq!(entries[0].trailing, MenuTrailing::Restart);
                        assert!(!entries[0].disabled);
                    });
                    cx.quit();
                    app
                },
            );
        });
    }

    #[test]
    fn help_menu_draws_all_update_states_with_steady_width() {
        use crate::shell::command_groups::MenuGroup;
        use crate::shell::update::{ReleaseInfo, UpdateState};
        use gpui_kit::gpui::{
            App, Context, Entity, IntoElement, ParentElement as _, Pixels, Render, Window, div, px,
        };
        use std::cell::RefCell;

        struct PopupBoundsProbe {
            popup: Entity<gpui_kit::component::menu::PopupMenu>,
            recorded: std::rc::Rc<RefCell<Vec<gpui_kit::gpui::Bounds<Pixels>>>>,
        }

        impl Render for PopupBoundsProbe {
            fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
                let recorded = self.recorded.clone();
                div()
                    .child(self.popup.clone())
                    .on_children_prepainted(move |bounds, _, _| {
                        *recorded.borrow_mut() = bounds;
                    })
            }
        }

        let release = ReleaseInfo {
            version: "9.9.9".to_string(),
            setup_url: "https://example.invalid/CairnSetup.exe".to_string(),
            sums_url: "https://example.invalid/SHA256SUMS.txt".to_string(),
        };

        crate::app::test_support::with_test_app(|cx: &mut App| {
            gpui_kit::init(cx);
            let (handle, app) = gpui_kit::open_window(
                gpui_kit::gpui::WindowOptions {
                    show: false,
                    focus: false,
                    ..gpui_kit::gpui::WindowOptions::default()
                },
                cx,
                |window, cx| cx.new(|cx| CairnApp::new(window, cx)),
            )
            .expect("help draw window opens");

            let recorded = std::rc::Rc::new(RefCell::new(Vec::new()));
            let mut widths = Vec::new();
            let mut heights = Vec::new();
            for state in [
                UpdateState::Idle,
                UpdateState::Checking,
                UpdateState::Available(release.clone()),
                UpdateState::Downloading(release.clone()),
                UpdateState::ReadyToInstall {
                    release: release.clone(),
                    path: std::path::PathBuf::from("CairnSetup.exe"),
                    expected_sha256: "abc".into(),
                },
                UpdateState::Installing(release.clone()),
            ] {
                let popup = handle
                    .update(cx, |_, window, cx| {
                        app.update(cx, |this, cx| {
                            this.update_state = state;
                            this.close_group(cx);
                            this.show_group(MenuGroup::Help, window, cx);
                        });
                        window.draw(cx).clear(cx);
                        app.read(cx)
                            .open_group_menu
                            .as_ref()
                            .map(|menu| menu.popup.clone())
                            .expect("help popup opens")
                    })
                    .expect("help menu builds");

                let recorded_clone = recorded.clone();
                let (probe_handle, _) = gpui_kit::open_window(
                    gpui_kit::gpui::WindowOptions {
                        show: false,
                        focus: false,
                        ..gpui_kit::gpui::WindowOptions::default()
                    },
                    cx,
                    |_, cx| {
                        cx.new(|_| PopupBoundsProbe {
                            popup,
                            recorded: recorded_clone,
                        })
                    },
                )
                .expect("probe window opens");
                let (popup_width, popup_height, min_expected) = probe_handle
                    .update(cx, |_, window, cx| {
                        window.draw(cx).clear(cx);
                        let bounds = recorded.borrow();
                        assert!(!bounds.is_empty(), "PopupMenu must record rendered bounds");
                        (
                            bounds[0].size.width,
                            bounds[0].size.height,
                            window.rem_size() * crate::app::layout::HELP_MENU_MIN_WIDTH,
                        )
                    })
                    .expect("probe draw succeeds");
                assert!(
                    popup_width >= min_expected - px(1.0),
                    "Help popup width {popup_width:?} must respect steady minimum {min_expected:?}"
                );
                widths.push(popup_width);
                heights.push(popup_height);
            }

            let min_w = widths.iter().copied().fold(px(f32::MAX), Pixels::min);
            let max_w = widths.iter().copied().fold(Pixels::ZERO, Pixels::max);
            assert!(
                max_w - min_w <= px(1.0),
                "Help popup width drifted across states: {widths:?}"
            );
            let min_h = heights.iter().copied().fold(px(f32::MAX), Pixels::min);
            let max_h = heights.iter().copied().fold(Pixels::ZERO, Pixels::max);
            assert!(
                max_h - min_h <= px(1.0),
                "Help popup height drifted across states: {heights:?}"
            );
            cx.quit();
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
                        assert!(this.open_group_menu.is_none());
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

    #[test]
    fn service_menu_commands_reflect_property_and_journal_state() {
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
                        this.service.connection.mark_connected();
                        this.service.property.value = cairn_protocol::status::PropertyIndexStatus {
                            state: ContentIndexState::Ready,
                            enabled: true,
                            indexed_records: 42,
                            side_table_bytes: 2048,
                            last_updated_ts: 100,
                        };
                        this.service.journal.value = cairn_protocol::status::IndexJournalStatus {
                            enabled: true,
                            entry_count: 7,
                            resident_bytes: 512,
                            max_entries: 1024,
                            max_bytes: 65536,
                            oldest_seq: 1,
                            newest_seq: 7,
                        };
                        assert!(this.command_is_checked(GroupCommand::TogglePropertyIndex));
                        assert!(!this.command_is_disabled(GroupCommand::RescanMenu));
                        assert!(!this.command_is_disabled(GroupCommand::RescanAll));
                        assert!(!this.command_is_disabled(GroupCommand::OpenIndexJournal));

                        let prop_label = this.command_label(GroupCommand::PropertyIndexStatus);
                        let prop_usage = this.command_label(GroupCommand::PropertyIndexUsage);
                        assert!(prop_label.contains("42"));
                        assert!(prop_usage.contains("2"));

                        this.service.connection.set_control_pending(true);
                        assert!(this.command_is_disabled(GroupCommand::RescanMenu));
                        assert!(this.command_is_disabled(GroupCommand::RescanAll));

                        this.service.connection.set_control_pending(false);
                        this.service.connection.mark_lost_running();
                        assert!(this.command_is_disabled(GroupCommand::TogglePropertyIndex));
                        assert!(this.command_is_disabled(GroupCommand::RescanMenu));
                        assert!(this.command_is_disabled(GroupCommand::RescanAll));
                        assert!(!this.command_is_disabled(GroupCommand::OpenIndexJournal));
                    });

                    cx.quit();
                    app
                },
            );
        });
    }
}

#[cfg(test)]
mod hover_group_tests {
    use crate::shell::command_groups::MenuGroup;
    use crate::shell::menu_popup::{GroupHoverAction, decide_group_hover};

    #[test]
    fn hover_decisions_cover_open_popup_switch_and_keyboard_states() {
        let cases = [
            (
                Some(MenuGroup::File),
                MenuGroup::File,
                false,
                false,
                GroupHoverAction::Noop,
            ),
            (
                Some(MenuGroup::File),
                MenuGroup::File,
                true,
                false,
                GroupHoverAction::RebuildOpenGroup(MenuGroup::File),
            ),
            (
                Some(MenuGroup::File),
                MenuGroup::View,
                false,
                false,
                GroupHoverAction::SwitchGroup(MenuGroup::View),
            ),
            (
                Some(MenuGroup::File),
                MenuGroup::File,
                true,
                true,
                GroupHoverAction::Noop,
            ),
            (None, MenuGroup::File, false, false, GroupHoverAction::Noop),
        ];
        for (open_group, hovered, inside_popup, keyboard_nav, expected) in cases {
            assert_eq!(
                decide_group_hover(open_group, hovered, inside_popup, keyboard_nav),
                expected
            );
        }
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
                "recycle_bin_empty_confirm_title",
                "recycle_bin_empty_confirm_description",
                "recycle_bin_empty_confirm_action",
                "recycle_bin_restore_all_confirm_title",
                "recycle_bin_restore_all_confirm_description",
                "recycle_bin_restore_all_confirm_action",
                "index_clear",
                "index_clear_description",
                "index_clear_confirm_action",
                "index_clear_cancel",
                "ctx_delete",
                "ctx_delete_permanently",
                "ctx_empty_recycle_bin",
                "ctx_restore_all",
                "menu_content_search_clear",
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

#[cfg(test)]
mod build_menu_tests {
    use crate::shell::commands::ToggleSidebar;
    use crate::view::menu::entry_item;
    use crate::view::{MenuEntry, MenuTrailing};
    use gpui_kit::component::menu::PopupMenuItem;
    use gpui_kit::gpui::SharedString;

    fn action_item(disabled: bool) -> PopupMenuItem {
        let entry = MenuEntry {
            label: SharedString::from("Sidebar"),
            checked: true,
            radio: true,
            disabled,
            action: None,
            command: None,
            on_select: None,
            hint: None,
            submenu: None,
            trailing: MenuTrailing::None,
            separates: false,
        };
        entry_item(&entry, entry.label.clone()).action(Box::new(ToggleSidebar))
    }

    #[test]
    fn entry_item_propagates_disabled_state() {
        match action_item(true) {
            PopupMenuItem::Item {
                disabled,
                checked,
                action,
                ..
            } => {
                assert!(disabled, "a disabled entry must disable its menu item");
                assert!(checked);
                assert!(action.is_some());
            }
            _ => panic!("radio action entries build standard items"),
        }
        match action_item(false) {
            PopupMenuItem::Item { disabled, .. } => assert!(!disabled),
            _ => panic!("radio action entries build standard items"),
        }
    }
}

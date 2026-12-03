// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Window close, tray visibility and process exit.
//!
//! Hiding releases result rows, snippets, menus, journal entries and the service session; showing
//! probes the current query again once the disconnect settles. Exiting stops the installed service
//! before quitting, and restores the visible window when that stop fails.

use super::{CairnApp, WindowLifecycle};
use crate::shell::settings::CloseAction;
use gpui_kit::component::WindowExt as _;
use gpui_kit::gpui::{Context, Window};

impl CairnApp {
    pub(crate) fn request_window_close(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        match self.settings.close_action {
            CloseAction::MinimizeToTray => self.hide_to_tray(cx),
            CloseAction::Exit => self.request_exit(cx),
        }
        false
    }

    pub(crate) fn hide_to_tray(&mut self, cx: &mut Context<'_, Self>) {
        if self.lifecycle != WindowLifecycle::Visible {
            return;
        }
        self.lifecycle = WindowLifecycle::Hidden;
        self.release_background_state(cx);
        crate::app::hide_main_window();
        cx.notify();
    }

    pub(crate) fn show_from_tray(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.lifecycle == WindowLifecycle::Exiting {
            return;
        }
        let was_hidden = self.lifecycle == WindowLifecycle::Hidden;
        self.lifecycle = WindowLifecycle::Visible;
        let _ = crate::shell::tray::activate_current_window();
        window.activate_window();
        if !was_hidden || !self.background_released {
            return;
        }
        self.background_released = false;
        self.refresh_after_background_release(cx);
    }

    fn refresh_after_background_release(&mut self, cx: &mut Context<'_, Self>) {
        if self.location_profile().is_local_listing {
            return;
        }
        self.check_service_connection(cx);
        if let Some(disconnect) = self.tray_disconnect.take() {
            cx.spawn(async move |this, cx| {
                let _ = disconnect.await;
                let _ = this.update(cx, |this, cx| {
                    if this.lifecycle == WindowLifecycle::Visible
                        && !this.location_profile().is_local_listing
                    {
                        this.request_result_set(crate::search::ResultSetChange::Probe, cx);
                    }
                });
            })
            .detach();
        } else {
            self.request_result_set(crate::search::ResultSetChange::Probe, cx);
        }
    }

    pub(super) fn release_background_state(&mut self, cx: &mut Context<'_, Self>) {
        self.close_group();
        self.cancel_in_flight_query(cx);
        self.query.active_session_id = None;
        self.query.is_fetching_more = false;
        self.query.cancel_in_flight_page();
        self.query.rejection = None;
        self.query.degraded = None;
        self.results.table.set_rows(Vec::new(), 0);
        self.results.snippet_preview = None;
        self.results.has_presented_results = false;
        self.results.column_drag = None;
        self.service.journal_entries = Default::default();
        self.toast = crate::shell::toast::ToastState::Hidden;
        self.open_group_menu = None;
        self.result_menu_dismiss.take();
        self.background_released = !self.location_profile().is_local_listing;

        let (tx, rx) = tokio::sync::oneshot::channel();
        self.tray_disconnect = Some(rx);
        let session = self.service.session.clone();
        cx.spawn(async move |_this, _cx| {
            session.disconnect().await;
            let _ = tx.send(());
        })
        .detach();
    }

    pub(crate) fn request_exit(&mut self, cx: &mut Context<'_, Self>) {
        if self.lifecycle == WindowLifecycle::Exiting {
            return;
        }
        let previous = self.lifecycle;
        self.lifecycle = WindowLifecycle::Exiting;
        self.close_group();
        self.cancel_in_flight_query(cx);
        let session = self.service.session.clone();
        cx.spawn(async move |this, cx| {
            session.disconnect().await;
            let stopped = cx
                .background_executor()
                .spawn(async move { crate::service::service_control::stop_installed_service() })
                .await;
            let error = stopped.err();
            let Some(message) = error else {
                let _ = this.update(cx, |_, cx| cx.quit());
                return;
            };
            tracing::warn!("failed to stop CairnService during exit: {message}");
            let _ = this.update(cx, |this, cx| {
                this.lifecycle = WindowLifecycle::Visible;
                let _ = crate::shell::tray::activate_current_window();
                if previous == WindowLifecycle::Hidden {
                    this.background_released = false;
                    this.refresh_after_background_release(cx);
                }
                let title = this.i18n.get_text("exit_stop_failed_title");
                let message = this.i18n.get_text("exit_stop_failed_body");
                this.show_error_toast(title, message, cx);
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(windows)]
    pub(crate) fn handle_tray_command(
        &mut self,
        command: crate::shell::tray::TrayCommand,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        use crate::shell::tray::TrayCommand;

        match command {
            TrayCommand::Toggle => {
                if crate::shell::tray::main_window_visible_and_foreground() {
                    self.hide_to_tray(cx);
                } else {
                    self.show_from_tray(window, cx);
                }
                return;
            }
            TrayCommand::Exit => {
                self.request_exit(cx);
                return;
            }
            _ => {}
        }

        self.show_from_tray(window, cx);
        let modal_active = window.has_active_dialog(cx) || window.has_active_sheet(cx);
        if modal_active {
            self.close_group();
            cx.notify();
        } else {
            self.close_group_and_restore_focus(window, cx);
        }
        if modal_active && !matches!(command, TrayCommand::Show) {
            return;
        }
        match command {
            TrayCommand::Show => {}
            TrayCommand::Search => {
                self.query.search_focus.focus(window, cx);
                cx.notify();
            }
            TrayCommand::Settings => {
                self.show_group(
                    crate::shell::command_groups::MenuGroup::Settings,
                    window,
                    cx,
                );
            }
            TrayCommand::CheckUpdates => self.start_update_check(window, cx),
            TrayCommand::Toggle | TrayCommand::Exit => {}
        }
    }
}

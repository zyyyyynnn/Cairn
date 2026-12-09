// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Window close, tray visibility and process exit.
//!
//! Hiding releases result rows, snippets, menus, journal entries and the service session; showing
//! probes the current query again once the disconnect settles. Recycle Bin rows are rebuilt from
//! the retained local listing instead. Exiting stops the installed service before quitting, and
//! restores the visible window when that stop fails.

use super::{CairnApp, QueryDomain, ResultsDomain, ServiceDomain, WindowLifecycle};
use crate::shell::settings::CloseAction;
use gpui_kit::component::WindowExt as _;
use gpui_kit::gpui::{Context, Window};

async fn settle_session(
    session: cairn_client::ServiceSession,
    cancels: Vec<u64>,
    pending_disconnect: Option<tokio::sync::oneshot::Receiver<()>>,
) {
    if let Some(disconnect) = pending_disconnect {
        let _ = disconnect.await;
    }
    if !cancels.is_empty() {
        let cancel_session = session.clone();
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
        crate::service::ipc_tasks::get_tokio_runtime().spawn(async move {
            for query_id in cancels {
                if let Err(err) = cancel_session.cancel(query_id).await {
                    tracing::warn!("cancel request for query {query_id} failed: {err}");
                }
            }
            let _ = cancel_tx.send(());
        });
        let _ = cancel_rx.await;
    }
    session.disconnect().await;
}

impl QueryDomain {
    pub(crate) fn clear_foreground(&mut self) {
        self.active_session_id = None;
        self.rejection = None;
        self.degraded = None;
    }
}

impl ResultsDomain {
    pub(crate) fn clear_foreground(&mut self) {
        self.table.set_rows(Vec::new(), 0);
        self.summary.clear();
        self.snippet_preview = None;
        self.has_presented_results = false;
        self.column_drag = None;
    }
}

impl ServiceDomain {
    pub(crate) fn clear_foreground(&mut self) {
        self.live_refresh.clear();
        self.journal_entries = Default::default();
        self.content.supersede_load();
        self.property.supersede_load();
        self.journal.supersede_load();
        self.invalidate_probe();
        self.next_sources_generation();
        self.in_flight_sources_refresh = None;
    }
}

impl CairnApp {
    pub(crate) fn request_window_close(&mut self, cx: &mut Context<'_, Self>) {
        match self.settings.close_action {
            CloseAction::MinimizeToTray => self.hide_to_tray(cx),
            CloseAction::Exit => self.request_exit(cx),
        }
    }

    pub(crate) fn hide_to_tray(&mut self, cx: &mut Context<'_, Self>) {
        if self.lifecycle != WindowLifecycle::Visible {
            return;
        }
        self.lifecycle = WindowLifecycle::Hidden;
        self.release_background_state(cx);
        self.window_activation.hide();
        cx.notify();
    }

    pub(crate) fn show_from_tray(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.lifecycle == WindowLifecycle::Exiting {
            return;
        }
        let was_hidden = self.lifecycle == WindowLifecycle::Hidden;
        self.lifecycle = WindowLifecycle::Visible;
        if was_hidden {
            self.refresh_after_background_release(cx);
        }
        let window_activation = self.window_activation.clone();
        window_activation.show();
        window.activate_window();
    }

    fn refresh_after_background_release(&mut self, cx: &mut Context<'_, Self>) {
        if self.location_profile().is_local_listing {
            self.apply_recycle_bin_filter(false, cx);
            return;
        }
        if let Some(disconnect) = self.tray_disconnect.take() {
            let generation = self.tray_disconnect_generation;
            cx.spawn(async move |this, cx| {
                let _ = disconnect.await;
                let _ = this.update(cx, |this, cx| {
                    if this.tray_disconnect_generation == generation
                        && this.lifecycle == WindowLifecycle::Visible
                        && !this.location_profile().is_local_listing
                    {
                        this.check_service_connection(cx);
                    }
                });
            })
            .detach();
        } else {
            self.check_service_connection(cx);
        }
    }

    pub(super) fn release_background_state(&mut self, cx: &mut Context<'_, Self>) {
        self.close_group(cx);
        self.results.rows_scroll.sync.reset_drag();
        self.discard_rename(cx);
        self.query.text_selection_anchor = None;
        self.query.search_input.marked_range = None;
        self.resize_settle_task = None;
        let cancels = self.take_in_flight_query_cancels().unwrap_or_default();
        self.query.clear_foreground();
        self.cancel_background_tabs_on_hide();
        self.results.clear_foreground();
        self.service.clear_foreground();
        self.toast = crate::shell::toast::ToastState::Hidden;
        self.tooltip_suppression.restore();
        self.result_menu_dismiss.take();
        self.tray_disconnect_generation = self.tray_disconnect_generation.wrapping_add(1);

        let (tx, rx) = tokio::sync::oneshot::channel();
        self.tray_disconnect = Some(rx);
        let session = self.service.session.clone();
        cx.spawn(async move |_this, _cx| {
            settle_session(session, cancels, None).await;
            let _ = tx.send(());
        })
        .detach();
    }

    pub(crate) fn request_exit(&mut self, cx: &mut Context<'_, Self>) {
        if self.lifecycle == WindowLifecycle::Exiting {
            return;
        }
        self.lifecycle = WindowLifecycle::Exiting;
        self.stop_index_watch();
        self.close_group(cx);
        let cancels = self.take_in_flight_query_cancels().unwrap_or_default();
        let pending_disconnect = self.tray_disconnect.take();
        let session = self.service.session.clone();
        cx.spawn(async move |this, cx| {
            settle_session(session, cancels, pending_disconnect).await;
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
                this.window_activation.show();
                this.refresh_after_background_release(cx);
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

        if self.lifecycle == WindowLifecycle::Exiting {
            return;
        }

        match command {
            TrayCommand::Toggle => {
                if self.window_activation.is_visible_and_foreground() {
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
            self.close_group(cx);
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
            TrayCommand::CheckUpdates => self.trigger_tray_update_command(cx, window),
            TrayCommand::Toggle | TrayCommand::Exit => {}
        }
    }
}

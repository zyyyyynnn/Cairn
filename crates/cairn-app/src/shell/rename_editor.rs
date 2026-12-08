// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! In-place rename editor: opening on the single selected result, submitting the typed name to
//! the shell, and settling the row and focus when the write answers (UI-05).

use crate::app::{CairnApp, join_row_path};
use crate::shell::commands::RenameSelected;
use crate::shell::os::{BinErrorKind, rename_path};
use crate::shell::rename::{RenameDraft, RenameError};
use fluent_bundle::FluentArgs;
use gpui_kit::gpui::*;

impl CairnApp {
    pub fn rename_selected(
        &mut self,
        _: &RenameSelected,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.rename.in_flight {
            return;
        }
        let Some(ix) = self.rename_target_ix() else {
            return;
        };
        let Some(row) = self.results.table.row(ix) else {
            return;
        };
        let path = join_row_path(&row.path, &row.name);
        let current = row.name.clone();
        let input = self.rename.input.clone();
        if self
            .rename
            .draft
            .as_ref()
            .is_some_and(|draft| draft.path == path)
        {
            input.read(cx).focus_handle(cx).focus(window, cx);
            return;
        }
        if self.rename.draft.take().is_some() {
            self.dismiss_rename_error_toast(cx);
        }
        let draft = RenameDraft::begin(path, current.clone());
        let stem = draft.stem_range();
        input.update(cx, |input, cx| {
            input.set_value(current, window, cx);
            input.set_selected_range(stem, cx);
        });
        self.rename.draft = Some(draft);
        input.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(crate) fn discard_rename(&mut self, cx: &mut Context<'_, Self>) {
        if self.rename.draft.take().is_some() {
            self.dismiss_rename_error_toast(cx);
            self.maybe_schedule_live_refresh(cx);
        }
    }

    pub(crate) fn discard_rename_off_row(&mut self, cx: &mut Context<'_, Self>) {
        let Some(draft_path) = self.rename.draft.as_ref().map(|draft| draft.path.clone()) else {
            return;
        };
        let selected = self
            .rename_target_ix()
            .and_then(|ix| self.results.table.row(ix))
            .map(|row| join_row_path(&row.path, &row.name));
        if selected.as_deref() != Some(draft_path.as_str()) {
            self.discard_rename(cx);
        }
    }

    pub(crate) fn discard_rename_if_row_unloaded(&mut self, cx: &mut Context<'_, Self>) {
        let Some(draft_path) = self.rename.draft.as_ref().map(|draft| draft.path.clone()) else {
            return;
        };
        let listed = self
            .results
            .table
            .loaded_range()
            .filter_map(|ix| self.results.table.row(ix))
            .any(|row| join_row_path(&row.path, &row.name) == draft_path);
        if !listed {
            self.discard_rename(cx);
        }
    }

    pub(crate) fn rename_text_changed(&mut self, cx: &mut Context<'_, Self>) {
        if self.rename.draft.is_none() {
            return;
        }
        let text = self.rename.input.read(cx).value().to_string();
        if let Some(draft) = self.rename.draft.as_mut() {
            draft.set_text(text);
        }
        self.dismiss_rename_error_toast(cx);
        cx.notify();
    }

    pub(crate) fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.rename.draft.take().is_none() {
            return;
        }
        self.dismiss_rename_error_toast(cx);
        self.results.results_focus.focus(window, cx);
        self.maybe_schedule_live_refresh(cx);
        cx.notify();
    }

    pub(crate) fn commit_rename(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.rename.in_flight {
            return;
        }
        let Some(draft) = self.rename.draft.as_mut() else {
            return;
        };
        let text = self.rename.input.read(cx).value().to_string();
        draft.set_text(text);
        let new_name = match draft.commit_candidate() {
            Ok(name) => name,
            Err(error) => {
                self.show_rename_error(error, cx);
                cx.notify();
                return;
            }
        };
        let old_path = draft.path.clone();
        self.rename.in_flight = true;
        cx.notify();

        let thread_path = old_path.clone();
        let thread_name = new_name.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(rename_path(
                std::path::Path::new(&thread_path),
                &thread_name,
            ));
        });
        cx.spawn(async move |this, cx| {
            let outcome = rx.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.rename.in_flight = false;
                match outcome {
                    Ok(Ok(())) => {
                        let editor_open = this.rename.draft.take().is_some();
                        if this.active_location().is_index() {
                            this.results.table.rename_row(&old_path, &new_name);
                        }
                        this.dismiss_rename_error_toast(cx);
                        if editor_open {
                            this.results.results_focus.focus(window, cx);
                        }
                        this.maybe_schedule_live_refresh(cx);
                    }
                    Ok(Err(RenameError::Cancelled)) => {
                        if let Some(draft) = this.rename.draft.as_mut() {
                            draft.fail(RenameError::Cancelled);
                        }
                    }
                    Ok(Err(error)) => {
                        if let Some(draft) = this.rename.draft.as_mut() {
                            draft.fail(error.clone());
                        }
                        this.show_rename_error(error, cx);
                    }
                    Err(_) => {
                        let error = RenameError::Shell {
                            message: "the rename task ended before reporting".to_string(),
                        };
                        if let Some(draft) = this.rename.draft.as_mut() {
                            draft.fail(error.clone());
                        }
                        this.show_rename_error(error, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_rename_error(&mut self, error: RenameError, cx: &mut Context<'_, Self>) {
        if matches!(error, RenameError::Cancelled) {
            return;
        }
        let title = self.i18n.get_text("rename_failed_title");
        let message = self.rename_error_message(&error);
        self.show_error_toast(title, message, cx);
    }

    fn dismiss_rename_error_toast(&mut self, cx: &mut Context<'_, Self>) {
        let title = self.i18n.get_text("rename_failed_title");
        self.dismiss_toast_titled(&title, cx);
    }

    fn rename_error_message(&self, error: &RenameError) -> String {
        match error {
            RenameError::InvalidChar(invalid) => {
                if invalid.is_control() {
                    return self.i18n.get_text("rename_error_control_char");
                }
                let mut args = FluentArgs::new();
                args.set("char", invalid.to_string());
                self.i18n
                    .get_text_with_args("rename_error_invalid_char", &args)
            }
            RenameError::Shell { message } => {
                tracing::warn!("rename failed: {message}");
                self.i18n.get_text(shell_failure_key(message))
            }
            RenameError::Cancelled => String::new(),
            rule => rule
                .message_key()
                .map(|key| self.i18n.get_text(key))
                .unwrap_or_default(),
        }
    }
}

fn shell_failure_key(reason: &str) -> &'static str {
    match BinErrorKind::from_reason(reason) {
        BinErrorKind::AccessDenied => "rename_error_access_denied",
        BinErrorKind::ReadOnly => "rename_error_read_only",
        BinErrorKind::PathTooLong | BinErrorKind::PathTooDeep => "rename_error_path_too_long",
        BinErrorKind::Conflict => "rename_error_target_exists",
        _ => "rename_error_shell",
    }
}

#[cfg(test)]
mod tests {
    use super::shell_failure_key;
    use crate::app::CairnApp;
    use crate::shell::commands::{EscapeQuery, OpenSelected, RenameSelected};
    use gpui_kit::gpui::AppContext as _;

    #[test]
    fn a_shell_refusal_names_a_localized_remedy() {
        for (reason, key) in [
            (
                "PerformOperations: 0x80270021",
                "rename_error_access_denied",
            ),
            (
                "CoCreateInstance(FileOperation): Access is denied. (0x80070005)",
                "rename_error_access_denied",
            ),
            ("PerformOperations: 0x8027003f", "rename_error_read_only"),
            (
                "PerformOperations: 0x80270038",
                "rename_error_path_too_long",
            ),
            (
                "PerformOperations: 0x80270029",
                "rename_error_target_exists",
            ),
            ("something unexpected", "rename_error_shell"),
        ] {
            assert_eq!(shell_failure_key(reason), key, "{reason}");
        }
    }

    fn row(name: &str) -> cairn_protocol::message::FileRowData {
        cairn_protocol::message::FileRowData {
            frn: 0,
            name: name.to_string(),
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
        }
    }

    #[test]
    fn a_rename_request_owns_one_row_and_replaces_another_rows_draft() {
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
                        this.results
                            .table
                            .set_rows(vec![row("a.txt"), row("b.txt")], 2);
                        this.results.table.select_row(0, false);
                        this.rename_selected(&RenameSelected, window, cx);
                        assert_eq!(
                            this.rename.draft.as_ref().map(|draft| draft.path.clone()),
                            Some(r"C:\work\a.txt".to_string())
                        );

                        this.results.table.select_row(1, false);
                        this.rename_selected(&RenameSelected, window, cx);
                        assert_eq!(
                            this.rename.draft.as_ref().map(|draft| draft.path.clone()),
                            Some(r"C:\work\b.txt".to_string())
                        );

                        this.escape_query(&EscapeQuery, window, cx);
                        assert!(this.rename.draft.is_none());

                        this.results.table.select_row(1, false);
                        this.rename_selected(&RenameSelected, window, cx);
                        assert!(this.rename.draft.is_some());
                        this.move_selection(
                            false,
                            false,
                            crate::app::layout::row_height(window),
                            cx,
                        );
                        assert!(this.rename.draft.is_none());

                        this.results.table.select_row(0, false);
                        this.rename_selected(&RenameSelected, window, cx);
                        this.results.table.set_rows(Vec::new(), 0);
                        this.query.search_focus.focus(window, cx);
                        this.open_selected(&OpenSelected, window, cx);
                        assert!(this.rename.draft.is_none());
                    });

                    cx.quit();
                    app
                },
            );
        });
    }
}

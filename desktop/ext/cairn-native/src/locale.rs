// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use cairn_desktop::{
    os::{BinErrorKind, OpenFileError},
    rename::RenameError,
};
use cairn_i18n::i18n::Messages;
use cairn_i18n::locale::system_language;
use fluent_bundle::FluentArgs;
use nsh_core::prelude::*;

thread_local! {
    static MESSAGES: Messages = Messages::from_static(
        include_str!("../../../locales/zh-CN.ftl"),
        include_str!("../../../locales/en-US.ftl"),
    );
}

/// Desktop messages from the application's Fluent catalogs.
#[module]
pub struct Locale;

pub(super) fn rename_message(language: &str, error: &RenameError) -> String {
    let mut args = FluentArgs::new();
    let key = match error {
        RenameError::InvalidChar(c) if c.is_control() => "rename_error_control_char",
        RenameError::InvalidChar(c) => {
            args.set("char", c.to_string());
            "rename_error_invalid_char"
        }
        RenameError::Shell { message } => match BinErrorKind::from_reason(message) {
            BinErrorKind::AccessDenied => "rename_error_access_denied",
            BinErrorKind::ReadOnly => "rename_error_read_only",
            BinErrorKind::PathTooLong | BinErrorKind::PathTooDeep => "rename_error_path_too_long",
            BinErrorKind::Conflict => "rename_error_target_exists",
            _ => "rename_error_shell",
        },
        other => other.message_key().unwrap_or("rename_error_shell"),
    };
    MESSAGES
        .with(|messages| messages.format(language, key, Some(&args)))
        .expect("rename message")
}

pub(super) fn open_message(language: &str, error: &OpenFileError) -> String {
    let key = match error {
        OpenFileError::InvalidPath => "file_open_invalid",
        OpenFileError::NotFound => "file_open_missing",
        OpenFileError::AccessDenied => "file_open_access_denied",
        OpenFileError::Failed(_) => "file_open_failed",
    };
    MESSAGES.with(|messages| {
        messages
            .value(language, key)
            .or_else(|| messages.value("en-US", key))
            .unwrap_or_default()
    })
}

pub(super) fn file_error(language: &str, kind: BinErrorKind, names: &[String]) -> String {
    let key = match kind {
        BinErrorKind::AccessDenied => "bin_error_access_denied",
        BinErrorKind::ReadOnly => "bin_error_read_only",
        BinErrorKind::Conflict => "bin_error_conflict",
        BinErrorKind::PathTooDeep => "bin_error_path_too_deep",
        BinErrorKind::PathTooLong => "bin_error_path_too_long",
        BinErrorKind::MissingItem => "bin_error_missing_item",
        BinErrorKind::OriginalLocation => "bin_error_original_location",
        BinErrorKind::NoItems => "bin_error_no_items",
        BinErrorKind::Generic => "bin_error_generic",
    };
    MESSAGES.with(|messages| {
        let reason = messages
            .value(language, key)
            .expect("file operation message");
        if names.is_empty() {
            return reason;
        }
        let mut args = FluentArgs::new();
        let separator = messages
            .value(language, "bin_list_separator")
            .expect("item separator");
        let mut items = names[..names.len().min(3)].join(&separator);
        if names.len() > 3 {
            args.set("count", (names.len() - 3) as i64);
            items.push_str(
                &messages
                    .format(language, "bin_error_more_items", Some(&args))
                    .expect("item count"),
            );
        }
        args.set("items", items);
        args.set("reason", reason);
        messages
            .format(language, "bin_error_items", Some(&args))
            .expect("failed items")
    })
}

#[module]
impl Locale {
    /// Resolves the Windows display language to a supported catalog.
    pub fn system() -> String {
        system_language().to_owned()
    }

    /// Formats a message with no external arguments.
    pub fn text(language: String, key: String) -> Result<String, String> {
        MESSAGES
            .with(|messages| messages.value(&language, &key))
            .ok_or(key)
    }

    /// Formats the title of a drive health notification.
    pub fn volume_title(
        language: String,
        drive: String,
        issue: crate::index::VolumeIssue,
    ) -> Result<String, String> {
        use crate::index::VolumeIssue;
        let key = match issue {
            VolumeIssue::Offline => "volume_offline_title",
            VolumeIssue::Snapshot => "volume_snapshot_title",
            VolumeIssue::Rebuilding => "volume_rebuilding_title",
        };
        let mut args = FluentArgs::new();
        args.set("drive", drive);
        MESSAGES
            .with(|messages| messages.format(&language, key, Some(&args)))
            .ok_or_else(|| key.to_owned())
    }

    /// Formats the parser's current content term limit.
    pub fn query_limit(language: String) -> Result<String, String> {
        let mut args = FluentArgs::new();
        args.set("limit", cairn_core::syntax::MAX_CONTENT_TERMS as i64);
        MESSAGES
            .with(|messages| messages.format(&language, "query_too_complex_title", Some(&args)))
            .ok_or_else(|| "query_too_complex_title".to_owned())
    }

    /// Names the selected file or the exact number of files being deleted.
    pub fn delete_title(
        language: String,
        permanent: bool,
        name: String,
        count: u32,
    ) -> Result<String, String> {
        let key = match (permanent, count) {
            (true, 1) => "recycle_bin_delete_confirm_title",
            (true, _) => "recycle_bin_delete_confirm_title_many",
            (false, 1) => "delete_confirm_title",
            (false, _) => "delete_confirm_title_many",
        };
        let mut args = FluentArgs::new();
        args.set("name", name);
        args.set("count", count);
        MESSAGES
            .with(|messages| messages.format(&language, key, Some(&args)))
            .ok_or_else(|| key.to_owned())
    }

    /// Formats the journal's retained entry count and memory usage.
    pub fn journal_summary(
        language: String,
        count: String,
        size: String,
    ) -> Result<String, String> {
        let mut args = FluentArgs::new();
        args.set("count", count);
        args.set("size", size);
        MESSAGES
            .with(|messages| {
                messages.format(&language, "journal_dialog_status_summary", Some(&args))
            })
            .ok_or_else(|| "journal_dialog_status_summary".to_owned())
    }

    /// Formats the localized result count in the status bar.
    pub fn result_count(
        language: String,
        count: u32,
        size: Option<String>,
    ) -> Result<String, String> {
        let mut args = FluentArgs::new();
        args.set("count", count);
        args.set("count_text", cairn_core::format_count(count as usize));
        let key = if let Some(size) = size {
            args.set("size", size);
            "status_objects_summary"
        } else {
            "status_objects_count"
        };
        MESSAGES
            .with(|messages| messages.format(&language, key, Some(&args)))
            .ok_or_else(|| key.to_owned())
    }

    /// Formats the complete selection independently of the visible page.
    pub fn selected_count(language: String, count: u32) -> Result<String, String> {
        let mut args = FluentArgs::new();
        args.set("count", count);
        args.set("count_text", cairn_core::format_count(count as usize));
        MESSAGES
            .with(|messages| messages.format(&language, "status_selected_count", Some(&args)))
            .ok_or_else(|| "status_selected_count".to_owned())
    }

    /// Formats the number of loaded rows included in a capped selection.
    pub fn selection_limit(language: String, count: u32) -> Result<String, String> {
        let mut args = FluentArgs::new();
        args.set("count", count);
        args.set("count_text", cairn_core::format_count(count as usize));
        MESSAGES
            .with(|messages| messages.format(&language, "selection_limit_message", Some(&args)))
            .ok_or_else(|| "selection_limit_message".to_owned())
    }

    /// Formats the reveal-limit notice with the folder count and the cap.
    pub fn reveal_limit(language: String, count: u32, limit: u32) -> Result<String, String> {
        let mut args = FluentArgs::new();
        args.set("count", count);
        args.set("limit", limit);
        MESSAGES
            .with(|messages| messages.format(&language, "reveal_limit_message", Some(&args)))
            .ok_or_else(|| "reveal_limit_message".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::Locale;
    use crate::index::VolumeIssue;

    #[test]
    fn volume_notices_name_the_drive_and_describe_the_recovery() {
        for language in ["zh-CN", "en-US"] {
            for (issue, name) in [
                (VolumeIssue::Offline, "offline"),
                (VolumeIssue::Snapshot, "snapshot"),
                (VolumeIssue::Rebuilding, "rebuilding"),
            ] {
                let title = Locale::volume_title(language.into(), "D:".into(), issue).unwrap();
                assert!(title.contains("D:"), "{title}");
                let body = Locale::text(language.into(), format!("volume_{name}_body")).unwrap();
                assert!(!body.is_empty());
            }
        }
    }

    #[test]
    fn deletion_names_the_target_and_rename_errors_name_the_invalid_character() {
        for language in ["zh-CN", "en-US"] {
            for permanent in [true, false] {
                let title = |count| {
                    Locale::delete_title(language.into(), permanent, "demo.txt".into(), count)
                        .unwrap()
                };
                assert!(title(1).contains("demo.txt"));
                assert!(title(3).contains('3'));
                assert!(!title(3).contains("demo.txt"));
            }
            assert!(
                super::rename_message(
                    language,
                    &cairn_desktop::rename::RenameError::InvalidChar('?')
                )
                .contains('?')
            );
        }
    }

    #[test]
    fn selection_and_file_errors_use_the_display_language() {
        let selected = |count| {
            Locale::selected_count("en-US".into(), count)
                .unwrap()
                .replace(['\u{2068}', '\u{2069}'], "")
        };
        assert_eq!(selected(1), "1 item selected");
        assert_eq!(selected(2), "2 items selected");
        for (language, names) in [("zh-CN", "a.txt、b.txt"), ("en-US", "a.txt, b.txt")] {
            let message = super::file_error(
                language,
                super::BinErrorKind::Conflict,
                &["a.txt".into(), "b.txt".into()],
            );
            assert!(message.contains(names), "{message}");
        }
    }

    #[test]
    fn open_failures_use_localized_messages_without_raw_details() {
        use cairn_desktop::os::OpenFileError;
        for language in ["zh-CN", "en-US"] {
            for (error, key) in [
                (OpenFileError::InvalidPath, "file_open_invalid"),
                (OpenFileError::NotFound, "file_open_missing"),
                (OpenFileError::AccessDenied, "file_open_access_denied"),
                (
                    OpenFileError::Failed("detail-secret-9f3a".into()),
                    "file_open_failed",
                ),
            ] {
                let expected = Locale::text(language.into(), key.into()).unwrap();
                let message = super::open_message(language, &error);
                assert_eq!(message, expected);
                assert!(!message.contains("detail-secret-9f3a"), "{message}");
            }
        }
        assert_ne!(
            super::open_message("zh-CN", &OpenFileError::NotFound),
            super::open_message("en-US", &OpenFileError::NotFound)
        );
    }

    #[test]
    fn limit_notices_format_the_supplied_counts() {
        let selection = Locale::selection_limit("en-US".into(), 1_000).unwrap();
        assert!(selection.contains("1,000"), "{selection}");
        let reveal = Locale::reveal_limit("en-US".into(), 9, 8).unwrap();
        assert!(reveal.contains('9') && reveal.contains('8'), "{reveal}");
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

//! Filename validation for in-place renames.

pub const MAX_NAME_UTF16_UNITS: usize = 255;

const INVALID_CHARS: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

const RESERVED_STEMS: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenameError {
    Empty,
    Unchanged,
    InvalidChar(char),
    TrailingDotOrSpace,
    ReservedName,
    TooLong,
    TargetExists,
    Cancelled,
    Shell { message: String },
}

impl RenameError {
    pub fn message_key(&self) -> Option<&'static str> {
        match self {
            Self::Empty => Some("rename_error_empty"),
            Self::Unchanged => Some("rename_error_unchanged"),
            Self::InvalidChar(_) => Some("rename_error_invalid_char"),
            Self::TrailingDotOrSpace => Some("rename_error_trailing_dot_or_space"),
            Self::ReservedName => Some("rename_error_reserved"),
            Self::TooLong => Some("rename_error_too_long"),
            Self::TargetExists => Some("rename_error_target_exists"),
            Self::Cancelled | Self::Shell { .. } => None,
        }
    }
}

/// Validates one Windows filename component and returns it as typed.
pub fn validate_name(current: &str, proposed: &str) -> Result<String, RenameError> {
    if proposed.chars().all(char::is_whitespace) {
        return Err(RenameError::Empty);
    }
    if proposed == current {
        return Err(RenameError::Unchanged);
    }
    if let Some(invalid) = proposed
        .chars()
        .find(|ch| INVALID_CHARS.contains(ch) || ch.is_control())
    {
        return Err(RenameError::InvalidChar(invalid));
    }
    if proposed.ends_with('.') || proposed.ends_with(' ') {
        return Err(RenameError::TrailingDotOrSpace);
    }
    let stem = proposed.split('.').next().unwrap_or(proposed);
    if RESERVED_STEMS
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
    {
        return Err(RenameError::ReservedName);
    }
    if proposed.encode_utf16().count() > MAX_NAME_UTF16_UNITS {
        return Err(RenameError::TooLong);
    }
    Ok(proposed.to_string())
}

#[cfg(test)]
mod tests {
    use super::{MAX_NAME_UTF16_UNITS, RenameError, validate_name};

    #[test]
    fn a_name_must_differ_from_the_one_it_replaces() {
        assert_eq!(
            validate_name("notes.txt", "notes.txt"),
            Err(RenameError::Unchanged)
        );
        assert_eq!(
            validate_name("notes.txt", "NOTES.txt"),
            Ok("NOTES.txt".to_string()),
            "a case-only rename changes the displayed name"
        );
    }

    #[test]
    fn empty_and_whitespace_only_names_are_rejected() {
        for current in ["notes.txt", ""] {
            assert_eq!(validate_name(current, ""), Err(RenameError::Empty));
            assert_eq!(validate_name(current, "   "), Err(RenameError::Empty));
            assert_eq!(
                validate_name(current, "\t \u{3000}"),
                Err(RenameError::Empty)
            );
        }
    }

    #[test]
    fn windows_forbidden_characters_are_named() {
        for (proposed, invalid) in [
            ("a<b.txt", '<'),
            ("a>b.txt", '>'),
            ("a:b.txt", ':'),
            ("a\"b.txt", '"'),
            ("a/b.txt", '/'),
            ("a\\b.txt", '\\'),
            ("a|b.txt", '|'),
            ("a?b.txt", '?'),
            ("a*b.txt", '*'),
            ("a\u{7}b.txt", '\u{7}'),
        ] {
            assert_eq!(
                validate_name("notes.txt", proposed),
                Err(RenameError::InvalidChar(invalid)),
                "{proposed}"
            );
        }
    }

    #[test]
    fn a_trailing_dot_or_space_is_rejected() {
        assert_eq!(
            validate_name("notes.txt", "report."),
            Err(RenameError::TrailingDotOrSpace)
        );
        assert_eq!(
            validate_name("notes.txt", "report "),
            Err(RenameError::TrailingDotOrSpace)
        );
        assert_eq!(
            validate_name("notes.txt", "report. "),
            Err(RenameError::TrailingDotOrSpace)
        );
        assert_eq!(
            validate_name("notes.txt", "report.v2"),
            Ok("report.v2".to_string())
        );
    }

    #[test]
    fn windows_device_names_are_reserved_at_any_case_and_extension() {
        for proposed in [
            "CON",
            "con",
            "Con.TXT",
            "PRN.log",
            "aux",
            "Nul.tar.gz",
            "COM1",
            "com9.txt",
            "LPT1",
            "lpt9.log",
        ] {
            assert_eq!(
                validate_name("notes.txt", proposed),
                Err(RenameError::ReservedName),
                "{proposed}"
            );
        }
        for legal in ["CONSOLE.txt", "COM0.txt", "LPT10.txt", "my.CON.txt"] {
            assert_eq!(
                validate_name("notes.txt", legal),
                Ok(legal.to_string()),
                "{legal}"
            );
        }
    }

    #[test]
    fn the_limit_counts_utf16_units() {
        let at_limit = "a".repeat(MAX_NAME_UTF16_UNITS);
        assert_eq!(validate_name("notes.txt", &at_limit), Ok(at_limit.clone()));
        let over_limit = "a".repeat(MAX_NAME_UTF16_UNITS + 1);
        assert_eq!(
            validate_name("notes.txt", &over_limit),
            Err(RenameError::TooLong)
        );
        let wide = "文".repeat(MAX_NAME_UTF16_UNITS + 1);
        assert_eq!(
            validate_name("notes.txt", &wide),
            Err(RenameError::TooLong),
            "one CJK character occupies one UTF-16 unit, but the byte length would lie"
        );
    }

    #[test]
    fn a_legal_name_is_returned_exactly_as_typed() {
        assert_eq!(
            validate_name("notes.txt", " report "),
            Err(RenameError::TrailingDotOrSpace),
            "the editor's own text is not trimmed into legality"
        );
        assert_eq!(
            validate_name("notes.txt", " leading space.txt"),
            Ok(" leading space.txt".to_string())
        );
        assert_eq!(
            validate_name("notes.txt", "文档 (1).md"),
            Ok("文档 (1).md".to_string())
        );
    }

    #[test]
    fn every_rejection_names_the_message_that_explains_it() {
        for error in [
            RenameError::Empty,
            RenameError::Unchanged,
            RenameError::InvalidChar('*'),
            RenameError::TrailingDotOrSpace,
            RenameError::ReservedName,
            RenameError::TooLong,
            RenameError::TargetExists,
        ] {
            assert!(
                error.message_key().is_some(),
                "{error:?} has no message to show beside the editor"
            );
        }
        assert_eq!(
            RenameError::Cancelled.message_key(),
            None,
            "a dismissed operation is not a failure to explain"
        );
        assert_eq!(
            RenameError::Shell {
                message: "access denied".to_string()
            }
            .message_key(),
            None,
            "a shell refusal is classified into its own remedy"
        );
    }
}

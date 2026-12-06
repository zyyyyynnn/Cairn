// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Changelog governance gate: requires a root `CHANGELOG.md` with `## Unreleased` at the top,
//! canonical `###` category names in fixed order, no `#<num>` PR/Issue references, and MSI-valid
//! `## [X.Y.Z] - YYYY-MM-DD` release headers in strictly descending order.

use std::fs;
use std::path::Path;

use xtask::versioning::msi_version;

const CHANGELOG_FILE: &str = "CHANGELOG.md";

const CATEGORIES: &[&str] = &[
    "Breaking changes",
    "Notable changes",
    "New features",
    "Improvements",
    "Performance improvements",
    "Bug fixes",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum SectionKind {
    Unreleased,
    Release,
}

struct SectionState {
    kind: SectionKind,
    label: String,
    last_category: Option<usize>,
    category_entries: usize,
    section_entries: usize,
}

impl SectionState {
    fn new(kind: SectionKind, label: String) -> Self {
        Self {
            kind,
            label,
            last_category: None,
            category_entries: 0,
            section_entries: 0,
        }
    }

    fn finish_category(&self, line_no: usize, violations: &mut Vec<String>) {
        if let Some(cat_idx) = self.last_category
            && self.category_entries == 0
        {
            violations.push(format!(
                "{CHANGELOG_FILE}:{line_no}: category `### {}` under `{}` has no entries",
                CATEGORIES[cat_idx], self.label
            ));
        }
    }

    fn finish_section(&self, line_no: usize, violations: &mut Vec<String>) {
        self.finish_category(line_no, violations);
        if self.kind == SectionKind::Release && self.section_entries == 0 {
            violations.push(format!(
                "{CHANGELOG_FILE}:{line_no}: released section `{}` has no entries",
                self.label
            ));
        }
    }
}

pub(crate) fn check_changelog(workspace: &Path) -> Result<(), String> {
    let summary = check_changelog_summary(workspace)?;
    xtask::output::print_gate_pass(xtask::output::OutputMode::from_env(), "changelog", &summary);
    Ok(())
}

pub(crate) fn check_changelog_summary(workspace: &Path) -> Result<String, String> {
    let path = workspace.join(CHANGELOG_FILE);
    if !path.is_file() {
        return Err(format!(
            "missing required `{CHANGELOG_FILE}` at workspace root"
        ));
    }
    let text = fs::read_to_string(&path)
        .map_err(|err| format!("{CHANGELOG_FILE}: could not read file: {err}"))?;
    let releases = validate_changelog_text(&text)?;
    Ok(format!(
        "{releases} released {} valid",
        xtask::output::plural(releases, "section", "sections")
    ))
}

pub(crate) fn validate_changelog_text(text: &str) -> Result<usize, String> {
    let mut violations = Vec::new();
    let mut saw_unreleased = false;
    let mut current: Option<SectionState> = None;
    let mut prev_version: Option<(u32, u32, u32)> = None;
    let mut releases = 0usize;
    let mut last_line = 0usize;

    for (idx, raw_line) in text.lines().enumerate() {
        let line_no = idx + 1;
        last_line = line_no;
        let line = raw_line.trim_end_matches('\r');

        if has_issue_or_pr_ref(line) {
            violations.push(format!(
                "{CHANGELOG_FILE}:{line_no}: PR/Issue reference (`#<number>`) is forbidden in changelog entries"
            ));
        }

        if let Some((level, title)) = parse_heading(line) {
            match level {
                1 => {
                    if current.is_some() {
                        violations.push(format!(
                            "{CHANGELOG_FILE}:{line_no}: top-level `#` heading is only allowed before `## Unreleased`"
                        ));
                    }
                }
                2 => {
                    if let Some(prev) = current.take() {
                        prev.finish_section(line_no, &mut violations);
                    }
                    if title == "Unreleased" {
                        if saw_unreleased {
                            violations.push(format!(
                                "{CHANGELOG_FILE}:{line_no}: duplicate `## Unreleased` section"
                            ));
                        } else if releases > 0 {
                            violations.push(format!(
                                "{CHANGELOG_FILE}:{line_no}: `## Unreleased` must be the first `##` section"
                            ));
                        }
                        saw_unreleased = true;
                        current = Some(SectionState::new(
                            SectionKind::Unreleased,
                            "## Unreleased".to_string(),
                        ));
                    } else {
                        if !saw_unreleased {
                            violations.push(format!(
                                "{CHANGELOG_FILE}:{line_no}: `## Unreleased` must appear before `## {title}`"
                            ));
                        }
                        match parse_release_heading(title) {
                            Ok(parsed_version) => {
                                if let Some(prev) = prev_version
                                    && parsed_version >= prev
                                {
                                    violations.push(format!(
                                        "{CHANGELOG_FILE}:{line_no}: release `## {title}` must be strictly older than previous release"
                                    ));
                                }
                                prev_version = Some(parsed_version);
                            }
                            Err(msg) => {
                                violations.push(format!("{CHANGELOG_FILE}:{line_no}: {msg}"));
                            }
                        }
                        releases += 1;
                        current = Some(SectionState::new(
                            SectionKind::Release,
                            format!("## {title}"),
                        ));
                    }
                }
                3 => {
                    let Some(section) = current.as_mut() else {
                        violations.push(format!(
                            "{CHANGELOG_FILE}:{line_no}: category `### {title}` must appear inside a `##` section"
                        ));
                        continue;
                    };
                    section.finish_category(line_no, &mut violations);
                    let Some(cat_idx) = CATEGORIES.iter().position(|&cat| cat == title) else {
                        violations.push(format!(
                            "{CHANGELOG_FILE}:{line_no}: unknown category `### {title}` (allowed: {})",
                            CATEGORIES.join(", ")
                        ));
                        section.last_category = None;
                        section.category_entries = 0;
                        continue;
                    };
                    if let Some(prev_idx) = section.last_category {
                        if cat_idx == prev_idx {
                            violations.push(format!(
                                "{CHANGELOG_FILE}:{line_no}: duplicate category `### {title}` under `{}`",
                                section.label
                            ));
                        } else if cat_idx < prev_idx {
                            violations.push(format!(
                                "{CHANGELOG_FILE}:{line_no}: category `### {title}` is out of order after `### {}`",
                                CATEGORIES[prev_idx]
                            ));
                        }
                    }
                    section.last_category = Some(cat_idx);
                    section.category_entries = 0;
                }
                _ => {
                    violations.push(format!(
                        "{CHANGELOG_FILE}:{line_no}: heading level {level} (`{line}`) is not allowed"
                    ));
                }
            }
            continue;
        }

        if line.trim_start().starts_with('#') {
            violations.push(format!(
                "{CHANGELOG_FILE}:{line_no}: malformed markdown heading `{line}`"
            ));
            continue;
        }

        if line.trim().is_empty() {
            continue;
        }

        let Some(section) = current.as_mut() else {
            continue;
        };

        if let Some(entry) = line.strip_prefix("- ") {
            if entry.trim().is_empty() {
                violations.push(format!(
                    "{CHANGELOG_FILE}:{line_no}: empty changelog bullet"
                ));
                continue;
            }
            if section.last_category.is_none() {
                violations.push(format!(
                    "{CHANGELOG_FILE}:{line_no}: entry under `{}` must belong to a `###` category",
                    section.label
                ));
                continue;
            }
            section.category_entries += 1;
            section.section_entries += 1;
        } else if line.starts_with("  ") && section.category_entries > 0 {
            continue;
        } else {
            violations.push(format!(
                "{CHANGELOG_FILE}:{line_no}: unexpected line outside bullet list under `{}`",
                section.label
            ));
        }
    }

    if let Some(last) = current {
        last.finish_section(last_line.max(1), &mut violations);
    }

    if !saw_unreleased {
        violations.push(format!(
            "{CHANGELOG_FILE}: missing required `## Unreleased` section"
        ));
    }

    if !violations.is_empty() {
        return Err(format!(
            "{} changelog violation(s):\n  {}",
            violations.len(),
            violations.join("\n  ")
        ));
    }

    Ok(releases)
}

fn parse_heading(line: &str) -> Option<(usize, &str)> {
    let trimmed = line.trim_end();
    if !trimmed.starts_with('#') {
        return None;
    }
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    let rest = &trimmed[hashes..];
    let after_space = rest.strip_prefix(' ')?;
    let title = after_space.trim();
    (!title.is_empty()).then_some((hashes, title))
}

fn parse_release_heading(title: &str) -> Result<(u32, u32, u32), String> {
    let Some(rest) = title.strip_prefix('[') else {
        return Err(format!(
            "release heading `## {title}` must follow `## [X.Y.Z] - YYYY-MM-DD`"
        ));
    };
    let Some((version, after_bracket)) = rest.split_once(']') else {
        return Err(format!(
            "release heading `## {title}` is missing closing `]`"
        ));
    };
    msi_version(version)?;
    let Some(date) = after_bracket.strip_prefix(" - ") else {
        return Err(format!(
            "release heading `## {title}` must use ` - YYYY-MM-DD` after `]`"
        ));
    };
    if !is_valid_iso_date(date) {
        return Err(format!(
            "release heading `## {title}` has invalid date `{date}` (expected `YYYY-MM-DD`)"
        ));
    }
    let parts: Vec<u32> = version
        .split('.')
        .map(|part| part.parse::<u32>().expect("msi_version validated digits"))
        .collect();
    Ok((parts[0], parts[1], parts[2]))
}

fn is_valid_iso_date(date: &str) -> bool {
    let bytes = date.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        date[0..4].parse::<u32>(),
        date[5..7].parse::<u32>(),
        date[8..10].parse::<u32>(),
    ) else {
        return false;
    };
    if year < 1970 || !(1..=12).contains(&month) {
        return false;
    }
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=max_day).contains(&day)
}

fn has_issue_or_pr_ref(line: &str) -> bool {
    let bytes = line.as_bytes();
    for (idx, &byte) in bytes.iter().enumerate() {
        if byte != b'#' {
            continue;
        }
        let prev_ok = idx == 0
            || line[..idx]
                .chars()
                .next_back()
                .is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '&');
        let next_is_digit = bytes.get(idx + 1).is_some_and(u8::is_ascii_digit);
        if prev_ok && next_is_digit {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ver(major: u32, minor: u32, patch: u32) -> String {
        format!("{major}.{minor}.{patch}")
    }

    #[test]
    fn valid_empty_unreleased_and_ordered_releases_pass() {
        let v_new = ver(1, 2, 4);
        let v_old = ver(1, 2, 3);
        let doc = format!(
            "\
# Changelog

All notable user-facing changes to Cairn are documented in this file.

## Unreleased

## [{v_new}] - 2026-12-06

### Breaking changes

- Remove legacy CLI flag.

### Notable changes

- Cairn now registers folder sources automatically.

### New features

- Add export filtering.

### Improvements

- Clarify tray status messages.

### Performance improvements

- Speed up wildcard matching.

### Bug fixes

- Tray menu no longer stays disabled after a failed update check.

## [{v_old}] - 2026-12-05

### New features

- Add initial NTFS indexing and desktop search.
"
        );
        let releases = validate_changelog_text(&doc).expect("valid changelog passes");
        assert_eq!(releases, 2);
    }

    #[test]
    fn populated_unreleased_with_multiline_bullet_passes() {
        let v_old = ver(1, 2, 3);
        let doc = format!(
            "\
# Changelog

## Unreleased

### Breaking changes

- Remove old option.
  Migrate by selecting the replacement setting in Preferences.

## [{v_old}] - 2026-12-05

### New features

- Add desktop search.
"
        );
        let releases = validate_changelog_text(&doc).expect("multiline bullet passes");
        assert_eq!(releases, 1);
    }

    #[test]
    fn missing_changelog_or_unreleased_fails() {
        let temp = tempfile::tempdir().expect("tempdir");
        let missing = check_changelog(temp.path()).expect_err("missing file fails");
        assert!(missing.contains("missing required"), "{missing}");

        let v = ver(1, 2, 3);
        let no_unreleased =
            format!("# Changelog\n\n## [{v}] - 2026-12-05\n\n### New features\n\n- Add search.\n");
        let err = validate_changelog_text(&no_unreleased).expect_err("missing unreleased fails");
        assert!(err.contains("Unreleased"), "{err}");
    }

    #[test]
    fn unreleased_not_first_or_duplicated_fails() {
        let v = ver(1, 2, 3);
        let out_of_order = format!(
            "\
# Changelog

## [{v}] - 2026-12-05

### New features

- Add search.

## Unreleased
"
        );
        let err =
            validate_changelog_text(&out_of_order).expect_err("unreleased after release fails");
        assert!(err.contains("first"), "{err}");

        let dup = "# Changelog\n\n## Unreleased\n\n## Unreleased\n";
        let err = validate_changelog_text(dup).expect_err("duplicate unreleased fails");
        assert!(err.contains("duplicate `## Unreleased`"), "{err}");
    }

    #[test]
    fn unknown_out_of_order_duplicate_or_empty_categories_fail() {
        let unknown = "\
# Changelog

## Unreleased

### Chores

- Clean up code.
";
        let err = validate_changelog_text(unknown).expect_err("unknown category fails");
        assert!(err.contains("unknown category"), "{err}");

        let bad_order = "\
# Changelog

## Unreleased

### Bug fixes

- Search no longer crashes.

### New features

- Add filter.
";
        let err = validate_changelog_text(bad_order).expect_err("out of order fails");
        assert!(err.contains("out of order"), "{err}");

        let duplicate = "\
# Changelog

## Unreleased

### New features

- Add A.

### New features

- Add B.
";
        let err = validate_changelog_text(duplicate).expect_err("duplicate category fails");
        assert!(err.contains("duplicate category"), "{err}");

        let empty_cat = "\
# Changelog

## Unreleased

### New features

### Bug fixes

- Search now works.
";
        let err = validate_changelog_text(empty_cat).expect_err("empty category fails");
        assert!(err.contains("has no entries"), "{err}");
    }

    #[test]
    fn pr_and_issue_references_are_rejected() {
        for bad in [
            "- Add search (#113).\n",
            "- Fix crash from PR #42.\n",
            "- Resolve #9.\n",
        ] {
            let doc = format!("# Changelog\n\n## Unreleased\n\n### New features\n\n{bad}");
            let err = validate_changelog_text(&doc).expect_err(bad);
            assert!(err.contains("PR/Issue reference"), "{bad}: {err}");
        }
    }

    #[test]
    fn invalid_release_versions_dates_and_ordering_fail() {
        let v_valid = ver(1, 2, 3);
        let v_newer = ver(1, 2, 4);
        for header in [
            format!("## [{v_valid}-beta.1] - 2026-12-05"),
            "## [1.2] - 2026-12-05".to_string(),
            "## [01.0.0] - 2026-12-05".to_string(),
            "## [256.0.0] - 2026-12-05".to_string(),
            "## [1.2.70000] - 2026-12-05".to_string(),
            format!("## [{v_valid}] - TBD"),
            format!("## [{v_valid}] - 2026-02-29"),
            format!("## {v_valid} - 2026-12-05"),
        ] {
            let doc = format!(
                "# Changelog\n\n## Unreleased\n\n{header}\n\n### New features\n\n- Add x.\n"
            );
            let err = validate_changelog_text(&doc).expect_err(&header);
            assert!(err.contains("changelog violation"), "{header}: {err}");
        }

        let inverted = format!(
            "\
# Changelog

## Unreleased

## [{v_valid}] - 2026-12-05

### New features

- Add first.

## [{v_newer}] - 2026-12-06

### New features

- Add second.
"
        );
        let err = validate_changelog_text(&inverted).expect_err("ascending order fails");
        assert!(err.contains("strictly older"), "{err}");
    }

    #[test]
    fn empty_release_and_uncategorized_entries_fail() {
        let v = ver(1, 2, 3);
        let empty_release = format!("# Changelog\n\n## Unreleased\n\n## [{v}] - 2026-12-05\n");
        let err = validate_changelog_text(&empty_release).expect_err("empty release fails");
        assert!(err.contains("has no entries"), "{err}");

        let uncategorized = "# Changelog\n\n## Unreleased\n\n- Missing heading.\n";
        let err = validate_changelog_text(uncategorized).expect_err("uncategorized bullet fails");
        assert!(err.contains("must belong to a `###` category"), "{err}");
    }
}

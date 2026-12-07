// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! What one exclusion rule means, and how a path answers it (IDX-09).
//!
//! A rule is read once and then answers two questions: does this whole path fall under it, and
//! does this single path segment fall under it. Both answers come from the same rule, so the
//! fast path that decides a whole volume and the full-path check that decides one match cannot
//! disagree about what a rule excludes.

use cairn_core::engine::glob_match;
use cairn_core::path_cache::{canonical_path, lexical_normalize_path};

fn fold_path(text: &str) -> String {
    text.replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}
use std::path::{Path, PathBuf};

fn folded_forms(path: &Path) -> Vec<String> {
    let lexical = fold_path(&lexical_normalize_path(path).to_string_lossy());
    let canonical = fold_path(&canonical_path(path).to_string_lossy());
    let mut forms = vec![lexical];
    if canonical != forms[0] {
        forms.push(canonical);
    }
    forms
}

fn fold_candidate_spelling(text: String) -> String {
    let has_dot_segment = text
        .split('\\')
        .any(|segment| segment == "." || segment == "..");
    let has_repeated_separator = text.contains("\\\\");
    let has_trailing_separator = text.ends_with('\\') && !text.ends_with(":\\");
    if !has_dot_segment && !has_repeated_separator && !has_trailing_separator {
        return text;
    }
    lexical_normalize_path(Path::new(&text))
        .to_string_lossy()
        .replace('/', "\\")
}

/// One exclusion rule, read from the configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExclusionRule {
    /// A sequence of path segments, e.g. `node_modules` or `target\debug`. A path falls under
    /// the rule when it contains that sequence of segments at a segment boundary: `C:\proj\
    /// node_modules` is excluded by `node_modules`, and `C:\proj\node_modules_cache` is not.
    /// Candidates are dot-segment folded before matching, so write segment rules in folded form.
    Segments(Vec<String>),
    /// A pattern, e.g. `*.tmp`. Matched case-insensitively against the dot-folded candidate path.
    Glob(String),
    /// A drive-qualified prefix, e.g. `C:\Users`. A path falls under it when it starts with the
    /// prefix at a segment boundary. Both the lexical-normalized spelling and the canonical
    /// spelling are stored at parse time, so a rule matches candidates in either of the rule
    /// input's own spellings: as written (short-name or junction alias) and canonical. Spellings
    /// produced by other aliases of the same directory are not enumerated, and neither are mixed
    /// spellings (canonical ancestors with a lexical leaf, or the reverse); production candidates
    /// are built in a single spelling end to end. Drive-relative spellings (for example `C:..\x`)
    /// are rejected at parse time and exclude nothing. A junction leaf recorded under a folder root
    /// keeps its own name instead of its target form, so a rule written with the leaf's target
    /// path does not exclude that leaf record; a junction subtree is never descended into in any
    /// case, so this affects only the leaf record's visibility.
    AbsolutePrefix(Vec<String>),
}

impl ExclusionRule {
    /// Reads one rule. An empty rule excludes nothing and has no rule to ask.
    pub fn parse(rule: &str) -> Option<Self> {
        let trimmed = rule.trim();
        if trimmed.is_empty() {
            return None;
        }
        let normalized = trimmed.replace('/', "\\");
        if normalized.contains('*') || normalized.contains('?') {
            return Some(ExclusionRule::Glob(normalized));
        }
        let cleaned = normalized.trim_end_matches('\\');
        if cleaned.is_empty() {
            return None;
        }
        if cleaned.len() >= 2 && cleaned.as_bytes()[1] == b':' {
            if cleaned.len() > 2 && cleaned.as_bytes()[2] != b'\\' {
                return None;
            }
            return Some(ExclusionRule::AbsolutePrefix(folded_forms(
                std::path::Path::new(&cleaned),
            )));
        }
        let segments: Vec<String> = cleaned
            .split('\\')
            .filter(|segment| !segment.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
        if segments.is_empty() {
            return None;
        }
        Some(ExclusionRule::Segments(segments))
    }

    /// The one segment this rule matches, when it matches exactly one.
    ///
    /// A rule that matches several segments, a pattern or an absolute prefix cannot be decided
    /// from a name alone, so the fast path only accepts the short ones.
    pub fn single_segment(&self) -> Option<&str> {
        match self {
            ExclusionRule::Segments(segments) if segments.len() == 1 => Some(&segments[0]),
            _ => None,
        }
    }

    /// Whether a whole path falls under this rule.
    pub fn excludes_path(&self, path: &ExclusionPath) -> bool {
        match self {
            ExclusionRule::Glob(pattern) => {
                glob_match(pattern, &path.normalized, false)
                    || glob_match(
                        &format!(r"**\{}", pattern.trim_start_matches(r"**\")),
                        &path.normalized,
                        false,
                    )
            }
            ExclusionRule::AbsolutePrefix(prefixes) => prefixes.iter().any(|prefix| {
                path.lower == *prefix
                    || (path.lower.starts_with(prefix.as_str())
                        && (prefix.ends_with('\\')
                            || path.lower.as_bytes().get(prefix.len()) == Some(&b'\\')))
            }),
            ExclusionRule::Segments(segments) => path.contains_segments(segments),
        }
    }
}

/// A path, prepared once so every rule reads it the same way.
#[derive(Clone, Debug)]
pub struct ExclusionPath {
    normalized: String,
    lower: String,
}

impl ExclusionPath {
    /// Prepares a path for the rules to read.
    pub fn new(path: &str) -> Self {
        let normalized = fold_candidate_spelling(path.replace('/', "\\"));
        let lower = normalized.to_ascii_lowercase();
        Self { normalized, lower }
    }

    fn contains_segments(&self, segments: &[String]) -> bool {
        let path_segments: Vec<&str> = self.lower.split('\\').filter(|s| !s.is_empty()).collect();
        if segments.len() > path_segments.len() {
            return false;
        }
        path_segments.windows(segments.len()).any(|window| {
            window
                .iter()
                .zip(segments)
                .all(|(part, want)| *part == want.as_str())
        })
    }
}

/// The whole rule set, read once and then asked about many paths.
#[derive(Clone, Debug, Default)]
pub struct ExclusionRules {
    rules: Vec<ExclusionRule>,
}

impl ExclusionRules {
    /// Reads every rule of a configuration. An empty rule is skipped: it excludes nothing.
    pub fn parse(rules: &[String]) -> Self {
        Self {
            rules: rules
                .iter()
                .filter_map(|rule| ExclusionRule::parse(rule))
                .collect(),
        }
    }

    pub fn uses_full_path(rules: &[String]) -> bool {
        for rule in rules {
            let trimmed = rule.trim();
            if trimmed.is_empty() {
                continue;
            }
            let cleaned = trimmed.trim_end_matches(['\\', '/']);
            if cleaned.is_empty() {
                continue;
            }
            if trimmed.contains('*') || trimmed.contains('?') {
                return true;
            }
            if cleaned.len() >= 2 && cleaned.as_bytes()[1] == b':' {
                if cleaned.len() > 2 && !matches!(cleaned.as_bytes()[2], b'\\' | b'/') {
                    continue;
                }
                return true;
            }
            let segments = cleaned
                .split(['\\', '/'])
                .filter(|segment| !segment.is_empty())
                .count();
            if segments != 1 {
                return true;
            }
        }
        false
    }

    /// Whether the rule set excludes nothing at all.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Whether a path falls under any rule.
    pub fn excludes(&self, path: &ExclusionPath) -> bool {
        self.rules.iter().any(|rule| rule.excludes_path(path))
    }

    /// The one segment each rule matches, when every rule matches exactly one segment.
    ///
    /// The fast path that decides a whole volume can only be built from such rules; anything
    /// else falls back to the full-path check, so both routes answer the same question.
    pub fn single_segments(&self) -> Option<Vec<String>> {
        self.rules
            .iter()
            .map(|rule| rule.single_segment().map(str::to_string))
            .collect()
    }
}

/// The service's own data directories, prepared once so every content and property check folds
/// separators and case the same way.
#[derive(Clone, Debug, Default)]
pub struct ExcludedRoots {
    roots: Vec<String>,
}

impl ExcludedRoots {
    /// Reads each root in both its lexical-normalized and canonical spellings, folded.
    pub fn new(roots: &[PathBuf]) -> Self {
        let mut folded = Vec::new();
        for root in roots {
            if root.as_os_str().is_empty() {
                continue;
            }
            for form in folded_forms(root) {
                if !form.is_empty() && !folded.contains(&form) {
                    folded.push(form);
                }
            }
        }
        Self { roots: folded }
    }

    /// Whether `path` is one of the roots or lies below one of them.
    pub fn excludes(&self, path: &str) -> bool {
        let path = fold_candidate_spelling(fold_path(path));
        self.roots
            .iter()
            .any(|root| path == *root || is_segment_prefix(&path, root))
    }
}

fn is_segment_prefix(path: &str, prefix: &str) -> bool {
    path.starts_with(prefix) && path.as_bytes().get(prefix.len()) == Some(&b'\\')
}

#[cfg(test)]
mod tests {
    use super::{ExcludedRoots, ExclusionPath, ExclusionRule, ExclusionRules};
    use std::path::PathBuf;

    fn excluded(path: &str, rule: &str) -> bool {
        ExclusionRules::parse(&[rule.to_string()]).excludes(&ExclusionPath::new(path))
    }

    #[test]
    fn a_self_data_root_excludes_itself_and_its_children_only() {
        let roots = ExcludedRoots::new(&[
            PathBuf::from(r"C:\ProgramData\Cairn\"),
            PathBuf::from("D:/Cache"),
        ]);
        assert!(roots.excludes(r"C:\ProgramData\Cairn"));
        assert!(roots.excludes(r"c:\programdata\cairn\index\vol_C.idx"));
        assert!(roots.excludes("D:/Cache/tantivy/meta.json"));
        assert!(!roots.excludes(r"C:\ProgramData\CairnMirror\a.txt"));
        assert!(!roots.excludes(r"C:\Users\alice\a.txt"));
        assert!(!ExcludedRoots::default().excludes(r"C:\anything"));
    }

    #[test]
    fn a_bare_segment_rule_matches_whole_segments_only() {
        assert!(excluded(r"C:\proj\node_modules\x.txt", "node_modules"));
        assert!(excluded(r"C:\proj\node_modules\x.txt", "NODE_MODULES"));
        assert!(
            !excluded(r"C:\proj\node_modules_cache\x.txt", "node_modules"),
            "a longer directory name is not the ruled directory"
        );
        assert!(!excluded(r"C:\proj\my_node_modules\x.txt", "node_modules"));
    }

    #[test]
    fn a_relative_path_rule_matches_whole_segment_sequences() {
        assert!(excluded(r"C:\proj\target\debug\x.txt", r"target\debug"));
        assert!(excluded(r"C:\proj\target\debug", r"target\debug"));
        assert!(
            !excluded(r"C:\proj\target\debugger\x.txt", r"target\debug"),
            "a longer directory name is not the ruled path"
        );
    }

    #[test]
    fn an_absolute_rule_matches_whole_path_prefixes() {
        assert!(excluded(r"C:\Users\alice\a.txt", r"C:\Users"));
        assert!(excluded(r"C:\Users", r"C:\Users"));
        assert!(!excluded(r"C:\UsersData\alice\a.txt", r"C:\Users"));
    }

    #[test]
    fn a_pattern_rule_matches_the_path_as_written() {
        assert!(excluded(r"C:\proj\a.tmp", "*.tmp"));
        assert!(!excluded(r"C:\proj\a.txt", "*.tmp"));
    }

    #[test]
    fn an_empty_rule_excludes_nothing() {
        assert!(!excluded(r"C:\proj\a.txt", ""));
        assert!(!excluded(r"C:\proj\a.txt", "   "));
        assert!(ExclusionRules::parse(&[String::new()]).is_empty());
    }

    #[test]
    fn a_mixed_rule_set_falls_back_to_the_full_path_check() {
        let rules = vec![
            "node_modules".to_string(),
            r"target\debug".to_string(),
            "*.tmp".to_string(),
            r"C:\Users".to_string(),
        ];
        let parsed = ExclusionRules::parse(&rules);

        assert!(
            parsed.single_segments().is_none(),
            "a rule set that mixes segment, path, pattern and prefix rules cannot use the fast path"
        );

        for (path, expected) in [
            (r"C:\proj\node_modules\a.txt", true),
            (r"C:\proj\node_modules_cache\a.txt", false),
            (r"C:\proj\target\debug\a.txt", true),
            (r"C:\proj\a.tmp", true),
            (r"C:\Users\alice\a.txt", true),
        ] {
            assert_eq!(
                parsed.excludes(&ExclusionPath::new(path)),
                expected,
                "{path}"
            );
        }

        let bare = ExclusionRules::parse(&["node_modules".to_string()]);
        assert_eq!(
            bare.single_segments(),
            Some(vec!["node_modules".to_string()])
        );
    }

    #[test]
    fn a_single_segment_rule_answers_from_the_name_alone() {
        fn single_segment_of(rule: &str) -> Option<String> {
            ExclusionRule::parse(rule).and_then(|rule| rule.single_segment().map(str::to_string))
        }
        assert_eq!(
            single_segment_of("node_modules"),
            Some("node_modules".to_string())
        );
        assert_eq!(single_segment_of(r"target\debug"), None);
        assert_eq!(single_segment_of("*.tmp"), None);
        assert_eq!(single_segment_of(r"C:\Users"), None);
    }

    #[cfg(windows)]
    #[test]
    fn excluded_roots_match_through_dot_segments() {
        let roots = ExcludedRoots::new(&[PathBuf::from(r"C:\Users\test\svc\..\svc\content")]);
        assert!(roots.excludes(r"C:\Users\test\svc\content\planted.txt"));
    }

    #[cfg(windows)]
    #[test]
    fn absolute_rules_match_through_junction_aliases() {
        use cairn_core::path_cache::canonical_path;

        let dir = tempfile::tempdir().expect("tempdir");
        let real = dir.path().join("real");
        std::fs::create_dir_all(&real).expect("create real dir");
        let alias = dir.path().join("alias");
        if std::os::windows::fs::symlink_dir(&real, &alias).is_err() {
            let ci = std::env::var("CI")
                .map(|value| {
                    let trimmed = value.trim();
                    !trimmed.is_empty() && trimmed != "false" && trimmed != "0"
                })
                .unwrap_or(false);
            if ci {
                panic!("symlink creation failed in CI");
            }
            eprintln!("skipping junction alias test: symlink creation unavailable");
            return;
        }
        let rule = ExclusionRule::parse(&alias.to_string_lossy())
            .expect("alias rule parses as an absolute prefix");
        let candidate =
            ExclusionPath::new(&canonical_path(&real.join("file.txt")).to_string_lossy());
        assert!(
            rule.excludes_path(&candidate),
            "an alias rule must match the canonical candidate"
        );
        let lexical_candidate = ExclusionPath::new(&alias.join("file.txt").to_string_lossy());
        assert!(
            rule.excludes_path(&lexical_candidate),
            "an alias rule must also match its own lexical spelling"
        );
        let roots = ExcludedRoots::new(std::slice::from_ref(&alias));
        assert!(
            roots.excludes(&alias.join("file.txt").to_string_lossy()),
            "an alias root must match its lexical spelling"
        );
        assert!(
            roots.excludes(&canonical_path(&real.join("file.txt")).to_string_lossy()),
            "an alias root must also match the canonical candidate"
        );
        let file_rule = ExclusionRule::parse(&alias.join("file.txt").to_string_lossy())
            .expect("alias file rule parses as an absolute prefix");
        assert!(file_rule.excludes_path(&ExclusionPath::new(
            &alias.join("file.txt").to_string_lossy()
        )));
        assert!(file_rule.excludes_path(&ExclusionPath::new(
            &canonical_path(&real.join("file.txt")).to_string_lossy()
        )));
        assert!(!file_rule.excludes_path(&ExclusionPath::new(
            &alias.join("file.txt.bak").to_string_lossy()
        )));
        assert!(!file_rule.excludes_path(&ExclusionPath::new(
            &canonical_path(&real.join("file.txt.bak")).to_string_lossy()
        )));
        assert!(!rule.excludes_path(&ExclusionPath::new(
            &dir.path().join("alias2").join("file.txt").to_string_lossy()
        )));
        assert!(!rule.excludes_path(&ExclusionPath::new(
            &canonical_path(&dir.path().join("real2").join("file.txt")).to_string_lossy()
        )));
    }

    #[cfg(windows)]
    #[test]
    fn candidate_dot_segments_match_the_folded_rule() {
        assert!(excluded(r"C:\data\..\secret", r"C:\data\..\secret"));
        assert!(excluded(r"C:\other\..\secret", r"C:\data\..\secret"));
        assert!(!excluded(r"C:\secret2", r"C:\data\..\secret"));
        assert!(!excluded(r"C:\data\..\secret2", r"C:\data\..\secret"));
        assert!(excluded(r"C:\kab\\secret", r"C:\kab\secret"));
        assert!(excluded(r"C:\kab\secret\", r"*\secret"));
        assert!(excluded(r"C:\x\a\..\secret", r"x\secret"));
        assert!(excluded(r"C:\x\..\a.tmp", r"C:\*.tmp"));
        assert_eq!(
            ExclusionPath::new(r"\\server\share\dir\..\file.txt").normalized,
            r"\\server\share\file.txt"
        );
        assert!(
            ExcludedRoots::new(&[PathBuf::from(r"\\server\share")])
                .excludes(r"\\server\share\dir\..\file.txt")
        );
        let roots = ExcludedRoots::new(&[PathBuf::from(r"C:\data")]);
        assert!(roots.excludes(r"C:\data\sub\..\file.txt"));
        assert!(!roots.excludes(r"C:\data\..\secret"));
    }

    #[test]
    fn drive_relative_absolute_rules_are_rejected() {
        assert!(ExclusionRule::parse(r"C:..\secret").is_none());
        assert!(ExclusionRule::parse(r"C:secret").is_none());
        assert!(ExclusionRule::parse(r"C:\secret").is_some());
        assert!(!ExclusionRules::uses_full_path(&[
            r"C:..\secret".to_string()
        ]));
        assert!(ExclusionRules::uses_full_path(&["*.tmp".to_string()]));
        assert!(!ExclusionRules::uses_full_path(&[
            "node_modules".to_string()
        ]));
        assert!(ExclusionRules::uses_full_path(&[r"C:\secret".to_string()]));
        assert!(ExclusionRules::uses_full_path(&[r"a\b".to_string()]));
    }

    #[test]
    fn empty_roots_exclude_nothing() {
        let roots = ExcludedRoots::new(&[PathBuf::new()]);
        assert!(!roots.excludes("anything"));
        assert!(!roots.excludes(""));
        assert!(!roots.excludes("."));
        assert!(!roots.excludes(r".\file.txt"));
        let mixed = ExcludedRoots::new(&[PathBuf::new(), PathBuf::from(r"C:\data")]);
        assert!(mixed.excludes(r"C:\data\file.txt"));
        assert!(!mixed.excludes("."));
    }

    #[test]
    fn uses_full_path_classifier_matches_rule_shapes() {
        let corpus: Vec<(Vec<&str>, bool)> = vec![
            (vec![], false),
            (vec!["", "  "], false),
            (vec!["/"], false),
            (vec!["node_modules"], false),
            (vec![r"a\b"], true),
            (vec!["*.tmp"], true),
            (vec![r"C:*.tmp"], true),
            (vec!["C:"], true),
            (vec![r"C:\"], true),
            (vec!["C:/x"], true),
            (vec![r"C:..\x"], false),
            (vec![r"C:..\x", "node_modules"], false),
            (vec![r"C:..\x", "*.tmp"], true),
            (vec![".", ".."], false),
            (vec![r"\\server\share"], true),
            (vec![r"\\server"], false),
            (vec!["a/"], false),
            (vec![r"C:\x\\"], true),
            (vec![r"C:\x", "node_modules"], true),
        ];
        for (rules, expected) in corpus {
            let owned: Vec<String> = rules.iter().map(ToString::to_string).collect();
            assert_eq!(
                ExclusionRules::uses_full_path(&owned),
                expected,
                "classifier drift for {rules:?}"
            );
        }
    }
}

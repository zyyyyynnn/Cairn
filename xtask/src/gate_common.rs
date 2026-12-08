// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Shared gate infrastructure: POSIX path normalization, standalone-test detection,
//! item attribute access, bidirectional counter ratchets and exemption validation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::thread;

use syn::{Attribute, Item};

pub(crate) fn parallel_try_map<T, U, F>(items: &[T], f: F) -> Result<Vec<U>, String>
where
    T: Sync,
    U: Send,
    F: Fn(&T) -> Result<U, String> + Sync,
{
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let workers = thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
        .min(items.len());
    if workers <= 1 {
        return items.iter().map(&f).collect();
    }
    let chunk_size = items.len().div_ceil(workers);
    let f = &f;
    thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(chunk_size)
            .map(|chunk| {
                scope.spawn(move || {
                    let mut out = Vec::with_capacity(chunk.len());
                    for item in chunk {
                        out.push(f(item)?);
                    }
                    Ok::<Vec<U>, String>(out)
                })
            })
            .collect();
        let mut results = Vec::with_capacity(items.len());
        for handle in handles {
            let chunk = handle
                .join()
                .map_err(|_| "xtask worker thread panicked".to_string())??;
            results.extend(chunk);
        }
        Ok(results)
    })
}

pub(crate) struct WorkspaceInventory {
    rust_files: Vec<PathBuf>,
    contents: BTreeMap<PathBuf, Result<std::sync::Arc<String>, String>>,
}

impl WorkspaceInventory {
    pub(crate) fn collect(workspace: &Path) -> Result<Self, String> {
        let mut rust_files: Vec<PathBuf> = crate::hygiene_check::collect_rust_files(workspace)?
            .into_iter()
            .map(|file| xtask::versioning::normalize_path(&file))
            .collect();
        rust_files.sort();
        rust_files.dedup();
        let entries = parallel_try_map(&rust_files, |file| {
            let text =
                std::fs::read_to_string(file).map_err(|err| format!("{}: {err}", file.display()));
            Ok((file.clone(), text.map(std::sync::Arc::new)))
        })?;
        Ok(Self {
            rust_files,
            contents: entries.into_iter().collect(),
        })
    }

    pub(crate) fn empty() -> Self {
        Self {
            rust_files: Vec::new(),
            contents: BTreeMap::new(),
        }
    }

    pub(crate) fn rust_files(&self) -> &[PathBuf] {
        &self.rust_files
    }

    pub(crate) fn text(&self, path: &Path) -> Result<std::sync::Arc<String>, String> {
        let normalized = xtask::versioning::normalize_path(path);
        match self.contents.get(&normalized) {
            Some(Ok(text)) => Ok(text.clone()),
            Some(Err(error)) => Err(error.clone()),
            None => Err(format!("{}: not in workspace inventory", path.display())),
        }
    }

    pub(crate) fn files_under(&self, dir: &Path) -> Vec<PathBuf> {
        let normalized = xtask::versioning::normalize_path(dir);
        self.rust_files
            .iter()
            .filter(|file| file.starts_with(&normalized))
            .cloned()
            .collect()
    }
}

pub(crate) fn normalize_rel(workspace: &Path, path: &Path) -> String {
    let norm_workspace = xtask::versioning::normalize_path(workspace);
    let norm_path = xtask::versioning::normalize_path(path);
    norm_path
        .strip_prefix(&norm_workspace)
        .unwrap_or(&norm_path)
        .to_string_lossy()
        .replace('\\', "/")
}

pub(crate) fn is_standalone_test_file(rel: &str) -> bool {
    if rel.split(['/', '\\']).any(|segment| segment == "tests") {
        return true;
    }
    rel.rsplit(['/', '\\']).next().is_some_and(|file| {
        file == "tests.rs" || file.ends_with("_tests.rs") || file.ends_with("_test.rs")
    })
}

pub(crate) fn item_attrs(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(i) => &i.attrs,
        Item::Enum(i) => &i.attrs,
        Item::ExternCrate(i) => &i.attrs,
        Item::Fn(i) => &i.attrs,
        Item::ForeignMod(i) => &i.attrs,
        Item::Impl(i) => &i.attrs,
        Item::Macro(i) => &i.attrs,
        Item::Mod(i) => &i.attrs,
        Item::Static(i) => &i.attrs,
        Item::Struct(i) => &i.attrs,
        Item::Trait(i) => &i.attrs,
        Item::TraitAlias(i) => &i.attrs,
        Item::Type(i) => &i.attrs,
        Item::Union(i) => &i.attrs,
        Item::Use(i) => &i.attrs,
        _ => &[],
    }
}

fn duplicate_baseline_keys(baseline: &[(&str, usize)]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut errors = Vec::new();
    for &(rel, _) in baseline {
        if !seen.insert(rel) {
            errors.push(format!("{rel}: duplicate ratchet baseline entry"));
        }
    }
    errors
}

pub(crate) fn zero_baseline_ratchet(
    kind: &str,
    guidance: &str,
    actual: &BTreeMap<String, usize>,
    baseline: &[(&str, usize)],
) -> Vec<String> {
    let mut errors = duplicate_baseline_keys(baseline);
    let mut declared: BTreeMap<&str, usize> = BTreeMap::new();
    for &(rel, count) in baseline {
        if count == 0 {
            errors.push(format!(
                "{rel}: zero {kind} baseline entry; remove it instead of registering 0"
            ));
        } else {
            declared.insert(rel, count);
        }
    }
    for (rel, &count) in actual {
        if count == 0 {
            continue;
        }
        match declared.get(rel.as_str()) {
            None => errors.push(format!(
                "{rel}: unregistered {kind} ({count} occurrence(s)); {guidance}"
            )),
            Some(&base) if count > base => errors.push(format!(
                "{rel}: {kind} grew from baseline {base} to {count}; {guidance}"
            )),
            Some(&base) if count < base => errors.push(format!(
                "{rel}: {kind} dropped from baseline {base} to {count}; refresh the ratchet baseline"
            )),
            Some(_) => {}
        }
    }
    for (rel, &base) in &declared {
        if actual.get(*rel).copied().unwrap_or(0) == 0 {
            errors.push(format!(
                "{rel}: stale ratchet entry of {base} {kind} but the file has none"
            ));
        }
    }
    errors
}

pub(crate) fn capped_ratchet(
    kind: &str,
    guidance: &str,
    max: usize,
    actual: &BTreeMap<String, usize>,
    baseline: &[(&str, usize)],
) -> Vec<String> {
    let mut errors = duplicate_baseline_keys(baseline);
    let mut declared: BTreeMap<&str, usize> = BTreeMap::new();
    for &(rel, count) in baseline {
        if count <= max {
            errors.push(format!(
                "{rel}: {kind} baseline {count} is within the {max} cap; remove the entry instead of keeping a capped value"
            ));
        } else {
            declared.insert(rel, count);
        }
    }
    for (rel, &count) in actual {
        match declared.get(rel.as_str()) {
            None if count > max => errors.push(format!(
                "{rel}: {kind} is {count} lines (max {max}); {guidance}"
            )),
            None => {}
            Some(&base) if count > base => errors.push(format!(
                "{rel}: {kind} grew from baseline {base} to {count}; {guidance}"
            )),
            Some(&base) if count < base => errors.push(format!(
                "{rel}: {kind} dropped from baseline {base} to {count}; refresh the ratchet baseline"
            )),
            Some(_) => {}
        }
    }
    for (rel, &base) in &declared {
        if !actual.contains_key(*rel) {
            errors.push(format!(
                "{rel}: stale {kind} baseline of {base} but the file has none"
            ));
        }
    }
    errors
}

pub(crate) fn check_exemptions(
    kind: &str,
    declared: &[(&str, &str)],
    used: &BTreeSet<(String, String)>,
) -> Vec<String> {
    let mut errors = Vec::new();
    let mut seen = BTreeSet::new();
    for &(rel, name) in declared {
        if !seen.insert((rel, name)) {
            errors.push(format!("{rel}: duplicate {kind} entry for `{name}`"));
            continue;
        }
        if !used.contains(&(rel.to_string(), name.to_string())) {
            errors.push(format!(
                "{rel}: stale {kind} for `{name}` (no matching violation found); remove the entry"
            ));
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_test_files_cover_segments_names_and_suffixes() {
        for rel in [
            "crates/a/tests/x.rs",
            "crates/a/src/tests/x.rs",
            "crates/a/src/tests.rs",
            "crates/a/src/foo_tests.rs",
            "crates/a/src/foo_test.rs",
        ] {
            assert!(is_standalone_test_file(rel), "{rel}");
        }
        for rel in ["crates/a/src/lib.rs", "crates/a/src/contest.rs"] {
            assert!(!is_standalone_test_file(rel), "{rel}");
        }
        assert!(is_standalone_test_file(r"crates\a\tests\x.rs"));
        assert!(is_standalone_test_file(r"crates\a\src\foo_tests.rs"));
        assert!(!is_standalone_test_file(r"crates\a\src\contest.rs"));
    }

    #[test]
    fn zero_counts_in_actual_are_ignored() {
        let baseline: &[(&str, usize)] = &[("a.rs", 2)];
        let actual = BTreeMap::from([("a.rs".to_string(), 0), ("b.rs".to_string(), 0)]);
        let errors = zero_baseline_ratchet("thing", "fix it", &actual, baseline);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("stale ratchet entry"));
    }

    #[test]
    fn zero_baseline_ratchet_rejects_malformed_baselines() {
        let actual = BTreeMap::from([("a.rs".to_string(), 1)]);
        let duplicate: &[(&str, usize)] = &[("a.rs", 1), ("a.rs", 1)];
        let errors = zero_baseline_ratchet("thing", "fix it", &actual, duplicate);
        assert!(errors.iter().any(|error| error.contains("duplicate")));
        let zero: &[(&str, usize)] = &[("a.rs", 0)];
        let errors = zero_baseline_ratchet("thing", "fix it", &actual, zero);
        assert!(errors.iter().any(|error| error.contains("remove it")));
    }

    #[test]
    fn zero_baseline_ratchet_reports_unregistered_growth_and_stale_entries() {
        let baseline: &[(&str, usize)] = &[("crates/a/src/lib.rs", 2)];
        let mut actual = BTreeMap::from([
            ("crates/a/src/lib.rs".to_string(), 3),
            ("crates/b/src/lib.rs".to_string(), 1),
        ]);
        let errors = zero_baseline_ratchet("thing", "fix it", &actual, baseline);
        assert_eq!(errors.len(), 2);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("grew from baseline"))
        );
        assert!(errors.iter().any(|error| error.contains("unregistered")));

        actual.remove("crates/b/src/lib.rs");
        actual.insert("crates/a/src/lib.rs".to_string(), 1);
        let errors = zero_baseline_ratchet("thing", "fix it", &actual, baseline);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("dropped from baseline"))
        );

        let errors = zero_baseline_ratchet("thing", "fix it", &BTreeMap::new(), baseline);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("stale ratchet entry"))
        );
    }

    #[test]
    fn capped_ratchet_rejects_duplicates_and_in_cap_baselines() {
        let actual = BTreeMap::from([("a.rs".to_string(), 1200)]);
        let duplicate: &[(&str, usize)] = &[("a.rs", 1201), ("a.rs", 1202)];
        let errors = capped_ratchet("production code", "split it", 1000, &actual, duplicate);
        assert!(errors.iter().any(|error| error.contains("duplicate")));

        let within_cap: &[(&str, usize)] = &[("a.rs", 1000)];
        let errors = capped_ratchet("production code", "split it", 1000, &actual, within_cap);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("remove the entry"))
        );
    }

    #[test]
    fn capped_ratchet_reports_over_cap_growth_and_stale_entries() {
        let baseline: &[(&str, usize)] = &[("crates/a/src/lib.rs", 1200)];
        let mut actual = BTreeMap::from([
            ("crates/a/src/lib.rs".to_string(), 1201),
            ("crates/b/src/lib.rs".to_string(), 1001),
            ("crates/c/src/lib.rs".to_string(), 1000),
        ]);
        let errors = capped_ratchet("production code", "split it", 1000, &actual, baseline);
        assert_eq!(errors.len(), 2);
        assert!(errors.iter().any(|error| error.contains("is 1001 lines")));
        assert!(
            errors
                .iter()
                .any(|error| error.contains("grew from baseline"))
        );

        actual.insert("crates/a/src/lib.rs".to_string(), 1199);
        let errors = capped_ratchet("production code", "split it", 1000, &actual, baseline);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("dropped from baseline"))
        );

        let errors = capped_ratchet(
            "production code",
            "split it",
            1000,
            &BTreeMap::new(),
            baseline,
        );
        assert!(
            errors
                .iter()
                .any(|error| error.contains("stale production code"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_normalize_to_posix() {
        let rel = normalize_rel(
            Path::new("C:/repo"),
            Path::new(r"C:\repo\crates\demo\src\lib.rs"),
        );
        assert_eq!(rel, "crates/demo/src/lib.rs");
    }

    #[test]
    fn parallel_try_map_preserves_order_and_propagates_errors() {
        let inputs: Vec<usize> = (0..64).collect();
        let doubled = parallel_try_map(&inputs, |&n| Ok(n * 2)).expect("parallel map succeeds");
        let expected: Vec<usize> = (0..64).map(|n| n * 2).collect();
        assert_eq!(doubled, expected);

        let err = parallel_try_map(&inputs, |&n| {
            if n == 37 {
                Err("boom at 37".to_string())
            } else {
                Ok(n)
            }
        })
        .expect_err("error propagates");
        assert_eq!(err, "boom at 37");
    }

    #[test]
    fn inventory_collects_sorted_files_contents_and_prefixes() {
        let temp = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(temp.path().join("crates/demo/src/sub")).expect("dirs");
        std::fs::write(
            temp.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/demo\"]\n",
        )
        .expect("manifest");
        std::fs::write(
            temp.path().join("crates/demo/Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        )
        .expect("demo manifest");
        std::fs::write(
            temp.path().join("crates/demo/src/lib.rs"),
            "pub fn a() {}\n",
        )
        .expect("lib");
        std::fs::write(
            temp.path().join("crates/demo/src/sub/mod.rs"),
            "pub fn b() {}\n",
        )
        .expect("mod");
        let inventory = WorkspaceInventory::collect(temp.path()).expect("collect");
        let rels: Vec<String> = inventory
            .rust_files()
            .iter()
            .map(|file| normalize_rel(temp.path(), file))
            .collect();
        assert_eq!(
            rels,
            vec!["crates/demo/src/lib.rs", "crates/demo/src/sub/mod.rs"]
        );
        assert_eq!(
            &*inventory
                .text(&temp.path().join("crates/demo/src/lib.rs"))
                .expect("text"),
            "pub fn a() {}\n"
        );
        assert_eq!(
            inventory
                .files_under(&temp.path().join("crates/demo/src/sub"))
                .len(),
            1
        );
        assert!(
            inventory
                .text(&temp.path().join("crates/demo/src/missing.rs"))
                .is_err()
        );
    }

    #[test]
    fn inventory_collects_without_workspace_manifest() {
        let temp = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(temp.path().join("src")).expect("dirs");
        std::fs::write(temp.path().join("src/a.rs"), "pub fn a() {}\n").expect("a");
        let inventory = WorkspaceInventory::collect(temp.path()).expect("collect");
        let rels: Vec<String> = inventory
            .rust_files()
            .iter()
            .map(|file| normalize_rel(temp.path(), file))
            .collect();
        assert_eq!(rels, vec!["src/a.rs"]);
    }

    #[test]
    fn inventory_normalizes_dot_and_relative_dot_subdir_paths() {
        let dot_inventory = WorkspaceInventory::collect(Path::new(".")).expect("collect dot");
        assert!(
            !dot_inventory.files_under(Path::new("src")).is_empty(),
            "files_under without leading ./ must match entries collected from `.`"
        );
        assert!(
            dot_inventory
                .text(Path::new("./src/gate_common.rs"))
                .is_ok(),
            "text lookup with leading ./ must match normalized inventory keys"
        );
        assert!(
            dot_inventory.text(Path::new("src/gate_common.rs")).is_ok(),
            "text lookup without leading ./ must match normalized inventory keys"
        );
        let sub_inventory =
            WorkspaceInventory::collect(Path::new("./src")).expect("collect dotted subdir");
        assert!(
            !sub_inventory
                .files_under(Path::new("src/hygiene_check"))
                .is_empty(),
            "files_under must match entries collected from `./src`"
        );
        assert_eq!(
            normalize_rel(Path::new("."), Path::new("./src/gate_common.rs")),
            "src/gate_common.rs"
        );
        assert_eq!(
            normalize_rel(Path::new("./src"), Path::new("src/gate_common.rs")),
            "gate_common.rs"
        );
    }
}

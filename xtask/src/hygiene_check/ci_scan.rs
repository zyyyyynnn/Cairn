// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! CI workflow text scanning: test-filter extraction and cache-slot consistency.

use super::MUTANTS_SLOT;

pub(super) const CI_WORKFLOW_DOC: &str = ".github/workflows/ci.yml";
pub(super) const FORGE_WORKFLOW_DOC: &str = ".github/workflows/forge.yml";
pub(super) const MAINTAIN_SOURCE_DOC: &str = "xtask/src/cache_slots.rs";
pub(super) const CARGO_CACHE_ACTION: &str = "./.github/actions/cargo-cache";
pub(super) const CARGO_CACHE_SAVE_ACTION: &str = "./.github/actions/cargo-cache-save";
pub(super) const SCCACHE_STATS_ACTION: &str = "./.github/actions/sccache-stats";
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn strip_ci_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if q == b'"' && (b == b'\\' || b == b'`') {
                    i += 2;
                    continue;
                }
                if b == q {
                    if q == b'\'' && bytes.get(i + 1) == Some(&b'\'') {
                        i += 2;
                        continue;
                    }
                    quote = None;
                }
            }
            None => {
                if b == b'`' {
                    i += 2;
                    continue;
                }
                if b == b'\'' || b == b'"' {
                    quote = Some(b);
                } else if b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
                    return &line[..i];
                }
            }
        }
        i += 1;
    }
    line
}

fn match_subject_before(line: &str, op_pos: usize) -> String {
    let before = line[..op_pos]
        .trim_end()
        .trim_end_matches(['(', ' '])
        .trim_end();
    let Some(dollar) = before.rfind('$') else {
        return String::new();
    };
    before[dollar + 1..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect()
}

pub(super) fn ci_substring_filters(ci_yml: &str) -> Vec<(usize, String)> {
    const OPERATORS: [&str; 4] = ["-notmatch", "-cmatch", "-imatch", "-match"];
    let mut filters = Vec::new();
    for (line_idx, raw) in ci_yml.lines().enumerate() {
        let line = strip_ci_comment(raw);
        let lowered = line.to_ascii_lowercase();
        let lowered_bytes = lowered.as_bytes();
        let mut positions: Vec<usize> = Vec::new();
        for op in OPERATORS {
            positions.extend(lowered.match_indices(op).map(|(pos, _)| pos));
        }
        positions.sort_unstable();
        positions.dedup();
        for pos in positions {
            if pos > 0
                && !lowered_bytes[pos - 1].is_ascii_whitespace()
                && lowered_bytes[pos - 1] != b'('
                && lowered_bytes[pos - 1] != b'{'
            {
                continue;
            }
            let op_len = OPERATORS
                .iter()
                .find(|op| lowered[pos..].starts_with(**op))
                .map_or(0, |op| op.len());
            if op_len == 0 {
                continue;
            }
            let rest = line[pos + op_len..].trim_start();
            let rest = rest.strip_prefix('(').map_or(rest, str::trim_start);
            let Some(token) = parse_quoted_token(rest) else {
                filters.push((line_idx + 1, String::new()));
                continue;
            };
            let subject = match_subject_before(line, pos);
            let identifier = !token.is_empty()
                && token
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '.' | '-'));
            if !identifier && subject.to_ascii_lowercase().contains("output") {
                continue;
            }
            filters.push((line_idx + 1, token));
        }
    }
    filters
}

fn parse_quoted_token(rest: &str) -> Option<String> {
    let mut chars = rest.chars();
    let quote = chars.next()?;
    if quote != '\'' && quote != '"' {
        return None;
    }
    let mut token = String::new();
    let mut iter = chars.peekable();
    while let Some(c) = iter.next() {
        if c == quote {
            if quote == '\'' && iter.peek() == Some(&'\'') {
                iter.next();
                token.push('\'');
                continue;
            }
            return Some(token);
        }
        token.push(c);
    }
    None
}

fn shared_key_value(line: &str) -> Option<&str> {
    let trimmed = line.trim_start().trim_start_matches(['"', '\'']);
    let rest = trimmed.strip_prefix("shared-key")?;
    let rest = rest.trim_start_matches(['"', '\'']).trim_start();
    rest.strip_prefix(':')
}

fn branch_literals(expr: &str) -> Option<Vec<&str>> {
    let (branches, default) = expr.strip_suffix("}}")?.rsplit_once("||")?;
    let mut values = Vec::new();
    for branch in branches.split("||") {
        let (_, value) = branch.rsplit_once("&&")?;
        values.push(value.trim().strip_prefix('\'')?.strip_suffix('\'')?);
    }
    values.push(default.trim().strip_prefix('\'')?.strip_suffix('\'')?);
    Some(values)
}

fn workflow_job_header(line: &str) -> Option<String> {
    let rest = line.strip_prefix("  ")?;
    if rest.starts_with(' ') {
        return None;
    }
    let name = rest.trim_end().strip_suffix(':')?;
    (!name.is_empty() && !name.contains(char::is_whitespace)).then(|| name.to_string())
}

fn workflow_job_slots(workflow: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut slots: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut current_job: Option<String> = None;
    let mut in_jobs = false;
    for raw_line in workflow.lines() {
        let line = strip_ci_comment(raw_line);
        if line.trim() == "jobs:" {
            in_jobs = true;
            continue;
        }
        if !in_jobs {
            continue;
        }
        if let Some(job) = workflow_job_header(line) {
            slots.entry(job.clone()).or_default();
            current_job = Some(job);
            continue;
        }
        let Some(job) = current_job.as_ref() else {
            continue;
        };
        let trimmed = line.trim();
        let trimmed = trimmed.strip_prefix('-').map_or(trimmed, str::trim_start);
        let Some(value) = trimmed.strip_prefix("slot:") else {
            continue;
        };
        let slot = value.trim().trim_matches(['\'', '"']);
        if slot.starts_with("windows-") && slot != MUTANTS_SLOT && !slot.ends_with("-main") {
            slots
                .entry(job.clone())
                .or_default()
                .insert(slot.to_string());
        }
    }
    slots
}

pub(super) fn keep_alive_slot_violations(
    workflows: &[(&str, &str)],
    keep: &BTreeSet<String>,
) -> Vec<String> {
    let mut violations = Vec::new();
    let mut pr_slots: BTreeSet<String> = BTreeSet::new();
    for (workflow_doc, workflow) in workflows {
        let job_slots = workflow_job_slots(workflow);
        let mut current_job: Option<String> = None;
        let mut in_jobs = false;
        for (idx, raw_line) in workflow.lines().enumerate() {
            let line = strip_ci_comment(raw_line);
            if line.trim() == "jobs:" {
                in_jobs = true;
                continue;
            }
            if in_jobs && let Some(job) = workflow_job_header(line) {
                current_job = Some(job);
                continue;
            }
            let Some(value) = shared_key_value(line) else {
                continue;
            };
            let value = value.trim().trim_matches(['\'', '"']);
            if value.is_empty() || matches!(value, ">" | "|" | ">-" | ">+" | "|-" | "|+") {
                violations.push(format!(
                    "{workflow_doc}:{}: unrecognized shared-key form",
                    idx + 1
                ));
                continue;
            }
            if value.starts_with("windows-") && value.ends_with("-main") {
                continue;
            }
            if let Some((pre, expr)) = value.split_once("${{") {
                let expr_trimmed = expr.trim().trim_end_matches("}}").trim();
                if pre.is_empty() && expr_trimmed == "matrix.slot" {
                    let slots = current_job
                        .as_ref()
                        .and_then(|job| job_slots.get(job))
                        .cloned()
                        .unwrap_or_default();
                    if slots.is_empty() {
                        violations.push(format!(
                            "{workflow_doc}:{}: shared-key matrix.slot has no slot values",
                            idx + 1
                        ));
                    } else {
                        pr_slots.extend(slots);
                    }
                    continue;
                }
                match branch_literals(expr) {
                    Some(literals) => {
                        for literal in literals {
                            let slot = format!("{pre}{literal}");
                            if slot.starts_with("windows-")
                                && slot != MUTANTS_SLOT
                                && !slot.ends_with("-main")
                            {
                                pr_slots.insert(slot);
                            }
                        }
                    }
                    None => violations.push(format!(
                        "{workflow_doc}:{}: unrecognized shared-key expression `{value}`",
                        idx + 1
                    )),
                }
                continue;
            }
            if value.starts_with("windows-") && value != MUTANTS_SLOT {
                pr_slots.insert(value.to_string());
            }
        }
    }
    let workflow_docs = workflows
        .iter()
        .map(|(doc, _)| *doc)
        .collect::<Vec<_>>()
        .join(", ");
    violations.extend(pr_slots.difference(keep).map(|slot| {
        format!(
            "{workflow_docs}: PR slot `{slot}` missing from {MAINTAIN_SOURCE_DOC} KEEP_ALIVE_PR_SLOTS"
        )
    }));
    violations.extend(keep.difference(&pr_slots).map(|slot| {
        format!(
            "{MAINTAIN_SOURCE_DOC}: stale KEEP_ALIVE_PR_SLOTS entry `{slot}` (no matching PR slot in {workflow_docs})"
        )
    }));
    violations
}

#[derive(Default)]
struct WorkflowStep {
    line_no: usize,
    uses: Option<String>,
    condition: Option<String>,
    with: BTreeMap<String, String>,
}

fn strip_quotes(value: &str) -> &str {
    value.trim().trim_matches(['\'', '"'])
}

fn workflow_steps(workflow: &str) -> BTreeMap<String, Vec<WorkflowStep>> {
    let mut jobs: BTreeMap<String, Vec<WorkflowStep>> = BTreeMap::new();
    let mut current_job: Option<String> = None;
    let mut in_steps = false;
    let mut in_with = false;
    for (idx, raw_line) in workflow.lines().enumerate() {
        let line = strip_ci_comment(raw_line);
        if line.trim().is_empty() {
            continue;
        }
        if let Some(job) = workflow_job_header(line) {
            current_job = Some(job.clone());
            jobs.entry(job).or_default();
            in_steps = false;
            in_with = false;
            continue;
        }
        let Some(job) = current_job.as_deref() else {
            continue;
        };
        let indent = line.len() - line.trim_start().len();
        let trimmed = line.trim();
        if !in_steps {
            if indent == 4 && trimmed == "steps:" {
                in_steps = true;
            }
            continue;
        }
        if indent <= 4 && trimmed != "steps:" {
            in_steps = false;
            in_with = false;
            continue;
        }
        if indent == 6 && (trimmed.starts_with("- ") || trimmed == "-") {
            in_with = false;
            let mut step = WorkflowStep {
                line_no: idx + 1,
                ..WorkflowStep::default()
            };
            let content = trimmed.strip_prefix('-').map_or(trimmed, str::trim_start);
            if let Some((key, value)) = content.split_once(':') {
                let key = key.trim();
                let value = value.trim();
                if key == "uses" {
                    step.uses = Some(value.to_string());
                } else if key == "if" {
                    step.condition = Some(strip_quotes(value).to_string());
                } else if key == "with" {
                    in_with = true;
                }
            }
            jobs.entry(job.to_string()).or_default().push(step);
            continue;
        }
        if in_with && indent >= 10 {
            if let Some((key, value)) = trimmed.split_once(':') {
                let key = key.trim();
                if !key.is_empty()
                    && let Some(step) = jobs.get_mut(job).and_then(|steps| steps.last_mut())
                {
                    step.with
                        .insert(key.to_string(), strip_quotes(value).to_string());
                }
            }
            continue;
        }
        if indent == 8 {
            in_with = false;
            if let Some(step) = jobs.get_mut(job).and_then(|steps| steps.last_mut()) {
                let content = trimmed.strip_prefix('-').map_or(trimmed, str::trim_start);
                if let Some((key, value)) = content.split_once(':') {
                    let key = key.trim();
                    let value = value.trim();
                    if key == "uses" {
                        step.uses = Some(value.to_string());
                    } else if key == "if" {
                        step.condition = Some(strip_quotes(value).to_string());
                    } else if key == "with" {
                        in_with = true;
                    }
                }
            }
        }
    }
    jobs
}

const R2_CREDENTIAL_INPUTS: [&str; 4] = [
    "r2-bucket",
    "r2-endpoint",
    "r2-access-key-id",
    "r2-secret-access-key",
];

pub(super) fn cache_action_pairing_violations(workflows: &[(&str, &str)]) -> Vec<String> {
    let mut violations = Vec::new();
    for (workflow_doc, workflow) in workflows {
        for (job, steps) in workflow_steps(workflow) {
            let restores = steps
                .iter()
                .enumerate()
                .filter(|(_, step)| step.uses.as_deref() == Some(CARGO_CACHE_ACTION))
                .collect::<Vec<_>>();
            for (restore_index, restore) in restores {
                let save = steps
                    .iter()
                    .enumerate()
                    .skip(restore_index + 1)
                    .find(|(_, step)| step.uses.as_deref() == Some(CARGO_CACHE_SAVE_ACTION));
                let stats = steps
                    .iter()
                    .enumerate()
                    .skip(restore_index + 1)
                    .find(|(_, step)| step.uses.as_deref() == Some(SCCACHE_STATS_ACTION));
                match stats {
                    Some((stats_index, stats_step)) => {
                        if stats_step.condition.as_deref() != Some("always()") {
                            violations.push(format!(
                                "{workflow_doc}:{}: job `{job}` cache stats step must use `if: always()` (found `{}`)",
                                stats_step.line_no,
                                stats_step.condition.as_deref().unwrap_or("missing")
                            ));
                        }
                        match save {
                            Some((save_index, save_step)) => {
                                if save_step.condition.as_deref() != Some("success()") {
                                    violations.push(format!(
                                        "{workflow_doc}:{}: job `{job}` cache save step must use `if: success()` (found `{}`)",
                                        save_step.line_no,
                                        save_step.condition.as_deref().unwrap_or("missing")
                                    ));
                                }
                                if save_index > stats_index {
                                    violations.push(format!(
                                        "{workflow_doc}:{}: job `{job}` cache save step must precede cache stats step",
                                        save_step.line_no
                                    ));
                                }
                                for input in R2_CREDENTIAL_INPUTS {
                                    let Some(expected) = restore.with.get(input) else {
                                        continue;
                                    };
                                    if expected.is_empty() {
                                        continue;
                                    }
                                    match save_step.with.get(input) {
                                        Some(actual) if actual == expected => {}
                                        Some(actual) => violations.push(format!(
                                            "{workflow_doc}:{}: job `{job}` cache save step `{input}` differs from restore step (`{actual}` vs `{expected}`)",
                                            save_step.line_no
                                        )),
                                        None => violations.push(format!(
                                            "{workflow_doc}:{}: job `{job}` cache save step silently omits `{input}` from restore step",
                                            save_step.line_no
                                        )),
                                    }
                                }
                            }
                            None => violations.push(format!(
                                "{workflow_doc}:{}: job `{job}` cargo-cache restore requires an explicit `{CARGO_CACHE_SAVE_ACTION}` step with `if: success()`",
                                restore.line_no
                            )),
                        }
                    }
                    None => {
                        if save.is_none() {
                            violations.push(format!(
                                "{workflow_doc}:{}: job `{job}` cargo-cache restore requires explicit save and `{SCCACHE_STATS_ACTION}` steps",
                                restore.line_no
                            ));
                        } else {
                            violations.push(format!(
                                "{workflow_doc}:{}: job `{job}` cargo-cache restore requires an explicit `{SCCACHE_STATS_ACTION}` step with `if: always()`",
                                restore.line_no
                            ));
                        }
                    }
                }
            }
        }
    }
    violations
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn pinned_xtask_checksum(script: &str) -> Option<String> {
    let marker = "$sha256 = '";
    let start = script.find(marker)? + marker.len();
    let rest = &script[start..];
    let end = rest.find('\'')?;
    let value = &rest[..end];
    (value.len() == 64
        && value
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase()))
    .then(|| value.to_string())
}

pub(super) fn cache_action_files_violations(
    workspace: &std::path::Path,
) -> Result<Vec<String>, String> {
    let mut violations = Vec::new();
    let script_path = workspace.join("scripts/install-xtask.ps1");
    let executable_path = workspace.join("tools/xtask/CairnXtask.exe");
    let pinned = match std::fs::read_to_string(&script_path) {
        Ok(script) => match pinned_xtask_checksum(&script) {
            Some(pin) => Some(pin),
            None => {
                violations.push(
                    "scripts/install-xtask.ps1: missing 64-character lowercase SHA-256 pin `$sha256`"
                        .to_string(),
                );
                None
            }
        },
        Err(_) => {
            violations.push("scripts/install-xtask.ps1 is missing".to_string());
            None
        }
    };
    match std::fs::read(&executable_path) {
        Ok(bytes) => {
            if let Some(expected) = pinned {
                let actual = sha256_hex(&bytes);
                if actual != expected {
                    violations.push(format!(
                        "tools/xtask/CairnXtask.exe: sha256 {actual} does not match pinned checksum {expected} in scripts/install-xtask.ps1"
                    ));
                }
            }
        }
        Err(_) => violations.push("tools/xtask/CairnXtask.exe is missing".to_string()),
    }
    let actions_dir = workspace.join(".github/actions");
    if actions_dir.is_dir() {
        let mut queue = vec![actions_dir];
        while let Some(dir) = queue.pop() {
            let entries =
                std::fs::read_dir(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
            for entry in entries {
                let entry = entry.map_err(|err| format!("{}: {err}", dir.display()))?;
                let path = entry.path();
                if path.is_dir() {
                    queue.push(path);
                    continue;
                }
                let rel = path
                    .strip_prefix(workspace)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                if path.extension().is_some_and(|ext| ext == "mjs") {
                    violations.push(format!("{rel}: JavaScript action modules are forbidden"));
                }
                if path
                    .extension()
                    .is_some_and(|ext| ext == "yml" || ext == "yaml")
                {
                    let text = std::fs::read_to_string(&path)
                        .map_err(|err| format!("{}: {err}", path.display()))?;
                    for (idx, line) in text.lines().enumerate() {
                        if line.contains("using: \"node24\"") || line.contains("using: node24") {
                            violations.push(format!(
                                "{rel}:{}: Node 24 action runtime is forbidden",
                                idx + 1
                            ));
                        }
                    }
                }
            }
        }
    }
    let workflows_dir = workspace.join(".github/workflows");
    if workflows_dir.is_dir() {
        let entries = std::fs::read_dir(&workflows_dir)
            .map_err(|err| format!("{}: {err}", workflows_dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|err| format!("{}: {err}", workflows_dir.display()))?;
            let path = entry.path();
            if !path
                .extension()
                .is_some_and(|ext| ext == "yml" || ext == "yaml")
            {
                continue;
            }
            let text = std::fs::read_to_string(&path)
                .map_err(|err| format!("{}: {err}", path.display()))?;
            let rel = path
                .strip_prefix(workspace)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            for (idx, line) in text.lines().enumerate() {
                if line.contains("node --test") {
                    violations.push(format!(
                        "{rel}:{}: node --test invocation is forbidden",
                        idx + 1
                    ));
                }
            }
        }
    }
    Ok(violations)
}

fn normalize_sparse_entry(entry: &str) -> String {
    let mut entry = entry.trim().trim_matches(['\'', '"']).trim_end_matches('/');
    while let Some(rest) = entry.strip_prefix("./") {
        entry = rest;
    }
    entry.strip_prefix('/').unwrap_or(entry).to_string()
}

fn local_action_path(value: &str) -> Option<String> {
    let value = value.trim().trim_matches(['\'', '"']);
    let value = value.strip_prefix("./").unwrap_or(value);
    let value = value.strip_prefix('/').unwrap_or(value);
    value
        .strip_prefix(".github/")
        .map(|rest| format!(".github/{rest}"))
}

fn local_uses_in(text: &str) -> Vec<String> {
    let mut uses = Vec::new();
    for raw in text.lines() {
        let trimmed = strip_ci_comment(raw).trim().to_string();
        let step = trimmed
            .strip_prefix('-')
            .map_or(trimmed.as_str(), str::trim_start);
        if let Some(rest) = step.strip_prefix("uses:")
            && let Some(local) = local_action_path(rest)
        {
            uses.push(local);
        }
    }
    uses
}

pub(super) fn sparse_checkout_violations(
    workflow: &str,
    workflow_path: &str,
    resolve_action: &dyn Fn(&str) -> Option<String>,
) -> Vec<String> {
    #[derive(Default)]
    struct StepScan {
        if_expr: Option<String>,
        is_checkout: bool,
        sparse: Option<Vec<String>>,
        local_action: Option<(usize, String)>,
    }
    struct JobScan {
        name: String,
        steps: Vec<StepScan>,
    }
    let mut violations = Vec::new();
    let mut jobs: Vec<JobScan> = Vec::new();
    let mut in_jobs = false;
    let mut job_indent: Option<usize> = None;
    let mut in_steps = false;
    let mut steps_indent = 0usize;
    let mut step_prop_indent: Option<usize> = None;
    let mut in_sparse = false;
    let mut sparse_indent = 0usize;
    let mut in_block: Option<usize> = None;
    for (idx, raw_line) in workflow.lines().enumerate() {
        let line_no = idx + 1;
        let stripped = strip_ci_comment(raw_line);
        let trimmed = stripped.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = stripped.len() - stripped.trim_start().len();
        if indent == 0 {
            if trimmed == "jobs:" {
                in_jobs = true;
                job_indent = None;
            } else if trimmed.starts_with("jobs:") {
                violations.push(format!("{workflow_path}:{line_no}: unrecognized jobs form"));
                in_jobs = false;
            } else {
                in_jobs = false;
            }
            in_steps = false;
            step_prop_indent = None;
            in_sparse = false;
            in_block = None;
            continue;
        }
        if !in_jobs {
            continue;
        }
        if job_indent.is_none() && indent > 0 {
            job_indent = Some(indent);
        }
        let job_name = (job_indent == Some(indent))
            .then(|| trimmed.split_once(':'))
            .flatten()
            .and_then(|(name_raw, rest)| {
                let name = name_raw.trim().trim_matches(['\'', '"']);
                (!name.is_empty() && !name.contains(' ')).then_some((name, rest))
            });
        if let Some((name, rest)) = job_name {
            if rest.trim().starts_with('{') {
                violations.push(format!("{workflow_path}:{line_no}: unrecognized job form"));
            }
            jobs.push(JobScan {
                name: name.to_string(),
                steps: Vec::new(),
            });
            in_steps = false;
            step_prop_indent = None;
            in_sparse = false;
            in_block = None;
            continue;
        }
        let Some(job) = jobs.last_mut() else {
            continue;
        };
        if in_sparse {
            if indent > sparse_indent {
                if let Some(entries) = job.steps.last_mut().and_then(|s| s.sparse.as_mut()) {
                    entries.push(normalize_sparse_entry(trimmed));
                }
                continue;
            }
            in_sparse = false;
        }
        if let Some(block_indent) = in_block {
            if indent > block_indent {
                continue;
            }
            in_block = None;
        }
        if in_steps && indent <= steps_indent {
            in_steps = false;
            step_prop_indent = None;
        }
        if !in_steps {
            if trimmed == "steps:" {
                in_steps = true;
                steps_indent = indent;
                step_prop_indent = None;
            }
            continue;
        }
        let starts_dash = trimmed.starts_with("- ") || trimmed == "-";
        if starts_dash && step_prop_indent.is_none_or(|p| indent <= p) {
            job.steps.push(StepScan::default());
            step_prop_indent = Some(indent + 2);
        }
        let step = trimmed.strip_prefix('-').map_or(trimmed, str::trim_start);
        if let Some(rest) = step.strip_prefix("if:") {
            let at_step_level = starts_dash || step_prop_indent.is_none_or(|p| indent <= p);
            if at_step_level {
                let cond = rest.trim().trim_matches(['\'', '"']).to_string();
                if job.steps.is_empty() {
                    job.steps.push(StepScan::default());
                }
                if let Some(cur) = job.steps.last_mut() {
                    cur.if_expr = (!cond.is_empty()).then_some(cond);
                }
            }
            continue;
        }
        if let Some(rest) = step.strip_prefix("sparse-checkout:") {
            if job.steps.is_empty() {
                job.steps.push(StepScan::default());
            }
            if let Some(cur) = job.steps.last_mut() {
                let entries = cur.sparse.get_or_insert_with(Vec::new);
                in_sparse = true;
                sparse_indent = indent;
                let rest = rest.trim();
                if let Some(list) = rest.strip_prefix('[') {
                    let inner = list.trim_end_matches(']');
                    for entry in inner.split(',') {
                        let entry = normalize_sparse_entry(entry);
                        if !entry.is_empty() {
                            entries.push(entry);
                        }
                    }
                } else if !rest.is_empty() && !matches!(rest, "|" | ">" | "|-" | ">-" | "|+" | ">+")
                {
                    entries.push(normalize_sparse_entry(rest));
                }
            }
            continue;
        }
        if let Some(rest) = step.strip_prefix("uses:") {
            let value = rest.trim();
            let need_new = job
                .steps
                .last()
                .is_none_or(|cur| cur.is_checkout || cur.local_action.is_some());
            if need_new {
                job.steps.push(StepScan::default());
            }
            if let Some(cur) = job.steps.last_mut() {
                if value.contains("actions/checkout") {
                    cur.is_checkout = true;
                } else if let Some(local) = local_action_path(value) {
                    cur.local_action = Some((line_no, local));
                }
            }
            continue;
        }
        if let Some((_, value)) = trimmed.split_once(':') {
            let value = value.trim();
            if matches!(value, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
                in_block = Some(indent);
            }
        }
    }
    struct LocalUse<'a> {
        line_no: usize,
        root_local: String,
        sparse_entries: Option<&'a Vec<String>>,
        checkout_if: Option<&'a str>,
        step_if: Option<&'a str>,
    }
    for job in &jobs {
        let mut active_sparse: Option<&Vec<String>> = None;
        let mut active_checkout_if: Option<&str> = None;
        let mut local_uses: Vec<LocalUse<'_>> = Vec::new();
        for step in &job.steps {
            if step.is_checkout {
                active_sparse = step.sparse.as_ref();
                active_checkout_if = step.if_expr.as_deref();
                continue;
            }
            if let Some((line_no, local)) = &step.local_action {
                local_uses.push(LocalUse {
                    line_no: *line_no,
                    root_local: local.clone(),
                    sparse_entries: active_sparse,
                    checkout_if: active_checkout_if,
                    step_if: step.if_expr.as_deref(),
                });
            }
        }
        for LocalUse {
            line_no,
            root_local,
            sparse_entries,
            checkout_if,
            step_if,
        } in local_uses
        {
            if let Some(cond) = checkout_if {
                let guarded = step_if.is_some_and(|expr| expr.contains(cond));
                if !guarded {
                    violations.push(format!(
                        "{workflow_path}:{line_no}: job `{}` uses local action `{root_local}` without a step `if` matching conditional checkout `{cond}`",
                        job.name
                    ));
                }
            }
            let mut visited: BTreeSet<String> = BTreeSet::new();
            let mut queue: Vec<String> = vec![root_local];
            let mut head = 0;
            while head < queue.len() {
                let local = queue[head].clone();
                head += 1;
                if !visited.insert(local.clone()) {
                    continue;
                }
                let covered = match sparse_entries {
                    Some(entries) => entries.iter().any(|entry| {
                        let entry = entry.trim_end_matches('/');
                        entry == "." || local == entry || local.starts_with(&format!("{entry}/"))
                    }),
                    None => true,
                };
                if !covered {
                    violations.push(format!(
                        "{workflow_path}:{line_no}: job `{}` sparse-checkout does not include local action `{local}`",
                        job.name
                    ));
                }
                if let Some(action_text) = resolve_action(&local) {
                    for nested in local_uses_in(&action_text) {
                        if !visited.contains(&nested) {
                            queue.push(nested);
                        }
                    }
                }
            }
        }
    }
    violations
}

pub(super) fn workflow_sparse_violations(
    workflows_dir: &std::path::Path,
) -> Result<Vec<String>, String> {
    if !workflows_dir.is_dir() {
        return Ok(vec![".github/workflows is missing".to_string()]);
    }
    let root = workflows_dir
        .parent()
        .and_then(|p| p.parent())
        .unwrap_or(workflows_dir);
    let resolve_action = |local: &str| -> Option<String> {
        ["action.yml", "action.yaml"]
            .iter()
            .find_map(|ext| std::fs::read_to_string(root.join(local).join(ext)).ok())
    };
    let mut names: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(workflows_dir)
        .map_err(|err| format!("{}: {err}", workflows_dir.display()))?
    {
        let entry = entry.map_err(|err| format!("{}: {err}", workflows_dir.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".yml") || name.ends_with(".yaml") {
            names.push(name);
        }
    }
    names.sort();
    let mut violations = Vec::new();
    for name in names {
        let path = workflows_dir.join(&name);
        let text =
            std::fs::read_to_string(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        violations.extend(sparse_checkout_violations(
            &text,
            &format!(".github/workflows/{name}"),
            &resolve_action,
        ));
    }
    Ok(violations)
}

pub(super) fn publish_guard_violations(workspace: &std::path::Path) -> Result<Vec<String>, String> {
    if !workspace.join("crates/cairn-shared").is_dir() {
        return Ok(Vec::new());
    }
    let root_manifest = workspace.join("Cargo.toml");
    let root_text = std::fs::read_to_string(&root_manifest)
        .map_err(|err| format!("{}: {err}", root_manifest.display()))?;
    if root_text.contains("publish = false") {
        Ok(Vec::new())
    } else {
        Ok(vec![
            "workspace publish must stay false while crates/cairn-shared sources are included textually"
                .to_string(),
        ])
    }
}

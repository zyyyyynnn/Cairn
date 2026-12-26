<!--
PR Title Convention (Conventional Commits, written in English):
  <type>[optional scope]: <short description>
  Examples:
    feat(core): support USN journal fast forward recovery
    fix(app): prevent virtual table blank page on rapid scrolling
    perf(ntfs): optimize MFT record parsing throughput
    refactor(service): isolate debounce accumulator state
    docs(spec): update IPC protocol timing requirements

Write PR titles and descriptions in English.
-->

## Summary

<!-- Summarize the motivation and key logic. Diagrams, diff sketches, or call/component trees are welcome. -->

```text
<!-- Example: call tree, component tree, or pseudocode -->
```

## Evidence

<!-- For CI scheduling or cache changes, compare runs with the same coverage and cache state using ./scripts/xtask.ps1 ci-timing RUN_ID. Include wall time, total job time and the limiting job. -->
- **Before:** <!-- Prior behavior: failure output, reproduction log, or screenshot -->
- **After:** <!-- Updated behavior: passing test output, benchmark result, or screenshot -->

## Merge Danger

- **Door:** <!-- two-way (low risk, easily reversible) or one-way (destructive or irreversible state change) -->
- **Blast Radius:** <!-- Affected scope, e.g., isolated, core-engine, ipc-protocol, ui-layout -->
- **Ramifications:** <!-- External impact, fallback options, or rollback plan -->

## Related Issues

<!-- Linked issues, e.g., Closes #12, Fixes #34 -->

## Changelog

<!--
- Add user-facing changes (features, improvements, performance, bug fixes, breaking changes) in English under `## Unreleased` in root `CHANGELOG.md`.
- Keep only populated categories in this exact order: Breaking changes / Notable changes / New features / Improvements / Performance improvements / Bug fixes.
- Do not include PR numbers, issue numbers (`#<num>`), internal file paths, or internal implementation details.
- Do not add entries for pure dependency bumps, docs, CI, tests, or internal refactoring.
-->

- [ ] Updated `CHANGELOG.md` (`## Unreleased`), or this PR is a non-user-facing change (dependencies, docs, CI, tests, or internal refactor).

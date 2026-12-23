# Changelog

All notable user-facing changes to Cairn are documented in this file.

## Unreleased

### Improvements

- Tighten desktop interaction states: keyboard focus rings on icon and ghost controls, confirmation actions that stay busy without losing retry, folder-path errors next to the field, and disabled navigation or index controls that explain why they cannot run.
- Move in-app updates onto the signed NSH manifest: TSX-only fixes now arrive as signed OTA packages with automatic rollback, and full upgrades are verified against the manifest before the installer runs.
- Refresh desktop controls, menus, overlays, theme tokens, and ease-out motion on the Native Shell 0.10 UI baseline.
- Show primary keyboard shortcut hints in the result row context menu and announce toast severity with alert/status accessibility roles.

### Bug fixes

- Clear the previous row selection as soon as the sort order changes, even while new results are loading.
- Handle Escape once when closing the folder or journal dialog from its input field.
- Keep result activation, context menus, and file commands inert while a modal dialog is open, and reject missing or inaccessible open targets with localized toast errors instead of native Windows error dialogs.

## [0.1.4] - 2026-12-14

### Improvements

- Rebuild the search window, installer, and uninstaller on Native Shell (NSH). Search scope is chosen from the scope selector at the left of the search box instead of a separate chip.

## [0.1.3] - 2026-12-08

### Improvements

- Index folder-source files in full-text content search, including watcher events, rescan reconciliation, and removal cleanup.
- Reject stale configuration revisions: `SetConfig` submissions based on an outdated revision now conflict instead of overwriting newer settings; clients re-read the current configuration and retry.
- Harden worker startup isolation: the extraction worker now launches with a privilege-stripped token inside its kill-on-close Job Object, failing closed with no unisolated fallback.
- Live refresh: the results table now updates automatically when the index changes, preserving scroll, selection, and focus, instead of staying stale until a manual refresh.

### Bug fixes

- Prevent content-indexing batches from committing partial deletions on indexing errors, and terminate lingering worker child processes on normal exit so indexing runs cannot hang waiting on inherited pipe handles.
- Guard extended-property string compaction, multi-run NTFS extent reads, and MP4 metadata extraction against truncated data, dangling references, and malformed signed date filters.
- Fix search session cancellation and TTL tracking, preserve authoritative settings on configuration revision conflicts, and continue hardening remaining data directories if an earlier directory step fails.
- Fix desktop results-table refresh when result counts shrink past the current scroll offset, guard asynchronous content-action refreshes, and fall back cleanly when a locale bundle is corrupt.
- Fix registry PATH cleanup buffer sizing during uninstall and preserve staged installer payloads if moving into place fails.

## [0.1.2] - 2026-12-05

### Improvements

- Surface degraded volume warnings as deduplicated, auto-dismissing status toasts instead of a persistent sidebar warning row.
- Progress in-app updates inline through the Help and tray menus with clearer failure feedback and responsive installer handoff.

### Bug fixes

- Complete NTFS volume indexing when the Master File Table spans multiple attribute records, preventing partial index baselines and stalled rebuild loops.
- Smooth the installer and uninstaller progress bar: it now follows MSI progress ticks without jumping, the indeterminate sweep moves at a constant speed and morphs into the determinate fill, completion glides to 100%, and the install-folder notice crossfades instead of swapping abruptly.

## [0.1.1] - 2026-12-05

### Bug fixes

- Cleanly close the tray icon when launching an in-app update and remove downloaded update installers after completion or cancellation.

## [0.1.0] - 2026-12-05

### New features

- Add real-time NTFS volume indexing and incremental USN journal synchronization with persistent index snapshots, directory size aggregation, and explicit volume sync status reporting.
- Add configurable folder indexing sources alongside NTFS volumes, with scheduled rescans, per-source scoping, and a bounded read-only index change journal.
- Add structured query syntax with boolean operators, grouping, wildcards, regular expressions, size and date filters, attribute and structural filters, pinyin and diacritic/punctuation/whitespace options, quick-filter macros, and multi-key sorting.
- Add optional full-text content search for plain text, source code, PDF, DOCX, XLSX, and PPTX documents with mixed CJK/Latin tokenization and match snippet highlights.
- Add optional extended-property indexing and columns for media duration, author, tags, image/video dimensions, and frame rate.
- Add a Windows desktop application featuring a virtualized multi-column results table, column visibility and width persistence, keyboard-first navigation, IME composition support, bilingual English and Simplified Chinese UI, light/dark/system themes, and Windows Recycle Bin browsing and management.
- Add single-instance desktop lifecycle integration with system tray controls, a global show/hide hotkey, close-to-tray behavior, and optional launch at Windows sign-in.
- Add the command-line client for live queries, status inspection, source/property/journal management, CSV and JSON export, and offline MFT image import.
- Add the unified Windows MSI and setup installer with background service registration and verified in-app self-updates.

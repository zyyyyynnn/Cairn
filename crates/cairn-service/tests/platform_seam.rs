// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use cairn_core::engine::CancellationToken;
use cairn_core::property_store::{PropertyKind, SourceId};
use cairn_core::query::QueryDegradedReason;
use cairn_core::sort::{SortColumn, SortDirection, SortSpec};
use cairn_core::syntax::QueryDefaults;
use cairn_core::{
    FLAG_HIDDEN, FLAG_READONLY, FLAG_REPARSE_POINT, FLAG_SYSTEM, WIN32_ATTR_ARCHIVE,
    WIN32_ATTR_HIDDEN, WIN32_ATTR_READONLY, WIN32_ATTR_REPARSE_POINT, WIN32_ATTR_SYSTEM,
};
use cairn_ntfs::mft::ExtractedItem;
use cairn_ntfs::volume_identity::VolumeIdentity;
use cairn_protocol::status::{ContentIndexState, JournalChangeKind, SourceKind, VolumeState};
use cairn_service::config::ServiceConfig;
use cairn_service::sync_engine::MultiVolumeEngine;
use cairn_service::sync_engine::folder_source::{
    FOLDER_CHANGE_BUFFER_CAP, FolderSource, FolderWatchEvent,
};
use cairn_service::sync_engine::index_journal::{
    INDEX_JOURNAL_MAX_BYTES, INDEX_JOURNAL_MAX_ENTRIES, IndexJournal, IndexJournalChange,
};
use cairn_service::sync_engine::{RefreshedRecordMetadata, VolumeIndex};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;
use tempfile::tempdir;

fn cairn_worker_exe() -> PathBuf {
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let name = if cfg!(windows) {
        "CairnWorker.exe"
    } else {
        "CairnWorker"
    };
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(std::path::Path::parent)
                .expect("workspace root")
                .join("target")
        },
        PathBuf::from,
    );
    let candidate = target.join(profile).join(name);
    if candidate.is_file() {
        return candidate;
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1) {
            let fallback = ancestor.join(name);
            if fallback.is_file() {
                return fallback;
            }
        }
    }
    panic!(
        "CairnWorker executable must exist at {} (build cairn-worker first)",
        candidate.display()
    );
}

fn minimal_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 6, 0, 0, 0]);
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(b"IEND");
    out.extend_from_slice(&[0; 4]);
    out
}

fn wait_for_folder_scan(engine: &MultiVolumeEngine, minimum: u64) {
    engine
        .wait_for_folder_source_snapshot(
            |snapshot| {
                snapshot.sources.iter().any(|source| {
                    source.kind == SourceKind::Folder
                        && source.indexed_count >= minimum
                        && source.status == VolumeState::Synced
                })
            },
            Duration::from_secs(10),
        )
        .expect("folder source scan");
}

fn wait_for_folder_scans(engine: &MultiVolumeEngine, minimum: usize) {
    engine
        .wait_for_folder_source_snapshot(
            |snapshot| {
                let folders: Vec<_> = snapshot
                    .sources
                    .iter()
                    .filter(|source| source.kind == SourceKind::Folder)
                    .collect();
                folders.len() >= minimum
                    && folders.iter().all(|source| {
                        source.indexed_count > 0 && source.status == VolumeState::Synced
                    })
            },
            Duration::from_secs(10),
        )
        .expect("folder source scans");
}

fn wait_for_live_folder_watchers(engine: &MultiVolumeEngine, minimum: usize) {
    engine
        .wait_for_folder_source_snapshot(
            |snapshot| {
                snapshot
                    .sources
                    .iter()
                    .filter(|source| source.kind == SourceKind::Folder && source.live_watch_enabled)
                    .count()
                    >= minimum
            },
            Duration::from_secs(10),
        )
        .expect("folder watchers");
}

fn wait_for_folder_index_count(engine: &MultiVolumeEngine, source_id: SourceId, minimum: u64) {
    engine
        .wait_for_folder_source_snapshot(
            |snapshot| {
                snapshot
                    .sources
                    .iter()
                    .any(|source| source.source_id == source_id && source.indexed_count >= minimum)
            },
            Duration::from_secs(10),
        )
        .expect("folder watcher indexing");
}

fn property_refresh_path_epoch(
    engine: &MultiVolumeEngine,
    source_id: SourceId,
    path: &std::path::Path,
) -> u64 {
    let path = path.to_string_lossy().to_ascii_lowercase();
    engine
        .folder_source_snapshot()
        .property_refresh
        .get(&source_id)
        .and_then(|refresh| {
            refresh
                .recent
                .iter()
                .rev()
                .find(|batch| batch.paths.iter().any(|candidate| candidate == &path))
                .map(|batch| batch.epoch)
        })
        .unwrap_or(0)
}

fn wait_for_property_refresh_epoch(engine: &MultiVolumeEngine, source_id: SourceId, minimum: u64) {
    engine
        .wait_for_folder_source_snapshot(
            |snapshot| {
                snapshot
                    .property_refresh
                    .get(&source_id)
                    .map(|refresh| refresh.epoch)
                    .unwrap_or(0)
                    >= minimum
            },
            Duration::from_secs(10),
        )
        .expect("folder property refresh");
}

fn run_property_extraction_after_change(
    engine: &MultiVolumeEngine,
    source_id: SourceId,
    path: &std::path::Path,
    after_epoch: u64,
) {
    let path = path.to_string_lossy().to_ascii_lowercase();
    engine
        .wait_for_folder_source_snapshot(
            |snapshot| {
                snapshot
                    .property_refresh
                    .get(&source_id)
                    .is_some_and(|refresh| {
                        refresh.recent.iter().any(|batch| {
                            batch.epoch > after_epoch
                                && batch.paths.iter().any(|candidate| candidate == &path)
                        })
                    })
            },
            Duration::from_secs(10),
        )
        .expect("folder property refresh");
    engine
        .run_property_extraction_with_worker(&cairn_worker_exe(), Duration::from_secs(10))
        .expect("isolated extraction");
}

fn assert_property_query_total(engine: &MultiVolumeEngine, query: &str, expected_total: usize) {
    let cancel = CancellationToken::new();
    let outcome = engine.execute_search_multi(
        query,
        &QueryDefaults::default(),
        &SortSpec::single(SortColumn::Name, SortDirection::Ascending),
        &cancel,
    );
    assert_eq!(
        outcome.total, expected_total,
        "property refresh did not reach {expected_total} results for {query}"
    );
}

#[test]
fn a_folder_source_scope_limits_and_lists_only_that_source() {
    use cairn_service::sync_engine::MatchSet;

    let temp = tempdir().expect("tempdir");
    let left = temp.path().join("left");
    let right = temp.path().join("right");
    let service = temp.path().join("service");
    fs::create_dir_all(&left).unwrap();
    fs::create_dir_all(&right).unwrap();
    fs::write(left.join("report-left.txt"), "left").unwrap();
    fs::write(right.join("report-right.txt"), "right").unwrap();
    let engine = MultiVolumeEngine::with_paths(
        &service.join("index"),
        &service.join("content"),
        &service.join("service.toml"),
        vec![],
        ServiceConfig::default(),
    );
    let left_id = engine.add_folder_source(&left, false).unwrap().source_id;
    engine.add_folder_source(&right, false).unwrap();
    wait_for_folder_scans(&engine, 2);

    let cancel = CancellationToken::new();
    let scoped = engine.execute_search_multi_scoped(
        "report",
        &QueryDefaults::default(),
        &SortSpec::default(),
        &cancel,
        Some(left_id),
    );
    assert_eq!(scoped.total, 1);
    let MatchSet::Items(items) = &scoped.rows else {
        panic!("a text query materializes its matches");
    };
    assert_eq!(items[0].source_id, left_id);

    let scoped_all = engine.execute_search_multi_scoped(
        "",
        &QueryDefaults::default(),
        &SortSpec::default(),
        &cancel,
        Some(left_id),
    );
    assert_eq!(
        scoped_all.total, 1,
        "an empty query lists only the scoped source"
    );

    let unscoped = engine.execute_search_multi_scoped(
        "report",
        &QueryDefaults::default(),
        &SortSpec::default(),
        &cancel,
        None,
    );
    assert_eq!(unscoped.total, 2, "an unscoped query still spans sources");
}

#[test]
fn folder_source_scans_updates_incrementally_and_recovers_on_buffer_overflow() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path().join("workspace");
    let external = temp.path().join("external_loop");
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::create_dir_all(&external).unwrap();
    fs::write(root.join("alpha.txt"), "hello").unwrap();
    fs::write(root.join("sub\\beta.md"), "world").unwrap();
    fs::write(external.join("loop_target.txt"), "skip me").unwrap();

    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(root.join("junction_out"))
        .arg(&external)
        .output()
        .expect("mklink /J");
    assert!(status.status.success(), "mklink /J failed");

    let mut source = FolderSource::new(SourceId(1000), &root).expect("folder source");
    source.rescan(&[]).expect("rescan");
    assert_eq!(source.to_summary().status, VolumeState::SnapshotMode);
    assert!(
        source.live_count() >= 4,
        "expected root + sub + junction + 2 files"
    );

    let names: Vec<&str> = source
        .records()
        .iter()
        .filter(|r| !r.is_tombstone())
        .map(|r| source.arena().get_name(r.name_offset, r.name_len))
        .collect();
    assert!(names.contains(&"alpha.txt"));
    assert!(names.contains(&"beta.md"));
    assert!(!names.contains(&"loop_target.txt"));

    let source_root = PathBuf::from(source.display_root());
    let new_file = source_root.join("sub\\gamma.txt");
    fs::write(&new_file, "added incrementally").unwrap();
    let mut journal = IndexJournal::new(true);
    let overflowed = source.apply_folder_events(
        &[FolderWatchEvent::Added(new_file.clone())],
        Some(&mut journal),
        1_700_000_001,
    );
    assert!(!overflowed.needs_rescan);
    assert_eq!(overflowed.changed_records.len(), 1);
    assert!(
        source.records().iter().any(|r| !r.is_tombstone()
            && source.arena().get_name(r.name_offset, r.name_len) == "gamma.txt")
    );
    assert_eq!(journal.status().entry_count, 1);

    let removed = source.apply_folder_events(
        &[FolderWatchEvent::Removed(new_file.clone())],
        Some(&mut journal),
        1_700_000_002,
    );
    assert!(!removed.needs_rescan);
    assert_eq!(
        removed.changed_records.len(),
        1,
        "the removed record must be reported for property cleanup"
    );

    fs::write(source_root.join("delta.txt"), "missed during overflow").unwrap();
    let mut burst = Vec::with_capacity(FOLDER_CHANGE_BUFFER_CAP + 1);
    for idx in 0..=FOLDER_CHANGE_BUFFER_CAP {
        burst.push(FolderWatchEvent::Modified(
            root.join(format!("phantom-{idx}.txt")),
        ));
    }
    assert!(
        source
            .apply_folder_events(&burst, Some(&mut journal), 1_700_000_002)
            .needs_rescan,
        "exceeding FOLDER_CHANGE_BUFFER_CAP must trigger fallback rescan"
    );
    source.rescan(&[]).expect("overflow fallback rescan");
    assert!(
        source.records().iter().any(|r| !r.is_tombstone()
            && source.arena().get_name(r.name_offset, r.name_len) == "delta.txt")
    );

    fs::remove_dir_all(&root).unwrap();
    assert!(source.rescan(&[]).is_err());
    assert_eq!(source.to_summary().status, VolumeState::Offline);
}

#[test]
fn engine_folder_source_watch_and_persistence_work_end_to_end() {
    let dir = tempdir().expect("tempdir");
    let watch_root = dir.path().join("notes");
    fs::create_dir_all(&watch_root).unwrap();
    fs::write(watch_root.join("initial.md"), "# Start").unwrap();

    let mut config = ServiceConfig {
        excluded_paths: Vec::new(),
        content_excluded_paths: Vec::new(),
        ..Default::default()
    };
    let engine = MultiVolumeEngine::with_paths(
        &dir.path().join("index"),
        &dir.path().join("content"),
        &dir.path().join("service.toml"),
        vec![],
        config.clone(),
    );

    let added = engine
        .add_folder_source(&watch_root, false)
        .expect("add folder source");
    assert_eq!(added.kind, SourceKind::Folder);
    wait_for_folder_scan(&engine, 1);
    wait_for_live_folder_watchers(&engine, 1);

    let created = watch_root.join("live_watch_target.txt");
    let indexed_before_create = engine
        .get_sources()
        .into_iter()
        .find(|source| source.source_id == added.source_id)
        .expect("folder source summary")
        .indexed_count;
    fs::write(&created, "watched").unwrap();
    wait_for_folder_index_count(&engine, added.source_id, indexed_before_create + 1);

    let cancel = CancellationToken::new();
    let outcome = engine.execute_search_multi(
        "live_watch_target.txt",
        &QueryDefaults::default(),
        &SortSpec::default(),
        &cancel,
    );
    assert!(outcome.total >= 1);

    let entries = engine.get_index_journal(0, 100);
    assert!(
        entries
            .iter()
            .any(|e| e.path.contains("live_watch_target.txt")),
        "live folder event must appear in read-only IndexJournal: {entries:?}"
    );

    config.folder_sources = vec![watch_root.to_string_lossy().into_owned()];
    let restarted = MultiVolumeEngine::with_paths(
        &dir.path().join("index"),
        &dir.path().join("content"),
        &dir.path().join("service.toml"),
        vec![],
        config,
    );
    restarted.ensure_folder_sources_loaded();
    let sources = restarted.get_sources();
    assert!(
        sources.iter().any(|s| s.kind == SourceKind::Folder),
        "restarted engine must reload configured folder_sources"
    );
}

#[test]
fn index_journal_enforces_entry_and_byte_caps_and_drops_memory_when_disabled() {
    let mut journal = IndexJournal::new(true);
    assert_eq!(journal.status().entry_count, 0);

    for i in 0..(INDEX_JOURNAL_MAX_ENTRIES + 25) {
        journal.push(IndexJournalChange {
            source_id: SourceId(2),
            frn: i as u64 + 1,
            kind: JournalChangeKind::Created,
            path: format!("C:\\f{i}"),
            old_path: None,
            timestamp_ts: 100,
        });
    }
    let st = journal.status();
    assert_eq!(st.entry_count, INDEX_JOURNAL_MAX_ENTRIES);
    assert_eq!(st.oldest_seq, 26);
    assert_eq!(st.newest_seq, (INDEX_JOURNAL_MAX_ENTRIES + 25) as u64);

    let page = journal.query(25, 3);
    assert_eq!(page.len(), 3);
    assert_eq!(page[0].seq, 26);

    let mut sized_journal = IndexJournal::new(true);
    let long_path = format!("C:\\{}\\{}.bin", "segment\\".repeat(120), "payload");
    let count = (INDEX_JOURNAL_MAX_BYTES / long_path.len()) + 500;
    for i in 0..count {
        sized_journal.push(IndexJournalChange {
            source_id: SourceId(2),
            frn: i as u64 + 1,
            kind: JournalChangeKind::Renamed,
            path: format!("{long_path}_{i}"),
            old_path: Some(format!("{long_path}_old_{i}")),
            timestamp_ts: 200,
        });
    }
    let sized_status = sized_journal.status();
    assert!(
        sized_status.resident_bytes <= INDEX_JOURNAL_MAX_BYTES,
        "resident bytes {} exceeded cap {}",
        sized_status.resident_bytes,
        INDEX_JOURNAL_MAX_BYTES
    );
    assert!(sized_status.oldest_seq > 1);

    sized_journal.set_enabled(false);
    let disabled = sized_journal.status();
    assert!(!disabled.enabled);
    assert_eq!(disabled.entry_count, 0);
    assert_eq!(disabled.resident_bytes, 0);
}

#[test]
fn volume_identity_guid_mismatch_prevents_reusing_stale_drive_letter_cache() {
    let mut vol = VolumeIndex::new('E');
    vol.set_identity(VolumeIdentity {
        drive_letter: Some('E'),
        mount_point: "E:\\".to_string(),
        volume_guid: r"\\?\Volume{11111111-1111-1111-1111-111111111111}\".to_string(),
        volume_serial: 0xAA11_BB22,
    });
    assert!(vol.matches_volume_identity(&VolumeIdentity {
        drive_letter: Some('E'),
        mount_point: "E:\\".to_string(),
        volume_guid: r"\\?\Volume{11111111-1111-1111-1111-111111111111}\".to_string(),
        volume_serial: 0xAA11_BB22,
    }));
    assert!(
        !vol.matches_volume_identity(&VolumeIdentity {
            drive_letter: Some('E'),
            mount_point: "E:\\".to_string(),
            volume_guid: r"\\?\Volume{22222222-2222-2222-2222-222222222222}\".to_string(),
            volume_serial: 0xAA11_BB22,
        }),
        "same drive letter + serial under a different Volume GUID must be treated as a distinct volume"
    );
}

#[test]
fn apply_refreshed_metadata_synchronizes_all_indexed_attribute_bits() {
    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![ExtractedItem {
        frn: 55,
        parent_frn: 0,
        name: "attr_test.txt".to_string(),
        is_dir: false,
        size: 10,
        created_ts: 1,
        modified_ts: 1,
        flags: FLAG_HIDDEN | FLAG_SYSTEM,
        is_reparse_point: false,
    }]);

    vol.apply_refreshed_metadata(RefreshedRecordMetadata {
        index: 0,
        frn: 55,
        size: 42,
        created_ts: 1,
        modified_ts: 2,
        win32_attributes: WIN32_ATTR_READONLY | WIN32_ATTR_REPARSE_POINT | WIN32_ATTR_ARCHIVE,
    });
    let rec = vol.records()[0];
    assert!(!rec.is_hidden(), "cleared Hidden attribute must not linger");
    assert!(
        (rec.flags & FLAG_SYSTEM) == 0,
        "cleared System attribute must not linger"
    );
    assert!(
        (rec.flags & FLAG_READONLY) != 0,
        "new ReadOnly attribute must be set"
    );
    assert!(
        (rec.flags & FLAG_REPARSE_POINT) != 0,
        "new ReparsePoint bit must be set"
    );

    vol.apply_refreshed_metadata(RefreshedRecordMetadata {
        index: 0,
        frn: 55,
        size: 42,
        created_ts: 1,
        modified_ts: 3,
        win32_attributes: WIN32_ATTR_HIDDEN | WIN32_ATTR_SYSTEM,
    });
    let updated = vol.records()[0];
    assert!(updated.is_hidden());
    assert!((updated.flags & FLAG_SYSTEM) != 0);
    assert!((updated.flags & FLAG_READONLY) == 0);
}

#[test]
fn property_index_degrades_explicitly_when_off_and_handles_missing_worker_cleanly() {
    let temp = tempdir().expect("tempdir");
    let media_dir = temp.path().join("media");
    fs::create_dir_all(&media_dir).unwrap();
    let good_png = media_dir.join("banner.png");
    fs::write(&good_png, minimal_png_bytes(1920, 1080)).unwrap();

    let config = ServiceConfig {
        excluded_paths: Vec::new(),
        content_excluded_paths: Vec::new(),
        property_index_enabled: false,
        ..Default::default()
    };
    let service_dir = temp.path().join("service");
    let engine = MultiVolumeEngine::with_paths(
        &service_dir.join("index"),
        &service_dir.join("content"),
        &service_dir.join("service.toml"),
        vec![],
        config,
    );
    engine.add_folder_source(&media_dir, false).unwrap();
    wait_for_folder_scan(&engine, 1);

    let cancel = CancellationToken::new();
    let disabled_outcome = engine.execute_search_multi(
        "dimensions:1920x1080",
        &QueryDefaults::default(),
        &SortSpec::single(SortColumn::Dimensions, SortDirection::Descending),
        &cancel,
    );
    assert_eq!(
        disabled_outcome.degraded,
        Some(QueryDegradedReason::PropertyIndexDisabled {
            requested: vec![PropertyKind::Dimensions],
        })
    );
    assert_eq!(engine.memory_footprint().property_store_bytes, 0);

    engine.set_property_index_enabled(true);
    let missing_worker = temp.path().join("missing-worker.exe");
    let status = engine
        .run_property_extraction_with_worker(&missing_worker, Duration::from_secs(5))
        .expect("worker invocation failure stays contained");
    assert!(status.enabled);
    assert_eq!(status.indexed_records, 0);
    assert_eq!(engine.memory_footprint().property_store_bytes, 0);
    assert!(
        matches!(status.state, ContentIndexState::Error(_)),
        "{status:?}"
    );

    let retry = engine.set_property_index_enabled(true);
    assert!(matches!(retry.state, ContentIndexState::Backfilling { .. }));
    let retry_status = engine
        .run_property_extraction_with_worker(&missing_worker, Duration::from_secs(5))
        .expect("worker invocation failure stays contained");
    assert!(matches!(retry_status.state, ContentIndexState::Error(_)));

    let unrelated = media_dir.join("notes.txt");
    fs::write(&unrelated, b"plain text").unwrap();
    let empty_pass = engine
        .run_property_extraction_with_worker(&missing_worker, Duration::from_secs(5))
        .expect("worker invocation failure stays contained");
    assert!(matches!(empty_pass.state, ContentIndexState::Error(_)));

    let cfg = engine.get_config();
    engine.update_config(cfg);
    assert!(matches!(
        engine.property_index_status().state,
        ContentIndexState::Backfilling { .. }
    ));

    engine.set_property_index_enabled(false);
    assert!(!engine.property_index_status().enabled);
    assert_eq!(engine.memory_footprint().property_store_bytes, 0);
}

#[test]
#[ignore = "requires target/debug/CairnWorker.exe"]
fn property_index_extracts_through_real_worker_and_recovers_from_corrupt_files() {
    let temp = tempdir().expect("tempdir");
    let media_dir = temp.path().join("media");
    let service_dir = temp.path().join("service");
    fs::create_dir_all(&media_dir).unwrap();
    let good_png = media_dir.join("banner.png");
    let corrupt_png = media_dir.join("broken.png");
    let corrupt_target_png = media_dir.join("corrupt-target.png");
    fs::write(&good_png, minimal_png_bytes(1920, 1080)).unwrap();
    fs::write(&corrupt_png, b"not a valid png image payload").unwrap();
    fs::write(&corrupt_target_png, minimal_png_bytes(512, 512)).unwrap();

    let config = ServiceConfig {
        excluded_paths: Vec::new(),
        content_excluded_paths: Vec::new(),
        property_index_enabled: false,
        ..Default::default()
    };
    let engine = MultiVolumeEngine::with_paths(
        &service_dir.join("index"),
        &service_dir.join("content"),
        &service_dir.join("service.toml"),
        vec![],
        config,
    );
    let media_source_id = engine
        .add_folder_source(&media_dir, false)
        .unwrap()
        .source_id;
    wait_for_folder_scan(&engine, 3);
    wait_for_property_refresh_epoch(&engine, media_source_id, 1);

    let cancel = CancellationToken::new();
    engine.set_property_index_enabled(true);
    engine
        .run_property_extraction_with_worker(&cairn_worker_exe(), Duration::from_secs(10))
        .expect("isolated extraction");

    let prop_status = engine.property_index_status();
    assert!(prop_status.enabled);
    assert!(
        prop_status.indexed_records >= 1,
        "worker extraction produced no records: {prop_status:?}"
    );
    assert!(engine.memory_footprint().property_store_bytes > 0);

    let enabled_outcome = engine.execute_search_multi(
        "dimensions:1920x1080",
        &QueryDefaults::default(),
        &SortSpec::single(SortColumn::Dimensions, SortDirection::Descending),
        &cancel,
    );
    assert_eq!(enabled_outcome.degraded, None);
    assert_eq!(enabled_outcome.total, 1);

    wait_for_live_folder_watchers(&engine, 1);
    let before_modify = property_refresh_path_epoch(&engine, media_source_id, &good_png);
    fs::write(&good_png, minimal_png_bytes(640, 480)).unwrap();
    run_property_extraction_after_change(&engine, media_source_id, &good_png, before_modify);
    assert_property_query_total(&engine, "dimensions:640x480", 1);
    assert_property_query_total(&engine, "dimensions:1920x1080", 0);
    assert_eq!(
        engine.property_index_status().indexed_records,
        2,
        "the modified record must replace its slot, not add a second one"
    );

    let sibling_png = media_dir.join("keep.png");
    let before_create = property_refresh_path_epoch(&engine, media_source_id, &sibling_png);
    fs::write(&sibling_png, minimal_png_bytes(1024, 768)).unwrap();
    run_property_extraction_after_change(&engine, media_source_id, &sibling_png, before_create);
    assert_property_query_total(&engine, "dimensions:1024x768", 1);
    assert_eq!(engine.property_index_status().indexed_records, 3);

    let before_corrupt = property_refresh_path_epoch(&engine, media_source_id, &corrupt_target_png);
    fs::write(
        &corrupt_target_png,
        b"corrupt image payload without headers",
    )
    .unwrap();
    run_property_extraction_after_change(
        &engine,
        media_source_id,
        &corrupt_target_png,
        before_corrupt,
    );
    assert_eq!(engine.property_index_status().indexed_records, 2);
    assert_property_query_total(&engine, "dimensions:512x512", 0);
    assert_property_query_total(&engine, "dimensions:1024x768", 1);
    assert_eq!(
        engine.property_index_status().state,
        ContentIndexState::Ready
    );

    let second_dir = temp.path().join("second");
    fs::create_dir_all(&second_dir).unwrap();
    let second_png = second_dir.join("cover.png");
    fs::write(&second_png, minimal_png_bytes(800, 600)).unwrap();
    let second_source_id = engine
        .add_folder_source(&second_dir, false)
        .unwrap()
        .source_id;
    wait_for_folder_scans(&engine, 2);
    wait_for_property_refresh_epoch(&engine, second_source_id, 1);
    engine
        .run_property_extraction_with_worker(&cairn_worker_exe(), Duration::from_secs(10))
        .expect("isolated extraction");
    assert_property_query_total(&engine, "dimensions:800x600", 1);

    let indexed_before_delete = engine.property_index_status().indexed_records;
    assert!(indexed_before_delete >= 2);
    let before_delete = property_refresh_path_epoch(&engine, second_source_id, &second_png);
    fs::remove_file(&second_png).unwrap();
    run_property_extraction_after_change(&engine, second_source_id, &second_png, before_delete);
    assert!(engine.property_index_status().indexed_records < indexed_before_delete);

    engine.set_property_index_enabled(false);
    assert_eq!(engine.memory_footprint().property_store_bytes, 0);
    engine.set_property_index_enabled(true);
    assert!(matches!(
        engine.property_index_status().state,
        ContentIndexState::Backfilling { .. }
    ));
    engine
        .run_property_extraction_with_worker(&cairn_worker_exe(), Duration::from_secs(10))
        .expect("isolated extraction");
    let reenabled = engine.property_index_status();
    assert_eq!(reenabled.state, ContentIndexState::Ready);
    assert!(reenabled.indexed_records >= 1);

    let canonical = std::fs::canonicalize(&good_png).expect("canonical banner path");
    let canonical = canonical.to_string_lossy();
    let canonical_good = canonical
        .strip_prefix(r"\\?\")
        .unwrap_or(&canonical)
        .to_string();
    let mut config = engine.get_config();
    config.excluded_paths = vec![canonical_good];
    engine.update_config(config);
    engine
        .run_property_extraction_with_worker(&cairn_worker_exe(), Duration::from_secs(10))
        .expect("isolated extraction");
    assert_eq!(engine.property_index_status().indexed_records, 1);
    assert_property_query_total(&engine, "dimensions:640x480", 0);
    assert_property_query_total(&engine, "dimensions:1024x768", 1);

    engine.set_property_index_enabled(false);
    assert_eq!(engine.memory_footprint().property_store_bytes, 0);
}

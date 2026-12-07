// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::config::ServiceConfig;
use crate::persistence;
use crate::sync_engine::MultiVolumeEngine;
use cairn_core::engine::CancellationToken;
use cairn_core::syntax::QueryDefaults;
use cairn_ntfs::usn::UsnChange;
use cairn_protocol::status::VolumeState;
use std::sync::atomic::Ordering;

#[test]
fn test_multi_volume_engine_save_load_lifecycle() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp_dir.path(), vec![]);

    let mut vol_x = VolumeIndex::new('X');
    vol_x.volume_serial = 0x1111;
    vol_x.journal_id = 100;
    vol_x.last_usn = 5000;
    vol_x.ingest_items(vec![ExtractedItem {
        frn: 100,
        parent_frn: 5,
        name: "x_file.txt".to_string(),
        is_dir: false,
        size: 100,
        created_ts: 100,
        modified_ts: 100,
        flags: 0,
        is_reparse_point: false,
    }]);
    vol_x.mark_baseline_ready();
    vol_x.status.reconcile(5000, 5000, 5000);

    let mut vol_y = VolumeIndex::new('Y');
    vol_y.volume_serial = 0x2222;
    vol_y.journal_id = 200;
    vol_y.last_usn = 6000;
    vol_y.ingest_items(vec![ExtractedItem {
        frn: 200,
        parent_frn: 5,
        name: "y_file.txt".to_string(),
        is_dir: false,
        size: 200,
        created_ts: 200,
        modified_ts: 200,
        flags: 0,
        is_reparse_point: false,
    }]);
    vol_y.mark_baseline_ready();
    vol_y.status.reconcile(6000, 6000, 6000);

    engine.add_volume(vol_x);
    engine.add_volume(vol_y);

    engine.save_all_indexes().expect("save_all_indexes");

    let loaded_engine =
        MultiVolumeEngine::with_index_dir_and_drives(temp_dir.path(), vec!['X', 'Y']);

    let cancel = CancellationToken::new();
    let outcome = loaded_engine.execute_search_multi(
        "file.txt",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let results = loaded_engine.test_items(outcome.rows);
    let total = outcome.total;
    let highlights = outcome.highlight_terms;

    assert_eq!(total, 2);
    assert_eq!(results.len(), 2);
    assert!(highlights.iter().any(|term| term == "file.txt"));

    let summaries = loaded_engine.get_volume_summaries();
    assert_eq!(summaries.len(), 2);
    assert_eq!(summaries[0].drive_letter, 'X');
    assert_eq!(summaries[0].indexed_count, 1);
    assert_eq!(summaries[1].drive_letter, 'Y');
    assert_eq!(summaries[1].indexed_count, 1);
}

#[test]
fn volume_summary_counts_live_records_not_tombstones() {
    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![
        index_item(1, 0, "C:", true),
        index_item(2, 1, "live.txt", false),
        index_item(3, 1, "deleted.txt", false),
    ]);
    vol.apply_usn_changes([UsnChange::Deleted { frn: 3 }]);

    assert_eq!(
        vol.to_summary().indexed_count,
        2,
        "deleted records must not inflate the count the status bar animates toward"
    );
}

#[test]
fn the_exclusion_mask_matches_the_full_path_reference() {
    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![
        index_item(1, 0, "C:", true),
        index_item(2, 1, "Users", true),
        index_item(3, 2, "alice.txt", false),
        index_item(4, 1, "$Recycle.Bin", true),
        index_item(5, 4, "deleted.txt", false),
        index_item(6, 4, "nested", true),
        index_item(7, 6, "deeper.txt", false),
        index_item(8, 1, "System Volume Information", true),
        index_item(9, 8, "tracking.log", false),
        index_item(10, 2, "$recycle.bin", false),
        index_item(11, 1, "node_modules", true),
        index_item(12, 11, "kept.txt", false),
        index_item(13, 1, "node_modules_cache", true),
        index_item(14, 13, "also-kept.txt", false),
    ]);
    let rules = vec![
        "$Recycle.Bin".to_string(),
        "System Volume Information".to_string(),
        "node_modules".to_string(),
    ];
    let parsed = crate::exclusion::ExclusionRules::parse(&rules);
    let segments = parsed
        .single_segments()
        .expect("bare segment rules must use the memoized mask");

    let states = vol.segment_excluded_states(&segments);
    let mask: Vec<bool> = states
        .iter()
        .map(|&state| state == crate::sync_engine::volume_index::SUBTREE_EXCLUDED)
        .collect();
    for (idx, excluded) in mask.iter().enumerate() {
        let path = vol
            .path_cache()
            .get_full_path(vol.records(), vol.arena(), 'C', idx as u32);
        assert_eq!(
            *excluded,
            parsed.excludes(&crate::exclusion::ExclusionPath::new(&path)),
            "mask disagrees with the reference for {path}"
        );
    }
    assert_eq!(
        mask.iter().filter(|excluded| !**excluded).count(),
        5,
        "only the root, Users, alice.txt and the two files under a differently named \
             directory survive; the lowercase file matches the rule"
    );

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp_dir.path(), vec![]);
    engine.add_volume(vol);
    let mut config = engine.get_config();
    config.excluded_paths = rules;
    engine.update_config(config);
    let cancel = CancellationToken::new();
    let outcome = engine.execute_search_multi(
        "",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let total = outcome.total;
    assert_eq!(
        total, 5,
        "the all-files query must apply the same exclusions as the reference"
    );
}

#[test]
fn the_query_total_bytes_follow_the_highest_matched_point() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp_dir.path(), vec![]);
    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![
        index_item(1, 0, "C:", true),
        sized_item(2, 1, "a.txt", false, 100),
        sized_item(3, 1, "b.bin", false, 200),
        index_item(4, 1, "folder", true),
        sized_item(5, 4, "c.txt", false, 300),
    ]);
    engine.add_volume(vol);
    let cancel = CancellationToken::new();

    let outcome = engine.execute_search_multi(
        "",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let total = outcome.total;
    let bytes = outcome.total_bytes;
    assert_eq!(total, 5, "directories are results too");
    assert_eq!(
        bytes, 600,
        "the matched root contributes its recursive total once; it equals the file sum"
    );

    let outcome = engine.execute_search_multi(
        "a.txt",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let total = outcome.total;
    let bytes = outcome.total_bytes;
    assert_eq!(total, 1);
    assert_eq!(bytes, 100);

    let outcome = engine.execute_search_multi(
        "folder:",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let total = outcome.total;
    let bytes = outcome.total_bytes;
    assert_eq!(total, 2, "matches C: and folder");
    assert_eq!(bytes, 600, "the matched root carries the whole tree once");

    let outcome = engine.execute_search_multi(
        "folder",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let total = outcome.total;
    let bytes = outcome.total_bytes;
    assert_eq!(total, 1, "matches only the folder named 'folder'");
    assert_eq!(bytes, 300, "the folder reports its recursive space");
}

#[test]
fn unsupported_exclusion_rule_forms_keep_the_reference_fallback() {
    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![
        index_item(1, 0, "", true),
        index_item(2, 1, "proj", true),
        index_item(3, 2, "a.tmp", false),
        index_item(4, 2, "a.txt", false),
        index_item(5, 2, "target", true),
        index_item(6, 5, "debug", true),
        index_item(7, 6, "out.txt", false),
        index_item(8, 1, "Users", true),
        index_item(9, 8, "alice.txt", false),
    ]);
    let volumes = std::collections::HashMap::from([('C', vol)]);
    let volume = &volumes[&'C'];
    let index_of = |frn: u64| record_index(volume, frn);

    for (rule, excluded_frn, kept_frn) in [
        ("*.tmp", 3, 4),
        (r"target\debug", 7, 4),
        (r"C:\Users", 9, 4),
    ] {
        let exclusions =
            crate::sync_engine::path_exclusions::PathExclusions::new(&volumes, &[rule.to_string()]);
        assert!(
            exclusions.excludes(&volume.view(), index_of(excluded_frn)),
            "{rule} must exclude its path through the full-path fallback"
        );
        assert!(
            !exclusions.excludes(&volume.view(), index_of(kept_frn)),
            "{rule} must not exclude an unrelated path"
        );
    }
}

#[test]
fn a_contended_volume_lock_serves_the_cached_summary() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp_dir.path(), vec![]);
    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![index_item(1, 0, "C:", true)]);
    engine.add_volume(vol);

    let first = engine.get_volume_summaries();
    assert_eq!(first.len(), 1);

    let guard = engine.volumes.write().unwrap();
    let cached = engine.get_volume_summaries();
    drop(guard);
    assert_eq!(
        cached, first,
        "a connection handshake must not wait behind an in-flight query"
    );
}

#[test]
fn test_volume_cache_invalidation_does_not_silently_return_stale_data() {
    let temp_dir = tempfile::tempdir().expect("tempdir");

    let mut vol_z = VolumeIndex::new('Z');
    vol_z.volume_serial = 0xEEEE;
    vol_z.journal_id = 999;
    vol_z.last_usn = 1000;
    vol_z.ingest_items(vec![ExtractedItem {
        frn: 50,
        parent_frn: 5,
        name: "stale_secret.txt".to_string(),
        is_dir: false,
        size: 500,
        created_ts: 100,
        modified_ts: 100,
        flags: 0,
        is_reparse_point: false,
    }]);
    vol_z.mark_baseline_ready();
    vol_z.status.reconcile(1000, 1000, 1000);

    persistence::save_volume_index_atomic(temp_dir.path(), &vol_z.snapshot())
        .expect("save_volume_index_atomic");

    let cache_file = temp_dir.path().join("vol_Z.idx");
    std::fs::write(&cache_file, b"corrupted content").expect("write corrupted");

    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp_dir.path(), vec!['Z']);

    let summaries = engine.get_volume_summaries();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].drive_letter, 'Z');
    assert_ne!(
        summaries[0].status,
        VolumeState::Synced,
        "Volume must not remain Synced when cache invalidation occurs"
    );
    assert_eq!(
        summaries[0].indexed_count, 0,
        "Stale records must be cleared"
    );

    let cancel = CancellationToken::new();
    let outcome = engine.execute_search_multi(
        "stale_secret",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let results = engine.test_items(outcome.rows);
    let total = outcome.total;
    assert_eq!(total, 0);
    assert!(results.is_empty());
}

#[test]
fn test_usn_create_already_captured_by_the_snapshot_is_not_duplicated() {
    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![ExtractedItem {
        frn: 20,
        parent_frn: 5,
        name: "mid_scan.txt".to_string(),
        is_dir: false,
        size: 7,
        created_ts: 100,
        modified_ts: 100,
        flags: 0,
        is_reparse_point: false,
    }]);
    assert_eq!(vol.records().len(), 1);

    vol.apply_usn_changes([UsnChange::Created {
        frn: 20,
        parent_frn: 5,
        name: "mid_scan.txt".to_string(),
        is_dir: false,
        attributes: 0,
        ts: 300,
    }]);
    assert_eq!(
        vol.records().len(),
        1,
        "replaying a create the snapshot already holds must not double the row"
    );
    assert_eq!(
        vol.records()[0].size,
        7,
        "the real size beats the journal's zero"
    );

    vol.apply_usn_changes([UsnChange::Created {
        frn: 20,
        parent_frn: 9,
        name: "hard_link.txt".to_string(),
        is_dir: false,
        attributes: 0,
        ts: 300,
    }]);
    assert_eq!(vol.records().len(), 2);
}

#[test]
fn test_excluded_drives_filtering() {
    let temp_dir = tempfile::tempdir().expect("tempdir");

    let config = ServiceConfig {
        excluded_drives: vec!['D'],
        ..Default::default()
    };

    let engine = MultiVolumeEngine::with_index_dir_drives_and_config(
        temp_dir.path(),
        vec!['C', 'D'],
        config,
    );

    let summaries = engine.get_volume_summaries();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].drive_letter, 'C');
    assert!(
        !summaries.iter().any(|s| s.drive_letter == 'D'),
        "Excluded drive D must not be initialized (IDX-01)"
    );

    let mut vol_d = VolumeIndex::new('D');
    vol_d.ingest_items(vec![ExtractedItem {
        frn: 10,
        parent_frn: 5,
        name: "d_file.txt".to_string(),
        is_dir: false,
        size: 10,
        created_ts: 10,
        modified_ts: 10,
        flags: 0,
        is_reparse_point: false,
    }]);
    engine.add_volume(vol_d);
    assert!(
        !engine
            .get_volume_summaries()
            .iter()
            .any(|s| s.drive_letter == 'D'),
        "add_volume must reject excluded drive D"
    );

    let mut new_cfg = engine.get_config();
    new_cfg.excluded_drives.push('C');
    engine.update_config(new_cfg);

    let summaries_after = engine.get_volume_summaries();
    assert!(
        summaries_after.is_empty(),
        "Newly excluded drive C must be purged from memory (IDX-01)"
    );

    let cancel = CancellationToken::new();
    let outcome = engine.execute_search_multi(
        "",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let results = engine.test_items(outcome.rows);
    let total = outcome.total;
    assert_eq!(total, 0);
    assert!(results.is_empty());
}

#[test]
fn test_excluded_paths_filtering_and_hot_apply() {
    let temp_dir = tempfile::tempdir().expect("tempdir");

    let config = ServiceConfig {
        excluded_drives: vec![],
        excluded_paths: vec![
            r"$Recycle.Bin".to_string(),
            r"System Volume Information".to_string(),
            r"C:/Secret/".to_string(),
            r"node_modules/".to_string(),
            r"target/debug".to_string(),
            r"**/*.tmp".to_string(),
        ],
        ..Default::default()
    };

    let engine =
        MultiVolumeEngine::with_index_dir_drives_and_config(temp_dir.path(), vec![], config);

    let mut vol = VolumeIndex::new('C');
    let items = vec![
        ExtractedItem {
            frn: 10,
            parent_frn: 5,
            name: "$Recycle.Bin".to_string(),
            is_dir: true,
            size: 0,
            created_ts: 100,
            modified_ts: 100,
            flags: cairn_core::FLAG_DIRECTORY,
            is_reparse_point: false,
        },
        ExtractedItem {
            frn: 11,
            parent_frn: 10,
            name: "deleted_file.txt".to_string(),
            is_dir: false,
            size: 100,
            created_ts: 100,
            modified_ts: 100,
            flags: 0,
            is_reparse_point: false,
        },
        ExtractedItem {
            frn: 20,
            parent_frn: 5,
            name: "Secret".to_string(),
            is_dir: true,
            size: 0,
            created_ts: 100,
            modified_ts: 100,
            flags: cairn_core::FLAG_DIRECTORY,
            is_reparse_point: false,
        },
        ExtractedItem {
            frn: 21,
            parent_frn: 20,
            name: "confidential.pdf".to_string(),
            is_dir: false,
            size: 200,
            created_ts: 100,
            modified_ts: 100,
            flags: 0,
            is_reparse_point: false,
        },
        ExtractedItem {
            frn: 30,
            parent_frn: 5,
            name: "scratch.tmp".to_string(),
            is_dir: false,
            size: 50,
            created_ts: 100,
            modified_ts: 100,
            flags: 0,
            is_reparse_point: false,
        },
        ExtractedItem {
            frn: 35,
            parent_frn: 5,
            name: "node_modules".to_string(),
            is_dir: true,
            size: 0,
            created_ts: 100,
            modified_ts: 100,
            flags: cairn_core::FLAG_DIRECTORY,
            is_reparse_point: false,
        },
        ExtractedItem {
            frn: 36,
            parent_frn: 35,
            name: "package.json".to_string(),
            is_dir: false,
            size: 150,
            created_ts: 100,
            modified_ts: 100,
            flags: 0,
            is_reparse_point: false,
        },
        ExtractedItem {
            frn: 40,
            parent_frn: 5,
            name: "public_doc.txt".to_string(),
            is_dir: false,
            size: 300,
            created_ts: 100,
            modified_ts: 100,
            flags: 0,
            is_reparse_point: false,
        },
    ];
    vol.ingest_items(items);
    engine.add_volume(vol);

    let cancel = CancellationToken::new();

    let outcome = engine.execute_search_multi(
        "",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let results = engine.test_items(outcome.rows);
    let total = outcome.total;
    assert_eq!(total, 1);
    assert_eq!(results.len(), 1);

    let outcome = engine.execute_search_multi(
        "deleted_file",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let results = engine.test_items(outcome.rows);
    let total = outcome.total;
    assert_eq!(total, 0);
    assert!(results.is_empty());

    let outcome = engine.execute_search_multi(
        "confidential",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let results = engine.test_items(outcome.rows);
    let total = outcome.total;
    assert_eq!(total, 0);
    assert!(results.is_empty());

    let outcome = engine.execute_search_multi(
        "package.json",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let results = engine.test_items(outcome.rows);
    let total = outcome.total;
    assert_eq!(total, 0);
    assert!(results.is_empty());

    let mut new_cfg = engine.get_config();
    new_cfg.excluded_paths.retain(|p| !p.contains("*.tmp"));
    engine.update_config(new_cfg);

    let outcome = engine.execute_search_multi(
        ".tmp",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let results = engine.test_items(outcome.rows);
    let total = outcome.total;
    assert_eq!(total, 1);
    assert_eq!(results.len(), 1);
}

#[test]
fn test_snapshot_mode_fallback_and_search() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp_dir.path(), vec![]);

    let mut vol = VolumeIndex::new('E');
    vol.ingest_items(vec![ExtractedItem {
        frn: 55,
        parent_frn: 5,
        name: "snapshot_file.rs".to_string(),
        is_dir: false,
        size: 1024,
        created_ts: 100,
        modified_ts: 100,
        flags: 0,
        is_reparse_point: false,
    }]);

    vol.status.set(VolumeState::SnapshotMode);
    vol.usn_enabled = false;

    engine.add_volume(vol);

    let summaries = engine.get_volume_summaries();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].drive_letter, 'E');
    assert_eq!(summaries[0].status, VolumeState::SnapshotMode);
    assert!(!summaries[0].usn_enabled);
    assert_eq!(summaries[0].indexed_count, 1);

    let cancel = CancellationToken::new();
    let outcome = engine.execute_search_multi(
        "snapshot_file",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let results = engine.test_items(outcome.rows);
    let total = outcome.total;
    assert_eq!(total, 1);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].source_id.drive_letter(), Some('E'));

    engine.rescan_snapshot_volumes();
}
#[test]
fn an_untrusted_configuration_cannot_be_reloaded() {
    let temp = tempfile::tempdir().expect("tempdir");
    let index = temp.path().join("index");
    let content = temp.path().join("content");
    let config = temp.path().join("service.toml");
    let engine = MultiVolumeEngine::with_paths(
        &index,
        &content,
        &config,
        Vec::new(),
        ServiceConfig::default(),
    );
    engine.config_trusted.store(false, Ordering::SeqCst);
    std::fs::write(&config, "admin_only_query = true\n").expect("write config");

    assert!(
        engine.reload_config_from(&config).is_err(),
        "a configuration rejected at startup must not become trusted on reload"
    );
    assert!(!engine.get_config().admin_only_query);
}

fn engine_with_config_file(temp: &std::path::Path) -> MultiVolumeEngine {
    MultiVolumeEngine::with_paths(
        &temp.join("index"),
        &temp.join("content"),
        &temp.join("service.toml"),
        Vec::new(),
        ServiceConfig::default(),
    )
}

#[test]
fn changing_admin_only_query_requires_privilege_inside_the_configuration_write() {
    let temp = tempfile::tempdir().expect("tempdir");
    let engine = engine_with_config_file(temp.path());

    let err = engine
        .apply_config_toml(
            "admin_only_query = true\n",
            engine.get_config().revision,
            false,
        )
        .expect_err("a standard user must not switch administrators-only mode on");
    assert!(err.to_string().contains("administrator"), "{err}");
    assert!(!engine.get_config().admin_only_query);

    match engine.apply_config_toml(
        "admin_only_query = false\n",
        engine.get_config().revision,
        false,
    ) {
        Ok(()) => assert!(!engine.get_config().admin_only_query),
        Err(err) => assert!(
            err.to_string().contains("could not persist"),
            "keeping the switch must only be refused by the protected write: {err}"
        ),
    }
    assert!(!engine.get_config().admin_only_query);

    let temp = tempfile::tempdir().expect("tempdir");
    let engine = engine_with_config_file(temp.path());
    engine.update_config(ServiceConfig {
        admin_only_query: true,
        ..engine.get_config()
    });
    let err = engine
        .apply_config_toml(
            "admin_only_query = false\n",
            engine.get_config().revision,
            false,
        )
        .expect_err("a standard user must not defeat an enabled administrators-only mode");
    assert!(err.to_string().contains("administrator"), "{err}");
    assert!(engine.get_config().admin_only_query);
}

#[test]
fn an_administrator_may_change_admin_only_query_inside_the_configuration_write() {
    let temp = tempfile::tempdir().expect("tempdir");
    let engine = engine_with_config_file(temp.path());

    match engine.apply_config_toml(
        "admin_only_query = true\n",
        engine.get_config().revision,
        true,
    ) {
        Ok(()) => assert!(engine.get_config().admin_only_query),
        Err(err) => assert!(
            err.to_string().contains("could not persist"),
            "a privileged change must only be refused by the protected write: {err}"
        ),
    }
}

#[cfg(windows)]
#[test]
fn a_rebuild_is_visible_in_the_cached_summary() {
    let temp = tempfile::tempdir().expect("tempdir");
    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp.path(), Vec::new());
    let mut volume = VolumeIndex::new('C');
    volume.status.reconcile(0, 0, 0);
    engine.add_volume(volume);
    assert_eq!(engine.get_volume_summaries()[0].status, VolumeState::Synced);

    let (previous, _had_baseline) = engine
        .mark_volume_rebuilding('C')
        .expect("the tracked volume is marked rebuilding");
    assert_eq!(
        engine.get_volume_summaries()[0].status,
        VolumeState::Rebuilding
    );

    engine.restore_volume_status('C', previous);
    assert_eq!(engine.get_volume_summaries()[0].status, VolumeState::Synced);
}

#[test]
fn hard_link_rename_updates_only_target_and_keeps_sibling() {
    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![
        index_item(1001, 5, "target.txt", false),
        index_item(1001, 6, "link_to_target.txt", false),
    ]);
    assert_eq!(vol.records().len(), 2);

    vol.apply_usn_changes([UsnChange::Renamed {
        frn: 1001,
        parent_frn: 10,
        name: "renamed_target.txt".to_string(),
        is_dir: false,
        is_new_name: true,
    }]);

    assert_eq!(vol.record_name(&vol.records()[0]), "renamed_target.txt");
    assert_eq!(vol.record_name(&vol.records()[1]), "link_to_target.txt");
}

#[test]
fn sm5_10000_usn_operations_match_full_rebuild_with_zero_difference() {
    use cairn_ntfs::usn::FILE_ATTRIBUTE_DIRECTORY;
    use std::collections::BTreeMap;

    let mut incremental = VolumeIndex::new('C');
    let mut truth: BTreeMap<u64, (u64, String, bool)> = BTreeMap::new();

    for i in 0..10_000u64 {
        match i % 4 {
            0 | 1 => {
                let frn = 1000 + i;
                let parent_frn = 5 + (i % 10);
                let is_dir = i.is_multiple_of(5);
                let name = format!("file_{i}_{}.dat", if is_dir { "dir" } else { "file" });

                truth.insert(frn, (parent_frn, name.clone(), is_dir));
                incremental.apply_usn_changes([UsnChange::Created {
                    frn,
                    parent_frn,
                    name,
                    is_dir,
                    attributes: if is_dir { FILE_ATTRIBUTE_DIRECTORY } else { 0 },
                    ts: 1_600_000_000 + i as i64,
                }]);
            }
            2 => {
                if let Some((&frn, entry)) = truth.iter_mut().next() {
                    let new_name = format!("renamed_item_{i}.dat");
                    let new_parent = entry.0 + 1;
                    entry.0 = new_parent;
                    entry.1 = new_name.clone();

                    incremental.apply_usn_changes([UsnChange::Renamed {
                        frn,
                        parent_frn: new_parent,
                        name: new_name,
                        is_dir: entry.2,
                        is_new_name: true,
                    }]);
                }
            }
            _ => {
                if let Some(&frn) = truth.keys().next() {
                    truth.remove(&frn);
                    incremental.apply_usn_changes([UsnChange::Deleted { frn }]);
                }
            }
        }
    }

    let mut rebuilt = VolumeIndex::new('C');
    let rebuild_items: Vec<ExtractedItem> = truth
        .iter()
        .map(|(&frn, (parent_frn, name, is_dir))| ExtractedItem {
            frn,
            parent_frn: *parent_frn,
            name: name.clone(),
            is_dir: *is_dir,
            size: 1024,
            created_ts: 1_600_000_000,
            modified_ts: 1_600_000_000,
            flags: if *is_dir {
                cairn_core::FLAG_DIRECTORY
            } else {
                0
            },
            is_reparse_point: false,
        })
        .collect();
    rebuilt.ingest_items(rebuild_items);

    let inc_active: BTreeMap<u64, String> = incremental
        .records()
        .iter()
        .filter(|r| !r.is_tombstone())
        .map(|r| (r.frn, incremental.record_name(r).to_string()))
        .collect();
    let rebuilt_active: BTreeMap<u64, String> = rebuilt
        .records()
        .iter()
        .map(|r| (r.frn, rebuilt.record_name(r).to_string()))
        .collect();

    assert_eq!(incremental.live_count(), rebuilt.live_count());
    assert_eq!(inc_active, rebuilt_active);
}

#[test]
fn path_exclusions_segment_mode_covers_lowercase_drive_and_folder_source_view() {
    use crate::sync_engine::folder_source::FolderSource;
    use crate::sync_engine::path_exclusions::PathExclusions;
    use cairn_core::property_store::SourceId;
    use std::collections::HashMap;

    let mut vol = VolumeIndex::new('c');
    assert_eq!(vol.drive_letter, 'C');
    vol.ingest_items(vec![
        index_item(10, 5, "node_modules", true),
        index_item(11, 10, "dep.js", false),
        index_item(12, 5, "keep.txt", false),
    ]);

    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    std::fs::create_dir_all(root.join("node_modules")).expect("mkdir");
    std::fs::write(root.join("node_modules").join("dep.js"), b"x").expect("write excluded");
    std::fs::write(root.join("keep.txt"), b"x").expect("write kept");

    let mut folder = FolderSource::new(SourceId(cairn_core::FOLDER_SOURCE_ID_BASE), root)
        .expect("folder source");
    folder.rescan(&[]).expect("rescan");

    let mut volumes = HashMap::new();
    volumes.insert('c', vol);
    let exclusions = PathExclusions::new(&volumes, &["node_modules".to_string()]);
    assert!(exclusions.uses_segment_table());
    assert!(exclusions.drive_states('c').is_some());

    let vol_ref = &volumes[&'c'];
    let vol_view = vol_ref.view();
    let vol_excluded: Vec<_> = (0..vol_view.records.len())
        .filter(|&i| exclusions.excludes(&vol_view, i as u32))
        .map(|i| vol_ref.record_name(&vol_view.records[i]))
        .collect();
    assert!(vol_excluded.contains(&"node_modules"));
    assert!(vol_excluded.contains(&"dep.js"));
    assert!(!vol_excluded.contains(&"keep.txt"));

    let folder_view = folder.view();
    let folder_excluded: Vec<_> = (0..folder_view.records.len())
        .filter(|&i| exclusions.excludes(&folder_view, i as u32))
        .map(|i| {
            let rec = &folder_view.records[i];
            folder_view.arena.get_name(rec.name_offset, rec.name_len)
        })
        .collect();
    assert!(folder_excluded.contains(&"node_modules"));
    assert!(folder_excluded.contains(&"dep.js"));
    assert!(!folder_excluded.contains(&"keep.txt"));
}

#[test]
fn multi_source_unfiltered_query_sorts_merged_results() {
    use cairn_core::sort::{SortDirection, SortSpec};

    let temp = tempfile::tempdir().expect("tempdir");
    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp.path(), vec![]);

    let mut vol_c = VolumeIndex::new('C');
    vol_c.ingest_items(vec![
        index_item(100, 5, "delta.txt", false),
        index_item(101, 5, "alpha.txt", false),
    ]);
    let mut vol_d = VolumeIndex::new('D');
    vol_d.ingest_items(vec![
        index_item(200, 5, "charlie.txt", false),
        index_item(201, 5, "bravo.txt", false),
    ]);
    engine.add_volume(vol_c);
    engine.add_volume(vol_d);

    let outcome = engine.execute_search_multi(
        "",
        &QueryDefaults::default(),
        &SortSpec::single(SortColumn::Name, SortDirection::Ascending),
        &CancellationToken::new(),
    );
    let crate::sync_engine::MatchSet::Items(items) = outcome.rows else {
        panic!("multi-source unfiltered query must return materialized items");
    };
    let names = engine.with_sources_for_rows(|sources| {
        items
            .iter()
            .map(|item| {
                let drive = item.source_id.drive_letter().expect("drive");
                let vol = &sources.volumes[&drive];
                vol.record_name(&vol.records()[item.record_idx as usize])
                    .to_string()
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(
        names,
        vec!["alpha.txt", "bravo.txt", "charlie.txt", "delta.txt"]
    );
}

#[test]
fn rebuilding_and_unbaselined_volumes_cannot_be_persisted_or_accept_live_usn() {
    let temp = tempfile::tempdir().expect("tempdir");
    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp.path(), vec![]);

    let mut partial = VolumeIndex::new('W');
    partial.ingest_items(vec![index_item(10, 5, "partial.txt", false)]);
    assert_eq!(partial.status.state(), VolumeState::Rebuilding);
    assert!(!partial.has_baseline());
    assert!(!partial.can_persist());
    assert!(!partial.can_accept_live_usn());
    assert!(matches!(
        partial.save_to_dir(temp.path()),
        Err(persistence::PersistenceError::IncompleteBaseline)
    ));

    engine.add_volume(partial);
    engine
        .save_all_indexes()
        .expect("save_all_indexes succeeds by skipping");
    assert!(
        !temp.path().join("vol_W.idx").exists(),
        "Rebuilding volumes must never be persisted to disk"
    );

    let mut offline_unbaselined = VolumeIndex::new('V');
    offline_unbaselined.status.set(VolumeState::Offline);
    assert!(!offline_unbaselined.has_baseline());
    assert!(!offline_unbaselined.can_accept_live_usn());
}

#[test]
fn live_scan_usability_enforces_zero_truncation_and_bounded_transient_noise() {
    let item = index_item(1, 5, "a.txt", false);

    let truncated = cairn_ntfs::MftScanResult {
        items: vec![item.clone(); 5000],
        stats: cairn_ntfs::MftScanStats {
            bitmap_skipped_records: 0,
            corrupt_records: 0,
            truncated_records: 1,
        },
    };
    assert!(!crate::sync_engine::journal_reconciliation::live_scan_is_usable(&truncated));

    let empty = cairn_ntfs::MftScanResult::default();
    assert!(!crate::sync_engine::journal_reconciliation::live_scan_is_usable(&empty));

    let excessive_corrupt = cairn_ntfs::MftScanResult {
        items: vec![item.clone(); 100_000],
        stats: cairn_ntfs::MftScanStats {
            bitmap_skipped_records: 0,
            corrupt_records: 65,
            truncated_records: 0,
        },
    };
    assert!(!crate::sync_engine::journal_reconciliation::live_scan_is_usable(&excessive_corrupt));

    let small_with_corrupt = cairn_ntfs::MftScanResult {
        items: vec![item.clone(); 500],
        stats: cairn_ntfs::MftScanStats {
            bitmap_skipped_records: 0,
            corrupt_records: 1,
            truncated_records: 0,
        },
    };
    assert!(!crate::sync_engine::journal_reconciliation::live_scan_is_usable(&small_with_corrupt));

    let transient_live = cairn_ntfs::MftScanResult {
        items: vec![item; 20_000],
        stats: cairn_ntfs::MftScanStats {
            bitmap_skipped_records: 0,
            corrupt_records: 5,
            truncated_records: 0,
        },
    };
    assert!(crate::sync_engine::journal_reconciliation::live_scan_is_usable(&transient_live));
}

#[test]
fn incomplete_scan_on_unbaselined_volume_stays_rebuilding_not_snapshot_mode() {
    assert_eq!(
        MultiVolumeEngine::incomplete_scan_status(VolumeState::Rebuilding, false),
        VolumeState::Rebuilding
    );
    assert_eq!(
        MultiVolumeEngine::incomplete_scan_status(VolumeState::Synced, false),
        VolumeState::Rebuilding
    );
    assert_eq!(
        MultiVolumeEngine::incomplete_scan_status(VolumeState::Offline, false),
        VolumeState::Offline
    );
    assert_eq!(
        MultiVolumeEngine::incomplete_scan_status(VolumeState::Synced, true),
        VolumeState::SnapshotMode
    );
}

#[test]
fn is_catching_up_ignores_rebuilding_volumes_to_avoid_fast_usn_polling() {
    let temp = tempfile::tempdir().expect("tempdir");
    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp.path(), vec![]);

    let rebuilding = VolumeIndex::new('W');
    assert_eq!(rebuilding.status.state(), VolumeState::Rebuilding);
    engine.add_volume(rebuilding);
    assert!(!engine.is_catching_up());

    let mut catching = VolumeIndex::new('X');
    catching.status.set(VolumeState::CatchingUp(25));
    engine.add_volume(catching);
    assert!(engine.is_catching_up());
}

#[cfg(windows)]
#[test]
fn finish_failed_rescan_preserves_offline_and_never_restores_synced() {
    let temp = tempfile::tempdir().expect("tempdir");
    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp.path(), vec![]);

    let mut offline = VolumeIndex::new('O');
    offline.status.set(VolumeState::Rebuilding);
    engine.add_volume(offline);
    engine.finish_failed_rescan('O', VolumeState::Offline, false);
    assert_eq!(
        engine.get_volume_summaries()[0].status,
        VolumeState::Offline
    );

    let mut baselined = VolumeIndex::new('S');
    baselined.mark_baseline_ready();
    baselined.status.set(VolumeState::Rebuilding);
    engine.add_volume(baselined);
    engine.finish_failed_rescan('S', VolumeState::Synced, true);
    let summaries = engine.get_volume_summaries();
    let s_status = summaries
        .into_iter()
        .find(|s| s.drive_letter == 'S')
        .expect("S summary")
        .status;
    assert_eq!(s_status, VolumeState::SnapshotMode);
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::{index_item, sized_item, sort};
use crate::config::ServiceConfig;
use crate::sync_engine::{MatchSet, MultiVolumeEngine, VolumeIndex};
use cairn_core::engine::CancellationToken;
use cairn_core::sort::SortColumn;
use cairn_core::syntax::QueryDefaults;
use cairn_ntfs::mft::ExtractedItem;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

fn sorted_test_item(frn: u64, name: &str, created_ts: i64) -> ExtractedItem {
    ExtractedItem {
        frn,
        parent_frn: 5,
        name: name.to_string(),
        is_dir: false,
        size: 0,
        created_ts,
        modified_ts: 0,
        flags: 0,
        is_reparse_point: false,
    }
}

fn engine_with_sorting_fixture() -> (tempfile::TempDir, MultiVolumeEngine) {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp_dir.path(), vec![]);

    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![
        sorted_test_item(1, "charlie.txt", 200),
        sorted_test_item(2, "alpha.md", 300),
        sorted_test_item(3, "bravo.png", 100),
    ]);
    engine.add_volume(vol);
    (temp_dir, engine)
}

fn result_names(engine: &MultiVolumeEngine, sort_by: SortColumn, sort_asc: bool) -> Vec<String> {
    let cancel = CancellationToken::new();
    let outcome = engine.execute_search_multi(
        "",
        &QueryDefaults::default(),
        &sort(sort_by, sort_asc),
        &cancel,
    );
    let results = engine.test_items(outcome.rows);
    let total = outcome.total;
    assert_eq!(total, results.len());
    engine.with_volumes(|vols| {
        let vol = &vols[&'C'];
        results
            .iter()
            .map(|r| {
                vol.record_name(&vol.records()[r.record_idx as usize])
                    .to_string()
            })
            .collect()
    })
}

#[test]
fn browsing_one_selected_drive_pages_the_shared_order() {
    let (_dir, engine) = engine_with_sorting_fixture();
    let mut other = VolumeIndex::new('D');
    other.ingest_items(vec![sorted_test_item(10, "outside.txt", 0)]);
    engine.add_volume(other);
    let source = cairn_core::property_store::SourceId::for_drive('C');
    let outcome = engine.execute_search_multi_scoped(
        "",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &CancellationToken::new(),
        source,
    );
    assert!(matches!(outcome.rows, MatchSet::AllFiles(_)));
    assert_eq!(outcome.total, 3);
    assert!(
        engine
            .test_items(outcome.rows)
            .iter()
            .all(|item| Some(item.source_id) == source)
    );
}

#[test]
fn a_textless_folder_scope_browse_answers_from_the_presorted_view() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let root = temp_dir.path().join("library");
    std::fs::create_dir_all(&root).expect("mkdir");
    std::fs::write(root.join("charlie.txt"), vec![0u8; 30]).expect("write");
    std::fs::write(root.join("alpha.md"), vec![0u8; 50]).expect("write");
    std::fs::write(root.join("bravo.png"), vec![0u8; 10]).expect("write");

    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp_dir.path(), vec![]);
    let folder_id = engine.add_folder_source(&root, false).unwrap().source_id;
    engine
        .wait_for_folder_source_snapshot(
            |snapshot| {
                snapshot.sources.iter().any(|source| {
                    source.source_id == folder_id
                        && source.status == cairn_protocol::status::VolumeState::Synced
                })
            },
            Duration::from_secs(10),
        )
        .expect("folder source scan");

    let cancel = CancellationToken::new();
    let outcome = engine.execute_search_multi_scoped(
        "",
        &QueryDefaults::default(),
        &sort(SortColumn::Size, true),
        &cancel,
        Some(folder_id),
    );
    assert!(
        matches!(outcome.rows, MatchSet::AllFiles(_)),
        "a textless folder-scope browse answers from the presorted view"
    );
    assert_eq!(outcome.total, 3);
    assert_eq!(outcome.total_bytes, 30 + 50 + 10, "exact byte total");

    let items = engine.test_items(outcome.rows);
    let names_in_size_order: Vec<String> = {
        let folders = engine.folder_sources.read().unwrap();
        let folder = folders.get(&folder_id).expect("folder source");
        items
            .iter()
            .map(|item| {
                let record = &folder.records()[item.record_idx as usize];
                folder
                    .arena()
                    .get_name(record.name_offset, record.name_len)
                    .to_string()
            })
            .collect()
    };
    assert_eq!(
        names_in_size_order,
        ["bravo.png", "charlie.txt", "alpha.md"],
        "the view order follows the requested sort"
    );

    let materialized = engine.execute_search_multi_scoped(
        "",
        &QueryDefaults::default(),
        &sort(SortColumn::DateCreated, true),
        &cancel,
        Some(folder_id),
    );
    let mut viewed: Vec<u32> = items.iter().map(|item| item.record_idx).collect();
    viewed.sort_unstable();
    let mut expected: Vec<u32> = engine
        .test_items(materialized.rows)
        .iter()
        .map(|item| item.record_idx)
        .collect();
    expected.sort_unstable();
    assert_eq!(viewed, expected, "both paths cover the same records");
}

#[cfg(windows)]
#[test]
fn equivalent_folder_root_spellings_share_one_source_identity() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let root = temp_dir.path().join("Library");
    std::fs::create_dir_all(&root).expect("mkdir");
    std::fs::write(root.join("note.txt"), b"note").expect("write");
    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp_dir.path(), vec![]);

    let first = engine
        .add_folder_source(&root, false)
        .expect("first source");
    let aliases = [
        root.join("."),
        PathBuf::from(root.to_string_lossy().to_ascii_lowercase()),
    ];
    for alias in aliases {
        let duplicate = engine
            .add_folder_source(&alias, false)
            .expect("equivalent root spelling");
        assert_eq!(duplicate.source_id, first.source_id);
        assert_eq!(duplicate.root_path, first.root_path);
    }

    let sources = engine.get_sources();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].source_id, first.source_id);
    assert_eq!(engine.get_config().folder_sources, [first.root_path]);
    assert!(
        engine
            .remove_folder_source(&root, false)
            .expect("remove source")
    );
}

#[test]
fn a_quick_filter_macro_expands_through_the_service_configuration() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let config = ServiceConfig {
        quick_filter_extensions: BTreeMap::from([("audio".to_string(), "cstm".to_string())]),
        ..Default::default()
    };
    let engine =
        MultiVolumeEngine::with_index_dir_drives_and_config(temp_dir.path(), vec![], config);
    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![
        sorted_test_item(1, "track.cstm", 100),
        sorted_test_item(2, "song.mp3", 200),
    ]);
    engine.add_volume(vol);

    let cancel = CancellationToken::new();
    let overridden = engine.execute_search_multi(
        "audio:",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    assert_eq!(
        overridden.total, 1,
        "the configured list replaces the built-in macro list"
    );

    let builtin_engine = MultiVolumeEngine::with_index_dir_and_drives(temp_dir.path(), vec![]);
    let mut builtin_vol = VolumeIndex::new('C');
    builtin_vol.ingest_items(vec![
        sorted_test_item(1, "track.cstm", 100),
        sorted_test_item(2, "song.mp3", 200),
    ]);
    builtin_engine.add_volume(builtin_vol);
    let builtin = builtin_engine.execute_search_multi(
        "audio:",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    assert_eq!(
        builtin.total, 1,
        "without configuration the built-in macro list answers"
    );

    let overridden_names = matched_names(&engine, overridden.rows);
    let builtin_names = matched_names(&builtin_engine, builtin.rows);
    assert_eq!(overridden_names, ["track.cstm"]);
    assert_eq!(builtin_names, ["song.mp3"]);
}

fn matched_names(engine: &MultiVolumeEngine, rows: MatchSet) -> Vec<String> {
    let items = engine.test_items(rows);
    engine.with_volumes(|vols| {
        let vol = &vols[&'C'];
        items
            .iter()
            .map(|item| {
                vol.record_name(&vol.records()[item.record_idx as usize])
                    .to_string()
            })
            .collect()
    })
}

#[test]
fn a_folder_match_reports_its_recursive_space_once() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp_dir.path(), vec![]);
    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![
        ExtractedItem {
            frn: 10,
            parent_frn: 5,
            name: "folderX".to_string(),
            is_dir: true,
            size: 0,
            created_ts: 0,
            modified_ts: 0,
            flags: cairn_core::FLAG_DIRECTORY,
            is_reparse_point: false,
        },
        ExtractedItem {
            frn: 11,
            parent_frn: 10,
            name: "inside.txt".to_string(),
            is_dir: false,
            size: 50,
            created_ts: 0,
            modified_ts: 0,
            flags: 0,
            is_reparse_point: false,
        },
        ExtractedItem {
            frn: 12,
            parent_frn: 5,
            name: "outside.txt".to_string(),
            is_dir: false,
            size: 20,
            created_ts: 0,
            modified_ts: 0,
            flags: 0,
            is_reparse_point: false,
        },
    ]);
    engine.add_volume(vol);

    let cancel = CancellationToken::new();
    let defaults = QueryDefaults::default();
    let folder =
        engine.execute_search_multi("folderX", &defaults, &sort(SortColumn::Name, true), &cancel);
    assert_eq!(folder.total, 1);
    assert_eq!(folder.total_bytes, 50, "the folder's recursive space");

    let both = engine.execute_search_multi(
        "folderX|inside",
        &defaults,
        &sort(SortColumn::Name, true),
        &cancel,
    );
    assert_eq!(both.total, 2);
    assert_eq!(
        both.total_bytes, 50,
        "the covered child is not counted twice"
    );
}

#[test]
fn a_filtered_query_does_not_build_the_whole_volume_sort() {
    let (_temp_dir, engine) = engine_with_sorting_fixture();
    engine.update_volume('C', VolumeIndex::reset_presorted);

    let cancel = CancellationToken::new();
    let outcome = engine.execute_search_multi(
        "alpha",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let results = engine.test_items(outcome.rows);
    let total = outcome.total;
    assert_eq!(total, 1);
    assert_eq!(results.len(), 1);
    assert!(
        engine.with_volumes(|volumes| volumes[&'C'].needs_presorted_column(SortColumn::Name)),
        "a filtered query must not build the volume-wide presorted order"
    );

    let outcome = engine.execute_search_multi(
        "",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let total = outcome.total;
    assert_eq!(total, 3);
    assert!(
        !engine.with_volumes(|volumes| volumes[&'C'].needs_presorted_column(SortColumn::Name)),
        "the all-files query does need the order and must rebuild it"
    );
}

#[test]
fn a_filtered_query_keeps_the_presorted_name_order_when_available() {
    let (_temp_dir, engine) = engine_with_sorting_fixture();
    let cancel = CancellationToken::new();
    let defaults = QueryDefaults::default();
    let sort_spec = sort(SortColumn::Name, true);

    let _ = engine.execute_search_multi("", &defaults, &sort_spec, &cancel);
    let outcome = engine.execute_search_multi("ext:txt;md", &defaults, &sort_spec, &cancel);
    assert_eq!(outcome.total, 2);
    let MatchSet::Items(crate::sync_engine::MatchedRows::SingleSource { indices, .. }) =
        &outcome.rows
    else {
        panic!("one source shares its generation across matched rows");
    };
    assert_eq!(
        std::mem::size_of_val(indices.as_ref()),
        2 * size_of::<u32>()
    );
    let items = engine.test_items(outcome.rows);
    let names: Vec<String> = engine.with_volumes(|volumes| {
        let volume = &volumes[&'C'];
        items
            .iter()
            .map(|item| {
                volume
                    .record_name(&volume.records()[item.record_idx as usize])
                    .to_string()
            })
            .collect()
    });
    assert_eq!(names, ["alpha.md", "charlie.txt"]);
}

#[test]
fn test_single_volume_query_sorts_columns_without_presorted_arrays() {
    let (_temp_dir, engine) = engine_with_sorting_fixture();

    assert_eq!(
        result_names(&engine, SortColumn::DateCreated, true),
        ["bravo.png", "charlie.txt", "alpha.md"]
    );
    assert_eq!(
        result_names(&engine, SortColumn::DateCreated, false),
        ["alpha.md", "charlie.txt", "bravo.png"]
    );
    assert_eq!(
        result_names(&engine, SortColumn::Extension, true),
        ["alpha.md", "bravo.png", "charlie.txt"]
    );
    assert_eq!(
        result_names(&engine, SortColumn::Extension, false),
        ["charlie.txt", "bravo.png", "alpha.md"]
    );
}

#[test]
fn test_single_volume_name_query_falls_back_when_presorted_index_is_empty() {
    let (_temp_dir, engine) = engine_with_sorting_fixture();
    engine.update_volume('C', VolumeIndex::reset_presorted);

    assert_eq!(
        result_names(&engine, SortColumn::Name, true),
        ["alpha.md", "bravo.png", "charlie.txt"]
    );
    assert_eq!(
        result_names(&engine, SortColumn::Name, false),
        ["charlie.txt", "bravo.png", "alpha.md"]
    );
}

#[test]
fn test_presorted_order_rejects_dirty_or_missing_columns() {
    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![sorted_test_item(1, "a.txt", 1)]);

    assert!(vol.presorted_order(SortColumn::Name).is_none());
    vol.ensure_presorted_column(SortColumn::Name);
    assert!(vol.presorted_order(SortColumn::Name).is_some());
    assert!(vol.presorted_order(SortColumn::DateCreated).is_none());
    assert!(vol.presorted_order(SortColumn::Extension).is_none());

    vol.reset_presorted();
    assert!(
        vol.presorted_order(SortColumn::Name).is_none(),
        "a dirty presorted index is not a valid order"
    );
}

#[test]
fn a_cached_usn_outside_the_current_journal_window_is_not_usable() {
    let current = cairn_ntfs::usn::USN_JOURNAL_DATA_V0 {
        UsnJournalID: 7,
        FirstUsn: 100,
        NextUsn: 200,
        LowestValidUsn: 100,
        ..Default::default()
    };
    assert!(MultiVolumeEngine::cached_position_is_usable(
        7, 150, &current
    ));
    assert!(
        MultiVolumeEngine::cached_position_is_usable(0, 150, &current),
        "an unknown cached journal id is acceptable when the position is in range"
    );
    assert!(
        !MultiVolumeEngine::cached_position_is_usable(7, 99, &current),
        "a position before the journal's first USN cannot be replayed"
    );
    assert!(
        !MultiVolumeEngine::cached_position_is_usable(7, 201, &current),
        "a position ahead of the journal tail can never catch up"
    );
    assert!(
        !MultiVolumeEngine::cached_position_is_usable(8, 150, &current),
        "a different journal generation invalidates the saved position"
    );
}

#[test]
fn an_enormous_usn_backlog_is_rebuilt_instead_of_replayed() {
    assert!(!MultiVolumeEngine::backlog_is_too_large(
        0,
        64 * 1024 * 1024
    ));
    assert!(MultiVolumeEngine::backlog_is_too_large(
        0,
        64 * 1024 * 1024 + 1
    ));
}

#[test]
fn test_multi_volume_schwartzian_transform_sort() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let engine = MultiVolumeEngine::with_index_dir_and_drives(temp_dir.path(), vec![]);

    let mut vol_c = VolumeIndex::new('C');
    vol_c.ingest_items(vec![
        ExtractedItem {
            frn: 1,
            parent_frn: 5,
            name: "file_10.txt".to_string(),
            is_dir: false,
            size: 50,
            created_ts: 100,
            modified_ts: 300,
            flags: 0,
            is_reparse_point: false,
        },
        ExtractedItem {
            frn: 2,
            parent_frn: 5,
            name: "file_2.txt".to_string(),
            is_dir: false,
            size: 200,
            created_ts: 300,
            modified_ts: 100,
            flags: 0,
            is_reparse_point: false,
        },
    ]);

    let mut vol_d = VolumeIndex::new('D');
    vol_d.ingest_items(vec![
        ExtractedItem {
            frn: 1,
            parent_frn: 5,
            name: "file_1.txt".to_string(),
            is_dir: false,
            size: 100,
            created_ts: 200,
            modified_ts: 200,
            flags: 0,
            is_reparse_point: false,
        },
        ExtractedItem {
            frn: 2,
            parent_frn: 5,
            name: "file_20.txt".to_string(),
            is_dir: false,
            size: 10,
            created_ts: 400,
            modified_ts: 400,
            flags: 0,
            is_reparse_point: false,
        },
    ]);

    engine.add_volume(vol_c);
    engine.add_volume(vol_d);

    let cancel = CancellationToken::new();

    let outcome = engine.execute_search_multi(
        "",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let results = engine.test_items(outcome.rows);
    let total = outcome.total;
    assert_eq!(total, 4);
    let names: Vec<String> = engine.with_volumes(|vols| {
        results
            .iter()
            .map(|r| {
                let vol = &vols[&r.source_id.drive_letter().unwrap()];
                vol.record_name(&vol.records()[r.record_idx as usize])
                    .to_string()
            })
            .collect()
    });
    assert_eq!(
        names,
        ["file_1.txt", "file_2.txt", "file_10.txt", "file_20.txt"]
    );

    let outcome = engine.execute_search_multi(
        "",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, false),
        &cancel,
    );
    let results_desc = engine.test_items(outcome.rows);
    let names_desc: Vec<String> = engine.with_volumes(|vols| {
        results_desc
            .iter()
            .map(|r| {
                let vol = &vols[&r.source_id.drive_letter().unwrap()];
                vol.record_name(&vol.records()[r.record_idx as usize])
                    .to_string()
            })
            .collect()
    });
    assert_eq!(
        names_desc,
        ["file_20.txt", "file_10.txt", "file_2.txt", "file_1.txt"]
    );

    let outcome = engine.execute_search_multi(
        "",
        &QueryDefaults::default(),
        &sort(SortColumn::Size, true),
        &cancel,
    );
    let results_size = engine.test_items(outcome.rows);
    let sizes: Vec<u64> = engine.with_volumes(|vols| {
        results_size
            .iter()
            .map(|r| {
                let vol = &vols[&r.source_id.drive_letter().unwrap()];
                vol.records()[r.record_idx as usize].size
            })
            .collect()
    });
    assert_eq!(sizes, [10, 50, 100, 200]);

    let outcome = engine.execute_search_multi(
        "",
        &QueryDefaults::default(),
        &sort(SortColumn::DateModified, true),
        &cancel,
    );
    let results_mod = engine.test_items(outcome.rows);
    let dates: Vec<i64> = engine.with_volumes(|vols| {
        results_mod
            .iter()
            .map(|r| {
                let vol = &vols[&r.source_id.drive_letter().unwrap()];
                vol.records()[r.record_idx as usize].modified_ts
            })
            .collect()
    });
    assert_eq!(dates, [100, 200, 300, 400]);

    let mut vol_e = VolumeIndex::new('E');
    vol_e.ingest_items(vec![
        ExtractedItem {
            frn: 10,
            parent_frn: 5,
            name: "notes.TXT".to_string(),
            is_dir: false,
            size: 1,
            created_ts: 1,
            modified_ts: 1,
            flags: 0,
            is_reparse_point: false,
        },
        ExtractedItem {
            frn: 11,
            parent_frn: 5,
            name: "archive.zip".to_string(),
            is_dir: false,
            size: 1,
            created_ts: 1,
            modified_ts: 1,
            flags: 0,
            is_reparse_point: false,
        },
        ExtractedItem {
            frn: 12,
            parent_frn: 5,
            name: "doc.bin".to_string(),
            is_dir: false,
            size: 1,
            created_ts: 1,
            modified_ts: 1,
            flags: 0,
            is_reparse_point: false,
        },
    ]);
    engine.add_volume(vol_e);
    let outcome = engine.execute_search_multi(
        "",
        &QueryDefaults::default(),
        &sort(SortColumn::Extension, true),
        &cancel,
    );
    let results_ext = engine.test_items(outcome.rows);
    let exts: Vec<String> = engine.with_volumes(|vols| {
        results_ext
            .iter()
            .map(|r| {
                let vol = &vols[&r.source_id.drive_letter().unwrap()];
                let rec = &vol.records()[r.record_idx as usize];
                vol.arena()
                    .get_ext(rec.name_offset, rec.name_len, rec.ext_offset)
                    .to_ascii_lowercase()
            })
            .collect()
    });
    assert_eq!(exts, ["bin", "txt", "txt", "txt", "txt", "txt", "zip"]);
}

#[test]
fn single_volume_filtered_sort_and_exclusions_keep_presorted_unbuilt() {
    let temp = tempfile::tempdir().expect("tempdir");
    let cfg = ServiceConfig {
        excluded_paths: vec!["ExcludedDir".to_string()],
        ..Default::default()
    };
    let engine = MultiVolumeEngine::with_index_dir_drives_and_config(temp.path(), vec![], cfg);

    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![
        index_item(1, 0, "C:", true),
        index_item(2, 1, "ExcludedDir", true),
        sized_item(3, 2, "hidden_big.bin", false, 3 * 1024 * 1024),
        sized_item(4, 1, "zeta.bin", false, 2 * 1024 * 1024),
        sized_item(5, 1, "alpha.bin", false, 4 * 1024 * 1024),
        sized_item(6, 1, "small.bin", false, 512),
    ]);
    engine.add_volume(vol);

    let cancel = CancellationToken::new();
    let outcome = engine.execute_search_multi(
        "size:>1mb",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let results = engine.test_items(outcome.rows);
    let total = outcome.total;
    let total_bytes = outcome.total_bytes;
    assert_eq!(total, 3);
    assert_eq!(total_bytes, 9 * 1024 * 1024 + 512);
    let names = engine.with_volumes(|vols| {
        let v = &vols[&'C'];
        assert_eq!(v.memory_footprint().presorted_bytes, 0);
        results
            .iter()
            .map(|r| {
                v.record_name(&v.records()[r.record_idx as usize])
                    .to_string()
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(names, vec!["alpha.bin", "C:", "zeta.bin"]);

    let outcome = engine.execute_search_multi(
        "file: size:>1mb",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    let file_results = engine.test_items(outcome.rows);
    let file_total = outcome.total;
    let file_bytes = outcome.total_bytes;
    assert_eq!(file_total, 2);
    assert_eq!(file_bytes, 6 * 1024 * 1024);
    let file_names = engine.with_volumes(|vols| {
        let v = &vols[&'C'];
        assert_eq!(v.memory_footprint().presorted_bytes, 0);
        file_results
            .iter()
            .map(|r| {
                v.record_name(&v.records()[r.record_idx as usize])
                    .to_string()
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(file_names, vec!["alpha.bin", "zeta.bin"]);
}

#[test]
fn an_excluded_subtree_keeps_the_all_files_space_total() {
    fn fixture() -> VolumeIndex {
        let mut vol = VolumeIndex::new('C');
        vol.ingest_items(vec![
            index_item(1, 0, "C:", true),
            index_item(2, 1, "ExcludedDir", true),
            sized_item(3, 2, "hidden.bin", false, 3 * 1024 * 1024),
            sized_item(4, 1, "visible.bin", false, 1024),
        ]);
        vol
    }

    let temp = tempfile::tempdir().expect("tempdir");
    let cfg = ServiceConfig {
        excluded_paths: vec!["ExcludedDir".to_string()],
        ..Default::default()
    };
    let engine = MultiVolumeEngine::with_index_dir_drives_and_config(temp.path(), vec![], cfg);
    engine.add_volume(fixture());

    let cancel = CancellationToken::new();
    let defaults = QueryDefaults::default();
    let view =
        engine.execute_search_multi("C: ", &defaults, &sort(SortColumn::Name, true), &cancel);
    assert!(matches!(view.rows, MatchSet::AllFiles(_)));
    assert_eq!(
        view.total, 2,
        "the excluded directory and its file are not rows"
    );
    assert_eq!(
        view.total_bytes,
        3 * 1024 * 1024 + 1024,
        "the matched root's recursive space includes the excluded subtree"
    );

    let materialized =
        engine.execute_search_multi("C: ", &defaults, &sort(SortColumn::Length, true), &cancel);
    assert!(matches!(materialized.rows, MatchSet::Items(_)));
    assert_eq!(
        materialized.total_bytes, view.total_bytes,
        "the space total does not depend on how the rows are served"
    );

    let plain_temp = tempfile::tempdir().expect("tempdir");
    let plain = MultiVolumeEngine::with_index_dir_and_drives(plain_temp.path(), vec![]);
    plain.add_volume(fixture());
    let unruled =
        plain.execute_search_multi("C: ", &defaults, &sort(SortColumn::Name, true), &cancel);
    assert_eq!(
        unruled.total_bytes,
        3 * 1024 * 1024 + 1024,
        "the same fixture without rules reports the same space"
    );
}

#[test]
fn an_excluded_root_totals_the_visible_top_level_records() {
    let temp = tempfile::tempdir().expect("tempdir");
    let cfg = ServiceConfig {
        excluded_paths: vec!["*:".to_string()],
        ..Default::default()
    };
    let engine = MultiVolumeEngine::with_index_dir_drives_and_config(temp.path(), vec![], cfg);
    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![
        index_item(1, 0, "C:", true),
        index_item(2, 1, "ExcludedDir", true),
        sized_item(3, 2, "hidden.bin", false, 3 * 1024 * 1024),
        sized_item(4, 1, "visible.bin", false, 1024),
    ]);
    engine.add_volume(vol);

    let cancel = CancellationToken::new();
    let outcome = engine.execute_search_multi(
        "C: ",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    assert!(matches!(outcome.rows, MatchSet::AllFiles(_)));
    assert_eq!(
        outcome.total, 3,
        "the root is excluded; its descendants remain"
    );
    assert_eq!(
        outcome.total_bytes,
        3 * 1024 * 1024 + 1024,
        "the visible top-level records cover the same space"
    );
}

#[test]
fn a_volume_without_a_root_record_totals_its_visible_top_level() {
    let temp = tempfile::tempdir().expect("tempdir");
    let cfg = ServiceConfig {
        excluded_paths: vec!["private".to_string()],
        ..Default::default()
    };
    let engine = MultiVolumeEngine::with_index_dir_drives_and_config(temp.path(), vec![], cfg);
    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(vec![
        index_item(1, 0, "docs", true),
        index_item(2, 1, "private", true),
        sized_item(3, 2, "secret.bin", false, 3 * 1024 * 1024),
        sized_item(4, 0, "a.bin", false, 1024),
    ]);
    engine.add_volume(vol);

    let cancel = CancellationToken::new();
    let outcome = engine.execute_search_multi(
        "C: ",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
    );
    assert!(matches!(outcome.rows, MatchSet::AllFiles(_)));
    assert_eq!(outcome.total, 2, "docs and a.bin remain visible");
    assert_eq!(
        outcome.total_bytes,
        3 * 1024 * 1024 + 1024,
        "the visible top-level records cover the whole space"
    );
}

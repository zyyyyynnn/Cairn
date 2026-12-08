// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::sync_engine::content_pipeline::backfill::ContentRules;
use crate::sync_engine::content_pipeline::worker_process::WorkerProcessPort;
use crate::sync_engine::folder_source::{FolderSource, FolderWatchEvent};
use cairn_protocol::status::VolumeState;
use std::cell::RefCell;
use std::path::PathBuf;

type RecordedCall = (Vec<ContentIndexTask>, Vec<(u64, u64)>, bool);

struct RecordingWorkerPort {
    content_dir: PathBuf,
    calls: RefCell<Vec<RecordedCall>>,
}

impl RecordingWorkerPort {
    fn new(content_dir: PathBuf) -> Self {
        Self {
            content_dir,
            calls: RefCell::new(Vec::new()),
        }
    }
    fn all_tasks(&self) -> Vec<ContentIndexTask> {
        self.calls
            .borrow()
            .iter()
            .flat_map(|(tasks, _, _)| tasks.clone())
            .collect()
    }
}

impl WorkerProcessPort for RecordingWorkerPort {
    fn run_batch(
        &self,
        tasks: &[ContentIndexTask],
        deletions: &[(u64, u64)],
        clear: bool,
    ) -> BatchOutcome {
        self.calls
            .borrow_mut()
            .push((tasks.to_vec(), deletions.to_vec(), clear));
        let writer = ContentWriter::open_or_create(&self.content_dir).expect("content dir");
        if clear {
            writer.clear().expect("clear");
        }
        writer
            .delete_documents_deferred(deletions)
            .expect("delete docs");
        for task in tasks {
            let body = std::fs::read_to_string(&task.path).unwrap_or_default();
            writer
                .index_document_deferred(
                    task.volume_id,
                    task.frn,
                    task.size,
                    task.modified_ts,
                    &task.path,
                    &body,
                )
                .expect("index doc");
        }
        writer.commit().expect("commit");
        writer.wait_for_merges().expect("wait merges");
        BatchOutcome::Completed(WorkerBatchSummary {
            processed: tasks.len() as u64,
            failed: 0,
        })
    }
    fn wait_before_retry(&self) -> bool {
        true
    }
}

fn folder_engine(svc: &std::path::Path, config: ServiceConfig) -> MultiVolumeEngine {
    MultiVolumeEngine::with_paths(
        &svc.join("index"),
        &svc.join("content"),
        &svc.join("service.toml"),
        vec![],
        config,
    )
}

fn insert_folder(engine: &MultiVolumeEngine, root: &std::path::Path, sid: u32) -> SourceId {
    let source_id = SourceId(sid);
    let mut folder = FolderSource::new(source_id, root).expect("folder source");
    folder.rescan(&[]).expect("rescan");
    engine
        .folder_sources
        .write()
        .unwrap()
        .insert(source_id, folder);
    source_id
}

fn content_cfg() -> ServiceConfig {
    ServiceConfig {
        content_index_enabled: true,
        content_index_extensions: vec!["txt".to_string()],
        content_index_max_bytes: 1024,
        excluded_paths: Vec::new(),
        content_excluded_paths: Vec::new(),
        ..Default::default()
    }
}

#[test]
fn folder_backfill_indexes_eligible_files_and_pure_folder_scope_hits_content() {
    let temp = tempfile::tempdir().expect("temp");
    let root = temp.path().join("workspace");
    let svc = root.join("svc");
    std::fs::create_dir_all(root.join("sub")).expect("dirs");
    std::fs::write(root.join("note.txt"), "alpha needle body").expect("note");
    std::fs::write(root.join("sub").join("other.txt"), "beta needle body").expect("other");
    std::fs::write(root.join("skip.bin"), "needle in binary").expect("bin");
    std::fs::write(root.join("sub").join("big.txt"), "x".repeat(4096)).expect("big");
    std::fs::create_dir_all(svc.join("content")).expect("svc content");
    std::fs::write(svc.join("content").join("planted.txt"), "needle self").expect("planted");

    let mut cfg = content_cfg();
    cfg.content_excluded_paths = vec![
        root.join("sub")
            .join("big.txt")
            .to_string_lossy()
            .into_owned(),
    ];
    let engine = folder_engine(&svc, cfg);
    let sid = insert_folder(&engine, &root, 1000);

    let port = RecordingWorkerPort::new(svc.join("content"));
    engine.run_full_backfill_with(&port);

    let tasks = port.all_tasks();
    assert!(
        tasks.iter().all(|task| task.volume_id == u64::from(sid.0)),
        "folder tasks must carry the folder SourceId, got {tasks:?}"
    );
    assert_eq!(
        tasks.len(),
        2,
        "only eligible .txt files under the size cap"
    );
    assert!(
        tasks.iter().all(|task| !task.path.contains("svc")),
        "the service's own data under a folder root must never be indexed: {tasks:?}"
    );
    let status = engine.content_index_status();
    assert!(status.state.is_ready(), "status {status:?}");
    assert_eq!(status.indexed_documents, 2);

    let cancel = CancellationToken::new();
    let outcome = engine.execute_search_multi_scoped(
        "content:needle",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
        Some(sid),
    );
    assert_eq!(
        outcome.total, 2,
        "both needle files hit in pure folder scope"
    );
    let results = engine.test_items(outcome.rows);
    assert!(results.iter().all(|item| item.source_id == sid));

    let by_name = engine.execute_search_multi_scoped(
        "note",
        &QueryDefaults::default(),
        &sort(SortColumn::Name, true),
        &cancel,
        Some(sid),
    );
    assert_eq!(by_name.total, 1, "filename index must not regress");
}

fn apply_folder_delta(engine: &MultiVolumeEngine, port: &RecordingWorkerPort) {
    let cfg = engine.get_config();
    let rules = ContentRules::new(&cfg, &engine.self_data_dirs);
    let (tasks, deletions, _) = engine.collect_folder_content_delta(&rules);
    engine.run_incremental_with(&tasks, &deletions, |tasks, deletions, clear| {
        port.run_batch(tasks, deletions, clear)
    });
}

fn folder_root(engine: &MultiVolumeEngine, sid: SourceId) -> PathBuf {
    engine
        .folder_sources
        .read()
        .unwrap()
        .get(&sid)
        .expect("folder")
        .root_path
        .clone()
}

fn apply_events(engine: &MultiVolumeEngine, sid: SourceId, events: Vec<FolderWatchEvent>) {
    let mut folders = engine.folder_sources.write().unwrap();
    folders
        .get_mut(&sid)
        .expect("folder")
        .apply_folder_events(&events, None, 1_700_000_000);
}

fn search_total(engine: &MultiVolumeEngine, query: &str, scope: Option<SourceId>) -> usize {
    engine
        .execute_search_multi_scoped(
            query,
            &QueryDefaults::default(),
            &sort(SortColumn::Name, true),
            &CancellationToken::new(),
            scope,
        )
        .total
}

fn backfill_with(engine: &MultiVolumeEngine, port: &RecordingWorkerPort) {
    engine.run_full_backfill_with(port);
    let status = engine.content_index_status();
    assert!(status.state.is_ready(), "status {status:?}");
}

#[test]
fn folder_events_modify_add_delete_rename_and_rescan_sync_to_content() {
    let temp = tempfile::tempdir().expect("temp");
    let svc = temp.path().join("svc");
    let root = temp.path().join("workspace");
    std::fs::create_dir_all(&root).expect("dirs");
    std::fs::write(root.join("alpha.txt"), "first needle").expect("alpha");

    let engine = folder_engine(&svc, content_cfg());
    let sid = insert_folder(&engine, &root, 1000);
    let base = folder_root(&engine, sid);
    let port = RecordingWorkerPort::new(svc.join("content"));
    backfill_with(&engine, &port);
    assert_eq!(engine.content_index_status().indexed_documents, 1);
    assert_eq!(search_total(&engine, "content:needle", Some(sid)), 1);

    let alpha = base.join("alpha.txt");
    std::fs::write(&alpha, "second wobble content").expect("rewrite alpha");
    apply_events(
        &engine,
        sid,
        vec![FolderWatchEvent::Modified(alpha.clone())],
    );
    apply_folder_delta(&engine, &port);
    assert_eq!(search_total(&engine, "content:wobble", Some(sid)), 1);
    assert_eq!(search_total(&engine, "content:needle", Some(sid)), 0);
    assert_eq!(engine.content_index_status().indexed_documents, 1);

    let gamma = base.join("gamma.txt");
    std::fs::write(&gamma, "gamma ray").expect("gamma");
    apply_events(&engine, sid, vec![FolderWatchEvent::Added(gamma.clone())]);
    apply_folder_delta(&engine, &port);
    assert_eq!(search_total(&engine, "content:ray", Some(sid)), 1);
    assert_eq!(engine.content_index_status().indexed_documents, 2);

    std::fs::remove_file(&gamma).expect("remove gamma");
    apply_events(&engine, sid, vec![FolderWatchEvent::Removed(gamma)]);
    apply_folder_delta(&engine, &port);
    assert_eq!(search_total(&engine, "content:ray", Some(sid)), 0);
    assert_eq!(engine.content_index_status().indexed_documents, 1);

    let renamed = base.join("renamed.txt");
    std::fs::rename(&alpha, &renamed).expect("rename alpha");
    apply_events(
        &engine,
        sid,
        vec![FolderWatchEvent::Renamed {
            old_path: alpha,
            new_path: renamed.clone(),
        }],
    );
    apply_folder_delta(&engine, &port);
    assert_eq!(search_total(&engine, "content:wobble", Some(sid)), 1);
    assert_eq!(search_total(&engine, "alpha", Some(sid)), 0);
    assert_eq!(search_total(&engine, "renamed", Some(sid)), 1);
    assert_eq!(engine.content_index_status().indexed_documents, 1);

    std::fs::write(base.join("delta.txt"), "delta burst").expect("delta");
    {
        let mut folders = engine.folder_sources.write().unwrap();
        folders
            .get_mut(&sid)
            .expect("folder")
            .rescan(&[])
            .expect("rescan");
    }
    apply_folder_delta(&engine, &port);
    assert_eq!(search_total(&engine, "content:burst", Some(sid)), 1);
    assert_eq!(engine.content_index_status().indexed_documents, 2);

    std::fs::remove_dir_all(&base).expect("remove root");
    {
        let mut folders = engine.folder_sources.write().unwrap();
        let folder = folders.get_mut(&sid).expect("folder");
        let err = folder
            .rescan(&[])
            .expect_err("unreachable root fails the rescan");
        assert!(
            err.contains("unreachable"),
            "unexpected rescan error: {err}"
        );
        assert_eq!(folder.to_summary().status, VolumeState::Offline);
        assert!(
            folder.records().iter().any(|record| !record.is_tombstone()),
            "the offline snapshot keeps its records"
        );
    }
    assert_eq!(
        search_total(&engine, "content:burst", Some(sid)),
        1,
        "documents stay consistent with the retained offline snapshot"
    );
}

#[test]
fn removing_a_folder_source_clears_its_documents_without_touching_the_survivor() {
    let temp = tempfile::tempdir().expect("temp");
    let svc = temp.path().join("svc");
    let root_one = temp.path().join("ws_one");
    let root_two = temp.path().join("ws_two");
    std::fs::create_dir_all(&root_one).expect("dirs");
    std::fs::create_dir_all(&root_two).expect("dirs");
    std::fs::write(root_one.join("keep_one.txt"), "sharedkeep one").expect("one");
    std::fs::write(root_two.join("keep_two.txt"), "sharedkeep two").expect("two");

    let engine = folder_engine(&svc, content_cfg());
    let sid_one = insert_folder(&engine, &root_one, 1000);
    let sid_two = insert_folder(&engine, &root_two, 1001);
    let removed_frn = {
        let folders = engine.folder_sources.read().unwrap();
        folders
            .get(&sid_one)
            .expect("folder one")
            .records()
            .iter()
            .find(|record| !record.is_tombstone() && !record.is_dir())
            .expect("file record")
            .frn
    };
    let port = RecordingWorkerPort::new(svc.join("content"));
    backfill_with(&engine, &port);
    assert_eq!(engine.content_index_status().indexed_documents, 2);
    assert_eq!(search_total(&engine, "content:sharedkeep", None), 2);

    engine
        .folder_sources
        .write()
        .unwrap()
        .remove(&sid_one)
        .expect("folder one present");
    apply_folder_delta(&engine, &port);

    let recorded_deletions: Vec<(u64, u64)> = port
        .calls
        .borrow()
        .iter()
        .flat_map(|(_, deletions, _)| deletions.clone())
        .collect();
    assert!(
        recorded_deletions.contains(&(u64::from(sid_one.0), removed_frn)),
        "removal must queue the removed source documents, got {recorded_deletions:?}"
    );
    assert_eq!(engine.content_index_status().indexed_documents, 1);
    assert_eq!(search_total(&engine, "content:sharedkeep", None), 1);
    assert_eq!(
        search_total(&engine, "content:sharedkeep", Some(sid_two)),
        1
    );
    assert_eq!(search_total(&engine, "keep_two", Some(sid_two)), 1);
}

#[test]
fn reassigned_folder_source_id_invalidates_the_backfill_marker() {
    let temp = tempfile::tempdir().expect("temp");
    let svc = temp.path().join("svc");
    let root = temp.path().join("workspace");
    std::fs::create_dir_all(&root).expect("dirs");
    std::fs::write(root.join("note.txt"), "marker needle").expect("note");

    let engine = folder_engine(&svc, content_cfg());
    let sid = insert_folder(&engine, &root, 1000);
    let port = RecordingWorkerPort::new(svc.join("content"));
    backfill_with(&engine, &port);
    assert!(engine.backfill_marker_path().exists());
    drop(engine);

    let restarted = folder_engine(&svc, content_cfg());
    let reassigned = insert_folder(&restarted, &root, 1001);
    assert_ne!(reassigned, sid);
    assert!(
        !restarted.try_resume_content_index(),
        "documents keyed by the old id must not be resumed under a reassigned id"
    );
    assert!(!restarted.backfill_marker_path().exists());

    let port = RecordingWorkerPort::new(svc.join("content"));
    backfill_with(&restarted, &port);
    assert_eq!(
        search_total(&restarted, "content:needle", Some(reassigned)),
        1
    );
    assert!(restarted.backfill_marker_path().exists());
}

#[test]
fn failed_deletion_batch_keeps_the_registry_able_to_rederive_it() {
    let temp = tempfile::tempdir().expect("temp");
    let svc = temp.path().join("svc");
    let root = temp.path().join("workspace");
    std::fs::create_dir_all(&root).expect("dirs");
    std::fs::write(root.join("note.txt"), "retry needle").expect("note");

    let engine = folder_engine(&svc, content_cfg());
    let sid = insert_folder(&engine, &root, 1000);
    let frn = {
        let folders = engine.folder_sources.read().unwrap();
        folders
            .get(&sid)
            .expect("folder")
            .records()
            .iter()
            .find(|record| !record.is_tombstone() && !record.is_dir())
            .expect("file record")
            .frn
    };
    let port = RecordingWorkerPort::new(svc.join("content"));
    backfill_with(&engine, &port);
    assert_eq!(engine.content_index_status().indexed_documents, 1);

    engine
        .folder_sources
        .write()
        .unwrap()
        .remove(&sid)
        .expect("folder present");

    let cfg = engine.get_config();
    let rules = ContentRules::new(&cfg, &engine.self_data_dirs);
    let pair = (u64::from(sid.0), frn);
    let (_tasks, deletions, _) = engine.collect_folder_content_delta(&rules);
    assert_eq!(deletions, vec![pair]);

    let (tasks, deletions, _) = engine.collect_folder_content_delta(&rules);
    assert_eq!(
        deletions,
        vec![pair],
        "queued-but-unconfirmed deletion stays derivable after collect"
    );
    engine.run_incremental_with(&tasks, &deletions, |_, _, _| {
        BatchOutcome::failed("simulated worker failure")
    });

    let (tasks, deletions, _) = engine.collect_folder_content_delta(&rules);
    assert_eq!(
        deletions,
        vec![pair],
        "a failed deletion batch must remain derivable from the registry"
    );
    engine.run_incremental_with(&tasks, &deletions, |tasks, deletions, clear| {
        port.run_batch(tasks, deletions, clear)
    });

    let (tasks, deletions, _) = engine.collect_folder_content_delta(&rules);
    assert!(
        tasks.is_empty(),
        "confirmed work is not re-derived: {tasks:?}"
    );
    assert!(
        deletions.is_empty(),
        "confirmed deletion is not re-derived: {deletions:?}"
    );
    assert_eq!(engine.content_index_status().indexed_documents, 0);
}

#[test]
fn seed_loaded_on_resume_derives_deletion_for_a_file_removed_while_down() {
    let temp = tempfile::tempdir().expect("temp");
    let svc = temp.path().join("svc");
    let root = temp.path().join("workspace");
    std::fs::create_dir_all(&root).expect("dirs");
    std::fs::write(root.join("gone.txt"), "gone needle").expect("gone");
    std::fs::write(root.join("kept.txt"), "kept needle").expect("kept");

    let gone_frn;
    {
        let engine = folder_engine(&svc, content_cfg());
        let sid = insert_folder(&engine, &root, 1000);
        gone_frn = {
            let folders = engine.folder_sources.read().unwrap();
            let folder = folders.get(&sid).expect("folder");
            folder
                .records()
                .iter()
                .find(|record| {
                    !record.is_tombstone()
                        && !record.is_dir()
                        && folder.arena().get_name(record.name_offset, record.name_len)
                            == "gone.txt"
                })
                .expect("gone record")
                .frn
        };
        let port = RecordingWorkerPort::new(svc.join("content"));
        backfill_with(&engine, &port);
        assert_eq!(engine.content_index_status().indexed_documents, 2);
    }
    assert!(
        svc.join("content").join("folder-documents.bin").exists(),
        "backfill must persist the seed"
    );

    std::fs::remove_file(root.join("gone.txt")).expect("remove while down");

    let engine = folder_engine(&svc, content_cfg());
    let sid = insert_folder(&engine, &root, 1000);
    assert!(
        engine.try_resume_content_index(),
        "matching marker and seed must resume"
    );
    let port = RecordingWorkerPort::new(svc.join("content"));
    apply_folder_delta(&engine, &port);
    let recorded_deletions: Vec<(u64, u64)> = port
        .calls
        .borrow()
        .iter()
        .flat_map(|(_, deletions, _)| deletions.clone())
        .collect();
    assert!(
        recorded_deletions.contains(&(u64::from(sid.0), gone_frn)),
        "the seeded frn of the removed file must derive a deletion, got {recorded_deletions:?}"
    );
    assert_eq!(search_total(&engine, "content:kept", Some(sid)), 1);
    assert_eq!(engine.content_index_status().indexed_documents, 1);
}

#[test]
fn corrupt_folder_document_seed_rejects_resume() {
    let temp = tempfile::tempdir().expect("temp");
    let svc = temp.path().join("svc");
    let root = temp.path().join("workspace");
    std::fs::create_dir_all(&root).expect("dirs");
    std::fs::write(root.join("note.txt"), "seed needle").expect("note");
    {
        let engine = folder_engine(&svc, content_cfg());
        let _sid = insert_folder(&engine, &root, 1000);
        let port = RecordingWorkerPort::new(svc.join("content"));
        backfill_with(&engine, &port);
    }
    let seed_path = svc.join("content").join("folder-documents.bin");
    std::fs::write(&seed_path, b"not a seed").expect("corrupt seed");

    let restarted = folder_engine(&svc, content_cfg());
    let _sid = insert_folder(&restarted, &root, 1000);
    assert!(
        !restarted.try_resume_content_index(),
        "a corrupt seed must fall back to the rebuild path"
    );
    assert!(!restarted.backfill_marker_path().exists());
    assert!(
        !seed_path.exists(),
        "the corrupt seed is removed with the marker"
    );
}

#[test]
fn inline_clear_empties_the_folder_document_registry() {
    let temp = tempfile::tempdir().expect("temp");
    let svc = temp.path().join("svc");
    let root = temp.path().join("workspace");
    std::fs::create_dir_all(&root).expect("dirs");
    std::fs::write(root.join("note.txt"), "clear needle").expect("note");

    let engine = folder_engine(&svc, content_cfg());
    let _sid = insert_folder(&engine, &root, 1000);
    let port = RecordingWorkerPort::new(svc.join("content"));
    backfill_with(&engine, &port);
    assert_eq!(
        engine
            .content_pipeline
            .removed_folder_document_deletions(&HashSet::new())
            .len(),
        1,
        "registry holds the backfilled folder document"
    );

    assert!(
        engine.request_clear_content_index(),
        "inline clear must succeed without a thread"
    );
    assert!(
        engine
            .content_pipeline
            .removed_folder_document_deletions(&HashSet::new())
            .is_empty(),
        "inline clear must empty the folder document registry like the threaded clear"
    );
    assert!(!svc.join("content").join("folder-documents.bin").exists());
}

fn folder_document_seed_bytes(svc: &std::path::Path) -> Vec<u8> {
    std::fs::read(svc.join("content").join("folder-documents.bin")).expect("seed file")
}

fn seed_contains_frn(bytes: &[u8], frn: u64) -> bool {
    bytes.windows(8).any(|window| window == frn.to_le_bytes())
}

#[test]
fn an_empty_folder_source_and_a_document_folder_source_both_resume() {
    let temp = tempfile::tempdir().expect("temp");
    let svc = temp.path().join("svc");
    let empty_root = temp.path().join("empty_ws");
    let docs_root = temp.path().join("docs_ws");
    std::fs::create_dir_all(&empty_root).expect("dirs");
    std::fs::create_dir_all(&docs_root).expect("dirs");
    std::fs::write(empty_root.join("skip.bin"), "ineligible").expect("bin");
    std::fs::write(docs_root.join("note.txt"), "shared needle").expect("note");

    {
        let engine = folder_engine(&svc, content_cfg());
        insert_folder(&engine, &empty_root, 1000);
        insert_folder(&engine, &docs_root, 1001);
        let port = RecordingWorkerPort::new(svc.join("content"));
        backfill_with(&engine, &port);
        assert_eq!(engine.content_index_status().indexed_documents, 1);
    }
    assert!(svc.join("content").join("folder-documents.bin").exists());

    let restarted = folder_engine(&svc, content_cfg());
    insert_folder(&restarted, &empty_root, 1000);
    insert_folder(&restarted, &docs_root, 1001);
    assert!(
        restarted.try_resume_content_index(),
        "a zero-document source must not break seed source matching"
    );
    assert_eq!(
        restarted
            .content_pipeline
            .removed_folder_document_deletions(&HashSet::new())
            .len(),
        1,
        "only the document source seeds registry entries"
    );
}

#[test]
fn a_single_empty_folder_source_resumes_when_volumes_carry_documents() {
    let temp = tempfile::tempdir().expect("temp");
    let svc = temp.path().join("svc");
    let empty_root = temp.path().join("empty_ws");
    std::fs::create_dir_all(&empty_root).expect("dirs");

    let insert_volume = |engine: &MultiVolumeEngine| {
        let (volume, _frns) = volume_with_files(&[(&["docs", "vol.txt"], 0)]);
        engine.add_volume(volume);
    };
    {
        let engine = folder_engine(&svc, content_cfg());
        insert_volume(&engine);
        insert_folder(&engine, &empty_root, 1000);
        let port = RecordingWorkerPort::new(svc.join("content"));
        backfill_with(&engine, &port);
        assert_eq!(engine.content_index_status().indexed_documents, 1);
    }

    let restarted = folder_engine(&svc, content_cfg());
    insert_volume(&restarted);
    insert_folder(&restarted, &empty_root, 1000);
    assert!(
        restarted.try_resume_content_index(),
        "a lone zero-document folder source must resume"
    );
    assert!(
        restarted
            .content_pipeline
            .removed_folder_document_deletions(&HashSet::new())
            .is_empty(),
        "the empty group seeds no registry entries"
    );
}

#[test]
fn a_failed_folder_document_seed_write_suppresses_the_backfill_marker() {
    let temp = tempfile::tempdir().expect("temp");
    let svc = temp.path().join("svc");
    let root = temp.path().join("workspace");
    std::fs::create_dir_all(&root).expect("dirs");
    std::fs::write(root.join("note.txt"), "marker needle").expect("note");

    let engine = folder_engine(&svc, content_cfg());
    insert_folder(&engine, &root, 1000);
    let port = RecordingWorkerPort::new(svc.join("content"));
    backfill_with(&engine, &port);
    assert!(engine.backfill_marker_path().exists());

    let seed_path = svc.join("content").join("folder-documents.bin");
    std::fs::remove_file(&seed_path).expect("remove seed file");
    std::fs::create_dir(&seed_path).expect("seed path becomes a directory");
    std::fs::remove_file(engine.backfill_marker_path()).expect("remove marker");

    engine.write_backfill_marker(&engine.get_config(), engine.folder_source_identities());

    assert!(
        !engine.backfill_marker_path().exists(),
        "no marker may be written on top of a stale or missing seed"
    );
    assert!(
        seed_path.is_dir(),
        "the failed seed write leaves no seed file"
    );
}

#[test]
fn incremental_folder_batches_flush_the_document_seed_at_the_change_threshold() {
    let temp = tempfile::tempdir().expect("temp");
    let svc = temp.path().join("svc");
    let root = temp.path().join("workspace");
    std::fs::create_dir_all(&root).expect("dirs");
    std::fs::write(root.join("note.txt"), "seed needle").expect("note");

    let engine = folder_engine(&svc, content_cfg());
    let sid = insert_folder(&engine, &root, 1000);
    let port = RecordingWorkerPort::new(svc.join("content"));
    backfill_with(&engine, &port);

    let seed_before = folder_document_seed_bytes(&svc);
    let below_threshold_frn = 610_000_001u64;
    engine.run_incremental_with(
        &[ContentIndexTask {
            volume_id: u64::from(sid.0),
            frn: below_threshold_frn,
            size: 1,
            modified_ts: 1,
            path: "synthetic-below.txt".to_string(),
        }],
        &[],
        |tasks, deletions, clear| port.run_batch(tasks, deletions, clear),
    );
    assert_eq!(
        folder_document_seed_bytes(&svc),
        seed_before,
        "one folder change below every threshold leaves the seed untouched"
    );

    let threshold_frn = 610_001_024u64;
    let tasks: Vec<ContentIndexTask> = (0..1023)
        .map(|offset| ContentIndexTask {
            volume_id: u64::from(sid.0),
            frn: below_threshold_frn + 1 + offset,
            size: 1,
            modified_ts: 1,
            path: format!("synthetic-{offset}.txt"),
        })
        .collect();
    assert_eq!(tasks.last().expect("tasks").frn, threshold_frn);
    {
        let mut state = engine.content_pipeline.folder_documents.lock().unwrap();
        let past = std::time::Instant::now() - std::time::Duration::from_secs(121);
        if let crate::sync_engine::content_pipeline::SeedSync::Dirty {
            last_attempt,
            last_written,
            ..
        } = &mut state.sync
        {
            *last_attempt = Some(past);
            *last_written = Some(past);
        }
    }
    engine.run_incremental_with(&tasks, &[], |tasks, deletions, clear| {
        port.run_batch(tasks, deletions, clear)
    });

    let seed_after = folder_document_seed_bytes(&svc);
    assert_ne!(seed_after, seed_before);
    assert!(
        seed_contains_frn(&seed_after, threshold_frn),
        "reaching the change threshold persists the accumulated registry"
    );
    assert!(seed_contains_frn(&seed_after, below_threshold_frn));
}

#[test]
fn an_uncovered_seed_flush_leaves_the_seed_due_without_cooldown() {
    let temp = tempfile::tempdir().expect("temp");
    let svc = temp.path().join("svc");
    let root = temp.path().join("workspace");
    std::fs::create_dir_all(&root).expect("dirs");
    std::fs::write(root.join("note.txt"), "attempt needle").expect("note");

    let engine = folder_engine(&svc, content_cfg());
    let sid = insert_folder(&engine, &root, 1000);
    let port = RecordingWorkerPort::new(svc.join("content"));
    backfill_with(&engine, &port);

    let pending_frn = 640_000_001u64;
    engine.run_incremental_with(
        &[ContentIndexTask {
            volume_id: u64::from(sid.0),
            frn: pending_frn,
            size: 1,
            modified_ts: 1,
            path: "synthetic-attempt.txt".to_string(),
        }],
        &[],
        |tasks, deletions, clear| port.run_batch(tasks, deletions, clear),
    );
    {
        let mut state = engine.content_pipeline.folder_documents.lock().unwrap();
        let past = std::time::Instant::now() - std::time::Duration::from_secs(121);
        if let crate::sync_engine::content_pipeline::SeedSync::Dirty {
            last_attempt,
            last_written,
            ..
        } = &mut state.sync
        {
            *last_attempt = None;
            *last_written = Some(past);
        }
    }
    assert!(engine.content_pipeline.folder_document_seed_due(false));
    assert!(
        !engine
            .content_pipeline
            .flush_folder_document_seed(true, Vec::new)
    );
    assert!(
        engine.content_pipeline.folder_document_seed_due(false),
        "a coverage failure is not a write attempt and must not start the cooldown"
    );
    assert!(
        engine
            .content_pipeline
            .flush_folder_document_seed(true, || engine.folder_source_identities())
    );
    assert!(seed_contains_frn(
        &folder_document_seed_bytes(&svc),
        pending_frn
    ));
}
#[test]
fn a_failed_seed_write_starts_the_cooldown_from_the_failure() {
    let temp = tempfile::tempdir().expect("temp");
    let svc = temp.path().join("svc");
    let root = temp.path().join("workspace");
    std::fs::create_dir_all(&root).expect("dirs");
    std::fs::write(root.join("note.txt"), "failure needle").expect("note");

    let engine = folder_engine(&svc, content_cfg());
    let sid = insert_folder(&engine, &root, 1000);
    let port = RecordingWorkerPort::new(svc.join("content"));
    backfill_with(&engine, &port);

    let pending_frn = 650_000_001u64;
    engine.run_incremental_with(
        &[ContentIndexTask {
            volume_id: u64::from(sid.0),
            frn: pending_frn,
            size: 1,
            modified_ts: 1,
            path: "synthetic-failure.txt".to_string(),
        }],
        &[],
        |tasks, deletions, clear| port.run_batch(tasks, deletions, clear),
    );
    {
        let mut state = engine.content_pipeline.folder_documents.lock().unwrap();
        let past = std::time::Instant::now() - std::time::Duration::from_secs(121);
        if let crate::sync_engine::content_pipeline::SeedSync::Dirty {
            last_attempt,
            last_written,
            ..
        } = &mut state.sync
        {
            *last_attempt = None;
            *last_written = Some(past);
        }
    }
    assert!(engine.content_pipeline.folder_document_seed_due(false));
    let seed_path = svc.join("content").join("folder-documents.bin");
    std::fs::remove_file(&seed_path).expect("remove seed file");
    std::fs::create_dir(&seed_path).expect("seed path becomes a directory");
    assert!(
        !engine
            .content_pipeline
            .flush_folder_document_seed(true, || engine.folder_source_identities(),)
    );
    assert!(
        !engine.content_pipeline.folder_document_seed_due(false),
        "a failed write must start the cooldown from the failure"
    );
    {
        let mut state = engine.content_pipeline.folder_documents.lock().unwrap();
        let past = std::time::Instant::now() - std::time::Duration::from_secs(121);
        if let crate::sync_engine::content_pipeline::SeedSync::Dirty { last_attempt, .. } =
            &mut state.sync
        {
            *last_attempt = Some(past);
        }
    }
    assert!(engine.content_pipeline.folder_document_seed_due(false));
}
#[test]
fn stopping_the_content_worker_flushes_the_pending_folder_document_seed() {
    let temp = tempfile::tempdir().expect("temp");
    let svc = temp.path().join("svc");
    let root = temp.path().join("workspace");
    std::fs::create_dir_all(&root).expect("dirs");
    std::fs::write(root.join("note.txt"), "flush needle").expect("note");

    let engine = folder_engine(&svc, content_cfg());
    let sid = insert_folder(&engine, &root, 1000);
    let port = RecordingWorkerPort::new(svc.join("content"));
    backfill_with(&engine, &port);

    let pending_frn = 620_000_007u64;
    engine.run_incremental_with(
        &[ContentIndexTask {
            volume_id: u64::from(sid.0),
            frn: pending_frn,
            size: 1,
            modified_ts: 1,
            path: "synthetic-pending.txt".to_string(),
        }],
        &[],
        |tasks, deletions, clear| port.run_batch(tasks, deletions, clear),
    );
    assert!(
        !seed_contains_frn(&folder_document_seed_bytes(&svc), pending_frn),
        "below-threshold changes stay unflushed until a flush path runs"
    );

    engine.stop_content_worker();

    assert!(
        seed_contains_frn(&folder_document_seed_bytes(&svc), pending_frn),
        "the stop path persists the final registry"
    );
}

#[test]
fn folder_backfill_excludes_service_data_passed_with_dot_segments() {
    let temp = tempfile::tempdir().expect("temp");
    let root = temp.path().join("workspace");
    let svc = root.join("svc");
    std::fs::create_dir_all(root.join("sub")).expect("dirs");
    std::fs::write(root.join("note.txt"), "alpha needle body").expect("note");
    std::fs::create_dir_all(svc.join("content")).expect("svc content");
    std::fs::write(svc.join("content").join("planted.txt"), "needle self").expect("planted");

    let engine = folder_engine(&svc.join("..").join("svc"), content_cfg());
    let sid = insert_folder(&engine, &root, 1000);
    let port = RecordingWorkerPort::new(svc.join("content"));
    engine.run_full_backfill_with(&port);

    let tasks = port.all_tasks();
    assert_eq!(
        tasks.len(),
        1,
        "only the workspace note may be indexed: {tasks:?}"
    );
    assert!(
        tasks.iter().all(|task| task.volume_id == u64::from(sid.0)),
        "folder tasks must carry the folder SourceId, got {tasks:?}"
    );
}

#[test]
fn folder_metadata_refresh_and_failed_content_clear_advance_index_revision() {
    let temp = tempfile::tempdir().expect("temp");
    let root = temp.path().join("workspace");
    let svc = temp.path().join("svc");
    std::fs::create_dir_all(&root).expect("dirs");
    let note = root.join("note.txt");
    std::fs::write(&note, "short").expect("note");

    let engine = folder_engine(&svc, content_cfg());
    let sid = insert_folder(&engine, &root, 1000);
    let frn = {
        let mut folders = engine.folder_sources.write().unwrap();
        let folder = folders.get_mut(&sid).expect("folder");
        let frn = folder
            .records()
            .iter()
            .find(|r| !r.is_tombstone() && !r.is_dir())
            .expect("note record")
            .frn;
        folder.queue_pending_content_change(frn);
        frn
    };
    let _ = frn;

    std::fs::write(&note, "much longer note payload on disk").expect("rewrite");
    let before_meta = engine.index_revision();
    engine.process_pending_data_changes();
    assert!(
        engine.index_revision() > before_meta,
        "folder metadata refresh during pending-data drain must advance index revision"
    );

    let before_clear = engine.index_revision();
    struct FailingClearPort;
    impl WorkerProcessPort for FailingClearPort {
        fn run_batch(
            &self,
            _tasks: &[cairn_protocol::ContentIndexTask],
            _deletions: &[(u64, u64)],
            _clear: bool,
        ) -> BatchOutcome {
            BatchOutcome::failed("simulated clear failure")
        }

        fn wait_before_retry(&self) -> bool {
            false
        }
    }
    engine.run_clear_content_with(&FailingClearPort);
    assert!(
        engine.index_revision() > before_clear,
        "a failed content clear that drops the searcher must still advance index revision"
    );
}

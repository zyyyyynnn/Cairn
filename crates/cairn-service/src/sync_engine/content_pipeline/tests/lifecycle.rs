// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::super::*;
use super::wait_for_content_status;
use crate::config::ServiceConfig;
use crate::sync_engine::MultiVolumeEngine;
use cairn_content::ContentWriter;
use std::sync::Barrier;
use std::time::Duration;

#[test]
fn reset_cancel_stays_latched_after_shutdown_even_under_concurrency() {
    let temp = tempfile::tempdir().unwrap();
    let cfg = ServiceConfig {
        content_index_enabled: true,
        ..Default::default()
    };
    let engine = Arc::new(MultiVolumeEngine::with_paths(
        &temp.path().join("index"),
        &temp.path().join("content"),
        &temp.path().join("service.toml"),
        vec![],
        cfg,
    ));

    let barrier = Arc::new(Barrier::new(3));
    let reset_engine = Arc::clone(&engine);
    let reset_barrier = Arc::clone(&barrier);
    let reset = std::thread::spawn(move || {
        reset_barrier.wait();
        for _ in 0..32 {
            let _ = reset_engine.content_pipeline.reset_cancel();
        }
    });
    let stop_engine = Arc::clone(&engine);
    let stop_barrier = Arc::clone(&barrier);
    let stop = std::thread::spawn(move || {
        stop_barrier.wait();
        stop_engine.stop_content_worker();
    });
    barrier.wait();
    reset.join().expect("reset thread");
    stop.join().expect("stop thread");

    assert!(!engine.content_pipeline.reset_cancel());
    assert!(engine.content_pipeline.is_cancelled());
}

#[test]
fn ensure_content_runtime_resumes_and_clear_inline_leaves_clean_state() {
    let temp = tempfile::tempdir().unwrap();
    let content_dir = temp.path().join("content");
    let cfg = ServiceConfig {
        content_index_enabled: true,
        ..Default::default()
    };

    {
        let writer = ContentWriter::open_or_create(&content_dir).unwrap();
        writer
            .index_document_deferred(1, 2, 11, 100, "C:\\sample.txt", "hello world")
            .unwrap();
        writer.commit().unwrap();
        writer.wait_for_merges().unwrap();
    }

    let engine = Arc::new(MultiVolumeEngine::with_paths(
        &temp.path().join("index"),
        &content_dir,
        &temp.path().join("service.toml"),
        vec![],
        cfg.clone(),
    ));
    engine.content_pipeline.set_ready(1, 64);
    engine
        .content_pipeline
        .write_backfill_marker(&cfg, Vec::new());
    assert!(engine.backfill_marker_path().exists());
    engine
        .content_pipeline
        .set_state(ContentIndexState::Backfilling {
            processed: 0,
            total: 0,
        });

    let tmps: Vec<_> = std::fs::read_dir(&content_dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(tmps.is_empty(), "leftover tmp markers: {tmps:?}");

    engine.ensure_content_runtime();
    wait_for_content_status(
        &engine,
        |status| status.state == ContentIndexState::Ready,
        Duration::from_secs(5),
    );
    engine.stop_content_worker();

    let offline_engine = Arc::new(MultiVolumeEngine::with_paths(
        &temp.path().join("index2"),
        &content_dir,
        &temp.path().join("service2.toml"),
        vec![],
        ServiceConfig {
            content_index_enabled: false,
            ..Default::default()
        },
    ));
    assert!(offline_engine.request_clear_content_index());
    assert_eq!(
        offline_engine.content_index_status().state,
        ContentIndexState::Disabled
    );
    assert!(!offline_engine.backfill_marker_path().exists());
}

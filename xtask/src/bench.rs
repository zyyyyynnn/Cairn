// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Deterministic cost-model benchmark. `--check` is a fixed 100k-fixture regression gate;
//! SM-1/SM-2 acceptance at 4M records is measured per release.

use cairn_core::engine::CancellationToken;
use cairn_core::frn_index::IndexMemoryFootprint;
use cairn_core::model::{FLAG_DIRECTORY, FileRecord};
use cairn_core::path_cache::root_path_for_drive;
use cairn_core::property_store::{PropertySideTables, RecordPropertyData, SourceId};
use cairn_core::query::{QueryPolicy, SourceView, execute_query};
use cairn_core::sort::{SortColumn, SortDirection, SortSpec};
use cairn_core::syntax::{QueryDefaults, parse_query_with};
use cairn_ntfs::mft::ExtractedItem;
use cairn_service::persistence::load_volume_index;
use cairn_service::sync_engine::{MultiVolumeEngine, VolumeIndex};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CHECK_FIXTURE_COUNT: usize = 100_000;
const MEMORY_BUDGET_BYTES_PER_RECORD: f64 = 125.0;
const PROPERTY_BUDGET_BYTES_PER_RECORD: f64 = 160.0;
const CHECK_P95_BUDGET_MS: u64 = 250;
const ROOT_FRN: u64 = 5;

const BENCHMARK_PREFIXES: [&str; 15] = [
    "cairn",
    "system",
    "kernel",
    "build",
    "debug",
    "release",
    "doc",
    "架构",
    "设计",
    "报告",
    "test",
    "benchmark",
    "everything",
    "windows",
    "index",
];

const BENCHMARK_EXTS: [&str; 12] = [
    "rs", "txt", "md", "docx", "xlsx", "pptx", "pdf", "exe", "dll", "log", "toml", "json",
];

const BENCHMARK_PARENTS: [&str; 5] = [
    r"C:\Windows\System32\drivers",
    r"C:\Users\User\Documents\Work\2026",
    r"C:\Workspace\Projects\Cairn\crates",
    r"C:\Program Files\Common Files\System",
    r"C:\Data\Archives\Logs\Monthly",
];

struct QueryMeasurement {
    query: &'static str,
    matches: usize,
    p95: Duration,
}

/// Runs `probe` twice to warm caches, samples it `runs` times, and returns the sorted elapsed
/// times. The median and P95 index arithmetic is shared by every latency table below.
fn sample_latencies(runs: usize, mut probe: impl FnMut()) -> Vec<Duration> {
    for _ in 0..2 {
        probe();
    }
    let mut latencies = Vec::with_capacity(runs);
    for _ in 0..runs {
        let t0 = Instant::now();
        probe();
        latencies.push(t0.elapsed());
    }
    latencies.sort();
    latencies
}

fn median(latencies: &[Duration]) -> Duration {
    latencies[latencies.len() / 2]
}

fn p95(latencies: &[Duration]) -> Duration {
    latencies[((latencies.len() as f64 * 0.95) as usize).min(latencies.len() - 1)]
}

fn trace_stage(stage: &str) {
    if std::env::var_os("CAIRN_BENCH_TRACE").is_some() {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        println!("STAGE {stage} {timestamp}");
    }
}

fn ensure_dir_chain(
    dirs: &mut HashMap<String, u64>,
    items: &mut Vec<ExtractedItem>,
    next_frn: &mut u64,
    parent_path: &str,
) -> u64 {
    if let Some(&frn) = dirs.get(parent_path) {
        return frn;
    }

    let trimmed = parent_path.trim_end_matches(['\\', '/']);
    let without_drive = trimmed
        .strip_prefix("C:\\")
        .or_else(|| trimmed.strip_prefix("C:/"))
        .or_else(|| trimmed.strip_prefix("C:"))
        .unwrap_or(trimmed);

    if without_drive.is_empty() {
        return ROOT_FRN;
    }

    let mut current_path = String::from("C:");
    let mut parent_frn = ROOT_FRN;

    for segment in without_drive.split(['\\', '/']).filter(|s| !s.is_empty()) {
        current_path.push('\\');
        current_path.push_str(segment);
        if let Some(&frn) = dirs.get(&current_path) {
            parent_frn = frn;
            continue;
        }

        let frn = *next_frn;
        *next_frn += 1;
        dirs.insert(current_path.clone(), frn);
        items.push(ExtractedItem {
            frn,
            parent_frn,
            name: segment.to_string(),
            is_dir: true,
            size: 0,
            created_ts: 1_600_000_000,
            modified_ts: 1_600_000_000,
            flags: FLAG_DIRECTORY,
            is_reparse_point: false,
        });
        parent_frn = frn;
    }

    parent_frn
}

fn build_fixture_items(
    corpus_path: Option<&Path>,
    fallback_count: usize,
) -> Result<Vec<ExtractedItem>, Box<dyn std::error::Error>> {
    let mut items = Vec::with_capacity(fallback_count + 32);
    let mut dirs = HashMap::from([(String::from("C:"), ROOT_FRN)]);
    let mut next_frn = 100u64;

    if let Some(path) = corpus_path.filter(|p| p.exists()) {
        let reader = BufReader::new(File::open(path)?);
        for line in reader.lines() {
            let line = line?;
            let mut parts = line.split('\t');
            let Some(name) = parts.next() else { continue };
            let Some(parent) = parts.next() else { continue };
            let Some(size_str) = parts.next() else {
                continue;
            };
            let Some(ts_str) = parts.next() else { continue };

            let size: u64 = size_str.parse().unwrap_or(0);
            let ts: i64 = ts_str.parse().unwrap_or(0);
            let parent_frn = ensure_dir_chain(&mut dirs, &mut items, &mut next_frn, parent);
            let frn = next_frn;
            next_frn += 1;

            items.push(ExtractedItem {
                frn,
                parent_frn,
                name: name.to_string(),
                is_dir: false,
                size,
                created_ts: ts,
                modified_ts: ts,
                flags: 0,
                is_reparse_point: false,
            });
        }
        return Ok(items);
    }

    for parent in BENCHMARK_PARENTS {
        ensure_dir_chain(&mut dirs, &mut items, &mut next_frn, parent);
    }

    let file_target = fallback_count.saturating_sub(items.len());
    for i in 0..file_target {
        let prefix = BENCHMARK_PREFIXES[i % BENCHMARK_PREFIXES.len()];
        let ext = BENCHMARK_EXTS[i % BENCHMARK_EXTS.len()];
        let parent = BENCHMARK_PARENTS[i % BENCHMARK_PARENTS.len()];
        let parent_frn = dirs[parent];
        let frn = next_frn;
        next_frn += 1;

        items.push(ExtractedItem {
            frn,
            parent_frn,
            name: format!("{prefix}_{i:07}.{ext}"),
            is_dir: false,
            size: (i as u64 * 1024) % (10 * 1024 * 1024),
            created_ts: 1_600_000_000 + i as i64,
            modified_ts: 1_600_000_000 + i as i64,
            flags: 0,
            is_reparse_point: false,
        });
    }

    Ok(items)
}

fn build_benchmark_engine(items: Vec<ExtractedItem>, index_dir: &Path) -> MultiVolumeEngine {
    let engine = MultiVolumeEngine::with_index_dir_and_drives(index_dir, Vec::new());
    let mut vol = VolumeIndex::new('C');
    vol.ingest_items(items);
    engine.add_volume(vol);
    engine
}

/// Side-table population at the requested coverage: every Nth eligible file record carries
/// all five quick properties, mirroring a steady state where `CairnWorker` extracted the
/// media/document subset of the corpus. Each slot records the record's own `modified_ts`, or
/// reads would reject it as stale.
fn build_property_tables(
    volume: &VolumeIndex,
    coverage_stride: u64,
    unique_strings: bool,
) -> PropertySideTables {
    let mut tables = PropertySideTables::new(true);
    let source = SourceId::for_drive('C').expect("drive letter maps to a SourceId");
    let records = volume.records();
    let arena = volume.arena();
    let mut eligible_by_extension: HashMap<&str, u64> = HashMap::new();
    for rec in records.iter().filter(|rec| {
        !rec.is_dir() && !rec.is_tombstone() && !rec.is_reparse_point() && rec.size > 0
    }) {
        let extension = arena.get_ext(rec.name_offset, rec.name_len, rec.ext_offset);
        let eligible_index = eligible_by_extension.entry(extension).or_default();
        if !eligible_index.is_multiple_of(coverage_stride) {
            *eligible_index += 1;
            continue;
        }
        *eligible_index += 1;
        let name = arena.get_name(rec.name_offset, rec.name_len);
        let prefix_index = name
            .chars()
            .map(|ch| ch as usize)
            .fold(0usize, |acc, ch| acc.wrapping_add(ch as u32 as usize))
            % BENCHMARK_PREFIXES.len();
        let author = if unique_strings {
            format!(
                "{} Author Name {}",
                BENCHMARK_PREFIXES[prefix_index], rec.frn
            )
        } else {
            format!("{} Author Name", BENCHMARK_PREFIXES[prefix_index])
        };
        let tags = if unique_strings {
            format!("alpha;beta;gamma;delta;echo;{rec_frn}", rec_frn = rec.frn)
        } else {
            "alpha;beta;gamma;delta;echo".to_string()
        };
        tables.upsert(
            source,
            rec.frn,
            &RecordPropertyData {
                length_ms: Some(30_000 + rec.modified_ts.rem_euclid(3_600_000) as u64),
                author: Some(author),
                tags: Some(tags),
                dimensions: Some((3840, 2160)),
                framerate_mfps: Some(29_970),
            },
            rec.modified_ts,
        );
    }
    tables.compact_strings();
    tables
}

fn measure_cache_load(
    engine: &MultiVolumeEngine,
    index_dir: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let cache_dir = index_dir.join("cache-load");
    trace_stage("cache-start");
    let save_start = Instant::now();
    let saved = engine.with_volumes(|volumes| volumes[&'C'].save_to_dir(&cache_dir))?;
    let save_elapsed = save_start.elapsed();
    let load_start = Instant::now();
    let loaded = load_volume_index(&saved)?;
    let mut restored = VolumeIndex::new('C');
    restored.restore_from_loaded(loaded);
    let load_elapsed = load_start.elapsed();
    trace_stage("cache-end");
    println!(
        "Cache round trip (OS-warm): save {:?} | load + validate + FRN rebuild {:?} | {} records",
        save_elapsed,
        load_elapsed,
        restored.records().len()
    );
    Ok(())
}

/// Measures property-memory and property-query costs at the same seam the service executes
/// through: `cairn_core::query::execute_query` over the volume's `SourceView`.
fn measure_property_index(
    engine: &MultiVolumeEngine,
    runs: usize,
    cancel: &CancellationToken,
    property_ratio: f64,
    unique_strings: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let coverage_stride = (1.0 / property_ratio).round() as u64;
    let mut tables = PropertySideTables::new(true);
    let mut property_bytes = 0usize;
    let property_queries = [
        "author:cairn",
        "author:cairn tags:alpha",
        "length:>1m",
        "dimensions:3840x2160",
        "fps:>25",
        "ext:pdf author:cairn",
    ];
    let defaults = QueryDefaults::default();
    let root = root_path_for_drive('C');

    engine.with_volumes(|vols| -> Result<(), Box<dyn std::error::Error>> {
        let vol = &vols[&'C'];
        println!("--- Property Build ---");
        trace_stage("property-build-start");
        let property_build_start = Instant::now();
        tables = build_property_tables(vol, coverage_stride, unique_strings);
        let property_build_elapsed = property_build_start.elapsed();
        trace_stage("property-build-end");
        property_bytes = tables.allocated_bytes();
        let covered = tables.record_count();
        println!("Property build: {property_build_elapsed:?} | {covered} records");
        println!(
            "Property coverage: {covered} of {} eligible records (1 in {coverage_stride})",
            vol.records()
                .iter()
                .filter(|rec| {
                    !rec.is_dir() && !rec.is_tombstone() && !rec.is_reparse_point() && rec.size > 0
                })
                .count(),
        );
        println!(
            "Property string cardinality: {}",
            if unique_strings { "unique" } else { "low" }
        );

        let view = SourceView {
            source_id: SourceId::for_drive('C').expect("drive letter maps to a SourceId"),
            root_prefix: &root,
            records: vol.records(),
            arena: vol.arena(),
            path_cache: vol.path_cache(),
            generation: vol.generation(),
        };

        println!(
            "
--- Property Query Latency (Warmup 2x, Samples {runs}x) ---"
        );
        println!(
            "{:<28} {:<12} {:<12} {:<10}",
            "Query", "Matches", "Median", "P95"
        );
        println!("{}", "-".repeat(66));

        for &q in &property_queries {
            let expr = parse_query_with(q, &defaults);
            let mut matches = 0usize;
            let latencies = sample_latencies(runs, || {
                let result = execute_query(&view, &tables, &expr, &QueryPolicy::default(), cancel);
                matches = result.rows.len();
            });
            if matches == 0 {
                return Err(format!("property benchmark query {q:?} returned no matches").into());
            }
            println!(
                "{q:<28} {matches:<12} {:<12?} {:<10?}",
                median(&latencies),
                p95(&latencies)
            );
        }

        println!("--- Property Sort ---");
        trace_stage("property-sort-start");
        let expr = parse_query_with("", &defaults);
        let policy = QueryPolicy {
            sort: SortSpec::single(SortColumn::Author, SortDirection::Ascending),
            ..Default::default()
        };
        let latencies = sample_latencies(runs, || {
            let _ = execute_query(&view, &tables, &expr, &policy, cancel);
        });
        trace_stage("property-sort-end");
        println!(
            "{:<28} {:<12} {:<12?} {:<10?}",
            "<all sorted by author>",
            vol.live_count(),
            median(&latencies),
            p95(&latencies),
        );
        Ok(())
    })?;

    let fp = engine.memory_footprint();
    let per_record = (fp.total_bytes() + property_bytes) as f64 / fp.record_count.max(1) as f64;
    println!(
        "
--- Property Memory Ledger ---"
    );
    println!(
        "Base index {:.2} B/record | property tables {:.2} MB ({:.2} B/record at {property_ratio:.3} coverage) | combined {:.2} B/record vs {:.2} B/record budget",
        fp.bytes_per_record(),
        property_bytes as f64 / (1024.0 * 1024.0),
        property_bytes as f64 / fp.record_count.max(1) as f64,
        per_record,
        PROPERTY_BUDGET_BYTES_PER_RECORD,
    );
    if per_record > PROPERTY_BUDGET_BYTES_PER_RECORD {
        return Err(format!(
            "Property budget exceeded: combined {per_record:.2} B/record > {PROPERTY_BUDGET_BYTES_PER_RECORD} B/record"
        )
        .into());
    }
    Ok(())
}

fn print_footprint(label: &str, fp: &IndexMemoryFootprint) {
    let mb = |bytes: usize| bytes as f64 / (1024.0 * 1024.0);
    println!("\n--- {label} Memory Ledger ---");
    println!(
        "Records: {} (live {}), FileRecord={} B, Total={:.2} MB ({:.2} B/record)",
        fp.record_count,
        fp.live_count,
        std::mem::size_of::<FileRecord>(),
        mb(fp.total_bytes()),
        fp.bytes_per_record()
    );
    println!(
        "  records={:.2} MB | arena={:.2} MB | folded={:.2} MB | frn_lookup={:.2} MB",
        mb(fp.records_bytes),
        mb(fp.arena_bytes),
        mb(fp.folded_arena_bytes),
        mb(fp.frn_lookup_bytes),
    );
    println!(
        "  presorted={:.2} MB | dir_sizes={:.2} MB | path_cache={:.2} MB | scratch={:.2} MB",
        mb(fp.presorted_bytes),
        mb(fp.directory_sizes_bytes),
        mb(fp.path_cache_bytes),
        mb(fp.scratch_bytes),
    );
}

fn validate_check_thresholds(
    idle: &IndexMemoryFootprint,
    warm: &IndexMemoryFootprint,
    measurements: &[QueryMeasurement],
) -> Result<(), String> {
    if idle.record_count == 0 {
        return Err("Memory regression: benchmark fixture is empty".to_string());
    }
    if idle.presorted_bytes != 0 {
        return Err(format!(
            "Memory regression: idle presorted_bytes should be 0 (lazy), got {}",
            idle.presorted_bytes
        ));
    }
    if idle.bytes_per_record() > MEMORY_BUDGET_BYTES_PER_RECORD {
        return Err(format!(
            "Memory regression: idle footprint {:.2} B/record exceeds {:.2} B/record ({idle:?})",
            idle.bytes_per_record(),
            MEMORY_BUDGET_BYTES_PER_RECORD
        ));
    }
    if warm.bytes_per_record() > MEMORY_BUDGET_BYTES_PER_RECORD {
        return Err(format!(
            "Memory regression: single-column warm footprint {:.2} B/record exceeds {:.2} B/record ({warm:?})",
            warm.bytes_per_record(),
            MEMORY_BUDGET_BYTES_PER_RECORD
        ));
    }

    let budget = Duration::from_millis(CHECK_P95_BUDGET_MS);
    for m in measurements {
        if m.matches == 0 {
            return Err(format!(
                "Query regression: benchmark query {:?} returned 0 matches",
                m.query
            ));
        }
        if m.p95 > budget {
            return Err(format!(
                "Query regression: query {:?} P95 {:?} exceeded regression ceiling {:?}",
                m.query, m.p95, budget
            ));
        }
    }

    Ok(())
}

pub fn run_benchmark(
    corpus_path: &Path,
    runs: usize,
    check: bool,
    records: usize,
    property_index: bool,
    property_ratio: f64,
    unique_property_strings: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let effective_runs = runs.max(1);
    let fixture_count = if check {
        CHECK_FIXTURE_COUNT
    } else {
        records.max(1)
    };
    let use_corpus = if check { None } else { Some(corpus_path) };

    println!("=== Cairn Engine Benchmark ===");
    match use_corpus.filter(|p| p.exists()) {
        Some(p) => println!("Loading synthetic corpus from {p:?}..."),
        None => {
            println!("Generating {fixture_count} deterministic multi-level records in memory...")
        }
    }

    let start_load = Instant::now();
    let items = build_fixture_items(use_corpus, fixture_count)?;
    let temp_dir = tempfile::tempdir()?;
    let engine = build_benchmark_engine(items, temp_dir.path());
    let load_dur = start_load.elapsed();

    let idle_footprint = engine.memory_footprint();
    println!(
        "Loaded {} records in {:?}",
        idle_footprint.record_count, load_dur
    );
    print_footprint("Idle (Lazy Presort)", &idle_footprint);
    measure_cache_load(&engine, temp_dir.path())?;

    let benchmark_queries = [
        "cairn",
        "system",
        "*.rs",
        "ext:rs;txt",
        "size:>1mb",
        "^:build",
        "$:log",
        "架构",
        "cairn|system",
        "ext:rs size:<500kb",
        "Documents\\",
        "",
    ];

    println!("\n--- Query Latency Benchmark (Warmup 2x, Samples {effective_runs}x) ---");
    println!(
        "{:<25} {:<12} {:<12} {:<10}",
        "Query", "Matches", "Median", "P95"
    );
    println!("{}", "-".repeat(62));

    let defaults = QueryDefaults::default();
    let sort_spec = SortSpec::default();
    let cancel = CancellationToken::new();
    let mut measurements = Vec::with_capacity(benchmark_queries.len());

    for &q in &benchmark_queries {
        let mut match_count = 0usize;
        let latencies = sample_latencies(effective_runs, || {
            let outcome = engine.execute_search_multi(q, &defaults, &sort_spec, &cancel);
            match_count = outcome.total;
        });
        let median = median(&latencies);
        let p95 = p95(&latencies);

        let label = if q.is_empty() { "<all>" } else { q };
        println!("{label:<25} {match_count:<12} {median:<12?} {p95:<10?}");
        measurements.push(QueryMeasurement {
            query: label,
            matches: match_count,
            p95,
        });
    }

    let warm_footprint = engine.memory_footprint();
    print_footprint("Warm (Post-Query + SortColumn::Name)", &warm_footprint);

    if property_index {
        measure_property_index(
            &engine,
            effective_runs,
            &cancel,
            property_ratio,
            unique_property_strings,
        )?;
    }

    if check {
        validate_check_thresholds(&idle_footprint, &warm_footprint, &measurements)
            .map_err(|err| -> Box<dyn std::error::Error> { err.into() })?;
    } else if idle_footprint.bytes_per_record() > MEMORY_BUDGET_BYTES_PER_RECORD {
        return Err(format!(
            "Memory regression: idle full-ledger {:.2} B/record exceeds {:.2} B/record",
            idle_footprint.bytes_per_record(),
            MEMORY_BUDGET_BYTES_PER_RECORD
        )
        .into());
    }

    println!("\nBenchmark completed successfully.");
    Ok(())
}

#[cfg(test)]
mod property_bench_tests {
    use super::*;
    use crate::parse_property_ratio;
    use cairn_core::property_store::SourceId;

    #[test]
    fn the_ratio_boundary_refuses_zero_and_out_of_range_values() {
        assert_eq!(
            parse_property_ratio("0"),
            Err("property_ratio must be within (0, 1], got 0".to_string())
        );
        assert_eq!(
            parse_property_ratio("-0.5"),
            Err("property_ratio must be within (0, 1], got -0.5".to_string())
        );
        assert_eq!(
            parse_property_ratio("1.5"),
            Err("property_ratio must be within (0, 1], got 1.5".to_string())
        );
        assert!(
            parse_property_ratio("abc").is_err(),
            "non-numeric input refused"
        );
        assert_eq!(parse_property_ratio("0.125"), Ok(0.125));
        assert_eq!(parse_property_ratio("1"), Ok(1.0));
    }

    #[test]
    fn property_slots_record_the_record_version_they_were_built_from() {
        let items = build_fixture_items(None, 200).expect("fixture");
        let mut vol = VolumeIndex::new('C');
        vol.ingest_items(items);
        let tables = build_property_tables(&vol, 8, false);
        let source = SourceId::for_drive('C').expect("drive letter maps to a SourceId");
        let sampled = vol
            .records()
            .iter()
            .find(|rec| tables.get(source, rec.frn, rec.modified_ts).is_some())
            .expect("the 1/8 stratified fixture covers some records");
        assert!(
            tables
                .get(source, sampled.frn, sampled.modified_ts + 1)
                .is_none(),
            "a slot must reject a different record version"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_fixture_builds_multi_level_directory_paths_without_flattening() {
        let items = build_fixture_items(None, 200).expect("fixture");
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let engine = build_benchmark_engine(items, temp_dir.path());

        // Directory hits resolve to their own parent, so pick a file below the
        // deepest fixture directory: its resolved parent proves the chain kept
        // every intermediate level instead of flattening to one component.
        let resolved_parent = engine.with_volumes(|vols| {
            let vol = &vols[&'C'];
            assert!(!vol.records().is_empty(), "the fixture must carry records");
            vol.records()
                .iter()
                .filter(|rec| rec.flags & FLAG_DIRECTORY == 0)
                .find_map(|rec| {
                    let path = vol.path_cache().get_full_path(
                        vol.records(),
                        vol.arena(),
                        'C',
                        rec.parent_idx,
                    );
                    path.contains(r"\Users\User\Documents\Work\2026")
                        .then_some(path)
                })
        });
        assert!(
            resolved_parent.is_some(),
            "expected a file whose parent resolves to the full multi-level path"
        );
    }

    #[test]
    fn validate_check_thresholds_rejects_unaccounted_lookup_bloat_and_slow_queries() {
        let base_idle = IndexMemoryFootprint {
            record_count: 10_000,
            live_count: 10_000,
            records_bytes: 480_000,
            arena_bytes: 160_000,
            folded_arena_bytes: 160_000,
            frn_lookup_bytes: 180_000,
            presorted_bytes: 0,
            property_store_bytes: 0,
            directory_sizes_bytes: 0,
            path_cache_bytes: 8_000,
            scratch_bytes: 0,
        };
        let base_warm = IndexMemoryFootprint {
            presorted_bytes: 40_000,
            ..base_idle
        };
        let fast = vec![QueryMeasurement {
            query: "cairn",
            matches: 100,
            p95: Duration::from_millis(5),
        }];
        assert!(validate_check_thresholds(&base_idle, &base_warm, &fast).is_ok());

        // Even though records + arena alone look small, bloated frn_lookup pushes total > 125 B/rec.
        let bloated_idle = IndexMemoryFootprint {
            frn_lookup_bytes: 500_000,
            ..base_idle
        };
        let err = validate_check_thresholds(&bloated_idle, &base_warm, &fast).unwrap_err();
        assert!(err.contains("exceeds 125.00 B/record"), "{err}");

        let slow = vec![QueryMeasurement {
            query: "*.rs",
            matches: 100,
            p95: Duration::from_millis(300),
        }];
        let slow_err = validate_check_thresholds(&base_idle, &base_warm, &slow).unwrap_err();
        assert!(slow_err.contains("regression ceiling"), "{slow_err}");
    }
}

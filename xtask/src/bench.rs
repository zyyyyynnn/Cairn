// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Deterministic cost-model benchmark. `--check` is a fixed 100k-fixture regression gate;
//! Acceptance at 4M records is measured per release. Sampling starts after an untimed
//! all-files query that builds the shared name order, matching GUI startup.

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
use xtask::output::{
    Cell, KeyValues, OutputMode, Table, TableFooter, clean_path, format_bytes, format_count,
    format_duration, format_latency_ms, format_mib, print_section, print_title,
};

const CHECK_FIXTURE_COUNT: usize = 100_000;
const CHECK_MIN_SAMPLES: usize = 100;
const SYNTHETIC_4M_MEMORY_BUDGET_BYTES_PER_RECORD: f64 = 110.0;
const CHECK_MEMORY_BUDGET_BYTES_PER_RECORD: f64 = 125.0;
const PRESORTED_BUDGET_BYTES_PER_RECORD: f64 = 4.0;
const SYNTHETIC_4M_PROPERTY_BUDGET_BYTES_PER_RECORD: f64 = 145.0;
const CHECK_P95_BUDGET_MS: u64 = 10;
const INDEX_BUILD_BUDGET_MS: u64 = 3_000;
const CACHE_LOAD_BUDGET_MS: u64 = 600;
const SYNTHETIC_4M_RECORDS: usize = 4_000_000;
const PROPERTY_DEFAULT_BUDGET_BYTES_PER_RECORD: f64 = 160.0;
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
    r"C:\Work\Cairn\src",
    r"C:\Program Files\Common Files\System",
    r"C:\Data\Archives\Logs\Monthly",
];

struct QueryMeasurement {
    query: &'static str,
    matches: usize,
    p95: Duration,
}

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
    let rank = (latencies.len() * 95).div_ceil(100);
    latencies[rank - 1]
}

fn max_latency(latencies: &[Duration]) -> Duration {
    latencies[latencies.len() - 1]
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
    let vol = VolumeIndex::from_complete_baseline('C', items);
    engine.add_volume(vol);
    engine
}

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
) -> Result<(Duration, Duration, usize), Box<dyn std::error::Error>> {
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
    Ok((save_elapsed, load_elapsed, restored.records().len()))
}

fn measure_property_index(
    engine: &MultiVolumeEngine,
    runs: usize,
    cancel: &CancellationToken,
    property_ratio: f64,
    unique_strings: bool,
    budget_b_per_record: f64,
    mode: OutputMode,
) -> Result<(bool, String), Box<dyn std::error::Error>> {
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
        print_section(mode, "Property Index");
        trace_stage("property-build-start");
        let property_build_start = Instant::now();
        tables = build_property_tables(vol, coverage_stride, unique_strings);
        let property_build_elapsed = property_build_start.elapsed();
        trace_stage("property-build-end");
        property_bytes = tables.allocated_bytes();
        let covered = tables.record_count();
        let eligible = vol
            .records()
            .iter()
            .filter(|rec| {
                !rec.is_dir() && !rec.is_tombstone() && !rec.is_reparse_point() && rec.size > 0
            })
            .count();

        let mut build_kv = KeyValues::new();
        build_kv.push(
            "Build",
            format!(
                "{} ({} records)",
                format_duration(property_build_elapsed),
                format_count(covered)
            ),
        );
        build_kv.push(
            "Coverage",
            format!(
                "{} / {} eligible (1 in {coverage_stride})",
                format_count(covered),
                format_count(eligible)
            ),
        );
        build_kv.push("Cardinality", if unique_strings { "unique" } else { "low" });
        print!("{}", build_kv.render(mode, 2));

        let view = SourceView {
            source_id: SourceId::for_drive('C').expect("drive letter maps to a SourceId"),
            root_prefix: &root,
            records: vol.records(),
            arena: vol.arena(),
            path_cache: vol.path_cache(),
            generation: vol.generation(),
        };

        print_section(
            mode,
            &format!("Property Query Latency (warmup 2x · samples {runs}x)"),
        );
        let mut table = Table::new(&["MATCHES", "MEDIAN", "P95", "MAX", "QUERY"]);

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
            table.push_row(vec![
                Cell::plain(format_count(matches)),
                Cell::plain(format_latency_ms(median(&latencies))),
                Cell::plain(format_latency_ms(p95(&latencies))),
                Cell::plain(format_latency_ms(max_latency(&latencies))),
                Cell::plain(q),
            ]);
        }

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
        table.push_row(vec![
            Cell::plain(format_count(
                usize::try_from(vol.live_count()).unwrap_or(usize::MAX),
            )),
            Cell::plain(format_latency_ms(median(&latencies))),
            Cell::plain(format_latency_ms(p95(&latencies))),
            Cell::plain(format_latency_ms(max_latency(&latencies))),
            Cell::plain("<all sorted by author>"),
        ]);
        print!("{}", table.render(mode, 2));
        Ok(())
    })?;

    let fp = engine.memory_footprint();
    let per_record = (fp.total_bytes() + property_bytes) as f64 / fp.record_count.max(1) as f64;
    print_section(mode, "Property Memory Ledger");
    let mut mem_kv = KeyValues::new();
    mem_kv.push("Base Index", format!("{:.2} B/rec", fp.bytes_per_record()));
    mem_kv.push(
        "Property Tables",
        format!(
            "{} ({:.2} B/rec at {property_ratio:.3} coverage)",
            format_bytes(property_bytes as u64),
            property_bytes as f64 / fp.record_count.max(1) as f64
        ),
    );
    mem_kv.push(
        "Combined",
        format!("{per_record:.2} B/rec (budget <= {budget_b_per_record:.2} B/rec)"),
    );
    print!("{}", mem_kv.render(mode, 2));

    let ok = per_record <= budget_b_per_record;
    let detail =
        format!("combined {per_record:.2} B/rec (budget <= {budget_b_per_record:.2} B/rec)");
    Ok((ok, detail))
}

fn memory_ledger_row(stage: &str, fp: &IndexMemoryFootprint) -> Vec<Cell> {
    vec![
        Cell::plain(stage),
        Cell::plain(format_mib(fp.total_bytes())),
        Cell::plain(format!("{:.2} B/rec", fp.bytes_per_record())),
        Cell::plain(format_mib(fp.records_bytes)),
        Cell::plain(format_mib(fp.arena_bytes)),
        Cell::plain(format_mib(fp.folded_arena_bytes)),
        Cell::plain(format_mib(fp.frn_lookup_bytes)),
        Cell::plain(format_mib(fp.presorted_bytes)),
    ]
}

fn base_bytes_per_record(fp: &IndexMemoryFootprint) -> f64 {
    fp.total_bytes().saturating_sub(fp.presorted_bytes) as f64 / fp.record_count.max(1) as f64
}

fn presorted_bytes_per_record(fp: &IndexMemoryFootprint) -> f64 {
    fp.presorted_bytes as f64 / fp.record_count.max(1) as f64
}

fn synthetic_4m(records: usize, synthetic: bool) -> bool {
    synthetic && records == SYNTHETIC_4M_RECORDS
}

fn within_budget(load: Duration, enforced: bool, budget_ms: u64) -> bool {
    !enforced || load <= Duration::from_millis(budget_ms)
}

fn memory_within_limits(
    idle: &IndexMemoryFootprint,
    warm: &IndexMemoryFootprint,
    base_budget_b_per_record: f64,
) -> bool {
    idle.record_count > 0
        && idle.presorted_bytes == 0
        && base_bytes_per_record(idle) <= base_budget_b_per_record
        && base_bytes_per_record(warm) <= base_budget_b_per_record
        && presorted_bytes_per_record(warm) <= PRESORTED_BUDGET_BYTES_PER_RECORD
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
    if idle.bytes_per_record() > CHECK_MEMORY_BUDGET_BYTES_PER_RECORD {
        return Err(format!(
            "Memory regression: idle footprint {:.2} B/record exceeds {:.2} B/record ({idle:?})",
            idle.bytes_per_record(),
            CHECK_MEMORY_BUDGET_BYTES_PER_RECORD
        ));
    }
    let warm_base = base_bytes_per_record(warm);
    if warm_base > CHECK_MEMORY_BUDGET_BYTES_PER_RECORD {
        return Err(format!(
            "Memory regression: single-column warm base footprint {warm_base:.2} B/record exceeds {CHECK_MEMORY_BUDGET_BYTES_PER_RECORD:.2} B/record ({warm:?})"
        ));
    }
    let warm_presorted = presorted_bytes_per_record(warm);
    if warm_presorted > PRESORTED_BUDGET_BYTES_PER_RECORD {
        return Err(format!(
            "Memory regression: single-column warm presorted footprint {warm_presorted:.2} B/record exceeds {PRESORTED_BUDGET_BYTES_PER_RECORD:.2} B/record ({warm:?})"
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
    let bench_started = Instant::now();
    let mode = OutputMode::from_env();
    let effective_runs = runs.max(if check { CHECK_MIN_SAMPLES } else { 1 });
    let fixture_count = if check {
        CHECK_FIXTURE_COUNT
    } else {
        records.max(1)
    };
    let use_corpus = if check { None } else { Some(corpus_path) };

    let corpus = use_corpus.filter(|p| p.exists());
    let synthetic = corpus.is_none();
    let fixture_desc = match corpus {
        Some(p) => format!("corpus ({})", clean_path(p)),
        None => "synthetic in-memory".to_string(),
    };

    let start_load = Instant::now();
    let items = build_fixture_items(use_corpus, fixture_count)?;
    let temp_dir = tempfile::tempdir()?;
    let _ = cairn_service::service::initialize_query_runtime();
    let engine = build_benchmark_engine(items, temp_dir.path());
    let load_dur = start_load.elapsed();

    let idle_footprint = engine.memory_footprint();
    let (cache_save_dur, cache_load_dur, _) = measure_cache_load(&engine, temp_dir.path())?;

    let subtitle = if check {
        format!(
            "{} records · check gate",
            format_count(idle_footprint.record_count)
        )
    } else {
        format!("{} records", format_count(idle_footprint.record_count))
    };
    print_title(mode, "Cairn Engine Benchmark", Some(&subtitle));
    let mut meta = KeyValues::new();
    meta.push("Fixture", fixture_desc);
    meta.push(
        "Records",
        format!(
            "{} live · FileRecord {} B",
            format_count(idle_footprint.live_count),
            size_of::<FileRecord>()
        ),
    );
    let synthetic_4m_run = synthetic_4m(idle_footprint.record_count, synthetic);
    let timing_gated = synthetic_4m_run && !cfg!(debug_assertions);
    meta.push("Index Build", format_duration(load_dur));
    meta.push(
        "Cache I/O",
        format!(
            "save {} · load+rebuild {}",
            format_latency_ms(cache_save_dur),
            format_latency_ms(cache_load_dur)
        ),
    );
    print!("{}", meta.render(mode, 2));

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
        "path:cairn",
        r"C:\Work\Cairn\src ext:rs",
        "",
    ];

    let defaults = QueryDefaults::default();
    let sort_spec = SortSpec::default();
    let cancel = CancellationToken::new();
    let _ = engine.execute_search_multi("", &defaults, &sort_spec, &cancel);
    let mut measurements = Vec::with_capacity(benchmark_queries.len());
    let mut query_table = Table::new(&["MATCHES", "MEDIAN", "P95", "MAX", "QUERY"]);

    for &q in &benchmark_queries {
        let mut match_count = 0usize;
        let latencies = sample_latencies(effective_runs, || {
            let outcome = engine.execute_search_multi(q, &defaults, &sort_spec, &cancel);
            match_count = outcome.total;
        });
        let median_dur = median(&latencies);
        let p95_dur = p95(&latencies);

        let label = if q.is_empty() { "<all>" } else { q };
        query_table.push_row(vec![
            Cell::plain(format_count(match_count)),
            Cell::plain(format_latency_ms(median_dur)),
            Cell::plain(format_latency_ms(p95_dur)),
            Cell::plain(format_latency_ms(max_latency(&latencies))),
            Cell::plain(label),
        ]);
        measurements.push(QueryMeasurement {
            query: label,
            matches: match_count,
            p95: p95_dur,
        });
    }

    let warm_footprint = engine.memory_footprint();
    let mem_budget = if synthetic_4m_run {
        SYNTHETIC_4M_MEMORY_BUDGET_BYTES_PER_RECORD
    } else {
        CHECK_MEMORY_BUDGET_BYTES_PER_RECORD
    };
    let mem_ok = memory_within_limits(&idle_footprint, &warm_footprint, mem_budget);
    let mem_detail = format!(
        "idle {:.2} B/rec · warm {:.2} base + {:.2} presorted B/rec (budgets <= {mem_budget:.2} + <= {PRESORTED_BUDGET_BYTES_PER_RECORD:.2} B/rec)",
        base_bytes_per_record(&idle_footprint),
        base_bytes_per_record(&warm_footprint),
        presorted_bytes_per_record(&warm_footprint)
    );

    print_section(mode, "Memory Ledger");
    let mut mem_table = Table::new(&[
        "STAGE",
        "TOTAL",
        "PER RECORD",
        "RECORDS",
        "ARENA",
        "FOLDED",
        "FRN",
        "PRESORT",
    ]);
    mem_table.push_row(memory_ledger_row("Idle", &idle_footprint));
    mem_table.push_row(memory_ledger_row("Warm", &warm_footprint));
    print!("{}", mem_table.render(mode, 2));

    let worst_p95 = measurements
        .iter()
        .map(|m| m.p95)
        .max()
        .unwrap_or(Duration::ZERO);
    let latency_budget = Duration::from_millis(CHECK_P95_BUDGET_MS);
    let latency_ok = measurements
        .iter()
        .all(|m| m.matches > 0 && (!check || m.p95 <= latency_budget));
    let latency_detail = if check {
        format!(
            "{} queries · worst P95 {} (budget <= {CHECK_P95_BUDGET_MS}.00ms)",
            measurements.len(),
            format_latency_ms(worst_p95)
        )
    } else {
        format!(
            "{} queries · worst P95 {}",
            measurements.len(),
            format_latency_ms(worst_p95)
        )
    };

    let build_budget = Duration::from_millis(INDEX_BUILD_BUDGET_MS);
    let build_ok = within_budget(load_dur, timing_gated, INDEX_BUILD_BUDGET_MS);
    let build_detail = format!(
        "index build {} (budget <= {})",
        format_duration(load_dur),
        format_duration(build_budget)
    );
    let cache_budget = Duration::from_millis(CACHE_LOAD_BUDGET_MS);
    let cache_ok = within_budget(cache_load_dur, timing_gated, CACHE_LOAD_BUDGET_MS);
    let cache_detail = format!(
        "cache load+rebuild {} (budget <= {})",
        format_latency_ms(cache_load_dur),
        format_duration(cache_budget)
    );

    print_section(
        mode,
        &format!("Query Latency (warmup 2x · samples {effective_runs}x)"),
    );
    print!("{}", query_table.render(mode, 2));

    let property_result = if property_index {
        let property_budget =
            if synthetic_4m_run && property_ratio == 1.0 && !unique_property_strings {
                SYNTHETIC_4M_PROPERTY_BUDGET_BYTES_PER_RECORD
            } else {
                PROPERTY_DEFAULT_BUDGET_BYTES_PER_RECORD
            };
        Some(measure_property_index(
            &engine,
            effective_runs,
            &cancel,
            property_ratio,
            unique_property_strings,
            property_budget,
            mode,
        )?)
    } else {
        None
    };

    let mut summary = Table::new(&["STATUS", "CHECK", "DETAIL"]);
    summary.push_row(vec![
        if mem_ok { Cell::pass() } else { Cell::fail() },
        Cell::plain("memory"),
        Cell::plain(mem_detail.clone()),
    ]);
    summary.push_row(vec![
        if latency_ok {
            Cell::pass()
        } else {
            Cell::fail()
        },
        Cell::plain("latency"),
        Cell::plain(latency_detail),
    ]);
    if timing_gated {
        summary.push_row(vec![
            if build_ok { Cell::pass() } else { Cell::fail() },
            Cell::plain("index build"),
            Cell::plain(build_detail.clone()),
        ]);
        summary.push_row(vec![
            if cache_ok { Cell::pass() } else { Cell::fail() },
            Cell::plain("cache load"),
            Cell::plain(cache_detail.clone()),
        ]);
    }
    let timed_checks = if timing_gated { 2usize } else { 0usize };
    let mut total_checks = 2usize + timed_checks;
    let mut passed_checks = usize::from(mem_ok)
        + usize::from(latency_ok)
        + if timing_gated {
            usize::from(build_ok) + usize::from(cache_ok)
        } else {
            0
        };
    if let Some((prop_ok, ref prop_detail)) = property_result {
        total_checks += 1;
        passed_checks += usize::from(prop_ok);
        summary.push_row(vec![
            if prop_ok { Cell::pass() } else { Cell::fail() },
            Cell::plain("property"),
            Cell::plain(prop_detail),
        ]);
    }
    let wall = format_duration(bench_started.elapsed());
    let failed_checks = total_checks - passed_checks;
    let summary_footer = if failed_checks == 0 {
        TableFooter::pass(format!(
            "{passed_checks}/{total_checks} passed ({wall} wall)"
        ))
    } else {
        TableFooter::fail(format!(
            "{passed_checks} passed, {failed_checks} failed ({wall} wall)"
        ))
    };
    print_section(mode, "Summary");
    print!("{}", summary.render_with_footer(mode, 2, &summary_footer));

    if let Some((false, prop_detail)) = property_result {
        return Err(format!("Property budget exceeded: {prop_detail}").into());
    }
    if !build_ok {
        return Err(format!("Index build budget exceeded: {build_detail}").into());
    }
    if !cache_ok {
        return Err(format!("Cache load budget exceeded: {cache_detail}").into());
    }
    if check {
        validate_check_thresholds(&idle_footprint, &warm_footprint, &measurements)
            .map_err(|err| -> Box<dyn std::error::Error> { err.into() })?;
    } else if !mem_ok {
        return Err(format!("Memory regression: {mem_detail}").into());
    }

    Ok(())
}

#[cfg(test)]
mod property_bench_tests {
    use super::*;
    use crate::parse_property_ratio;

    #[test]
    fn timing_gate_applies_only_to_the_synthetic_4m_caliber() {
        assert!(synthetic_4m(4_000_000, true));
        assert!(!synthetic_4m(999_999, true));
        assert!(!synthetic_4m(3_999_999, true));
        assert!(!synthetic_4m(4_000_001, true));
        assert!(!synthetic_4m(4_000_000, false));
        assert!(within_budget(Duration::from_millis(3_000), true, 3_000));
        assert!(!within_budget(Duration::from_millis(3_001), true, 3_000));
        assert!(within_budget(Duration::from_millis(600), true, 600));
        assert!(!within_budget(Duration::from_millis(601), true, 600));
        assert!(within_budget(Duration::from_millis(60_000), false, 3_000));
    }

    #[test]
    fn memory_limits_accept_exactly_at_budget_and_reject_above() {
        let footprint = |records_bytes: usize, presorted_bytes: usize| IndexMemoryFootprint {
            record_count: 10_000,
            live_count: 10_000,
            records_bytes,
            arena_bytes: 0,
            folded_arena_bytes: 0,
            frn_lookup_bytes: 0,
            presorted_bytes,
            property_store_bytes: 0,
            path_cache_bytes: 0,
            scratch_bytes: 0,
        };
        let idle = footprint(1_100_000, 0);
        let warm = footprint(1_100_000, 40_000);
        assert!(memory_within_limits(&idle, &warm, 110.0));
        assert!(!memory_within_limits(
            &idle,
            &footprint(1_100_001, 40_000),
            110.0
        ));
        assert!(!memory_within_limits(
            &idle,
            &footprint(1_100_000, 40_001),
            110.0
        ));
    }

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
        let vol = VolumeIndex::from_complete_baseline('C', items);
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
    fn p95_is_the_first_latency_covering_at_least_95_percent_of_samples() {
        let mut samples = vec![Duration::from_millis(3); 100];
        samples[95..].fill(Duration::from_millis(23));
        assert_eq!(p95(&samples), Duration::from_millis(3));
        samples[94] = Duration::from_millis(23);
        assert_eq!(p95(&samples), Duration::from_millis(23));
        assert_eq!(p95(&samples[89..95]), Duration::from_millis(23));
    }

    #[test]
    fn benchmark_cache_round_trip_persists_complete_baseline() {
        let items = build_fixture_items(None, 200).expect("fixture");
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let engine = build_benchmark_engine(items, temp_dir.path());
        measure_cache_load(&engine, temp_dir.path())
            .expect("synthetic benchmark baseline must persist and reload");
        assert!(
            temp_dir
                .path()
                .join("cache-load")
                .join("vol_C.idx")
                .is_file()
        );
    }

    #[test]
    fn synthetic_fixture_builds_multi_level_directory_paths_without_flattening() {
        let items = build_fixture_items(None, 200).expect("fixture");
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let engine = build_benchmark_engine(items, temp_dir.path());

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

        let at_p95_budget = vec![QueryMeasurement {
            query: "cairn",
            matches: 100,
            p95: Duration::from_millis(10),
        }];
        assert!(validate_check_thresholds(&base_idle, &base_warm, &at_p95_budget).is_ok());
        let over_p95_budget = vec![QueryMeasurement {
            query: "cairn",
            matches: 100,
            p95: Duration::from_millis(11),
        }];
        assert!(validate_check_thresholds(&base_idle, &base_warm, &over_p95_budget).is_err());
    }

    #[test]
    fn validate_check_thresholds_splits_base_and_presorted_budgets() {
        let fast = vec![QueryMeasurement {
            query: "cairn",
            matches: 100,
            p95: Duration::from_millis(5),
        }];
        let idle_at_budget = IndexMemoryFootprint {
            record_count: 10_000,
            live_count: 10_000,
            records_bytes: 480_000,
            arena_bytes: 160_000,
            folded_arena_bytes: 160_000,
            frn_lookup_bytes: 442_000,
            presorted_bytes: 0,
            property_store_bytes: 0,
            path_cache_bytes: 8_000,
            scratch_bytes: 0,
        };
        let warm_at_budget = IndexMemoryFootprint {
            presorted_bytes: 40_000,
            ..idle_at_budget
        };
        assert!(validate_check_thresholds(&idle_at_budget, &warm_at_budget, &fast).is_ok());

        let warm_presorted_over = IndexMemoryFootprint {
            presorted_bytes: 40_001,
            ..idle_at_budget
        };
        let err =
            validate_check_thresholds(&idle_at_budget, &warm_presorted_over, &fast).unwrap_err();
        assert!(err.contains("presorted footprint"), "{err}");
        assert!(err.contains("exceeds 4.00 B/record"), "{err}");

        let warm_base_over = IndexMemoryFootprint {
            frn_lookup_bytes: 442_001,
            ..warm_at_budget
        };
        let err = validate_check_thresholds(&idle_at_budget, &warm_base_over, &fast).unwrap_err();
        assert!(err.contains("warm base footprint"), "{err}");
        assert!(err.contains("exceeds 125.00 B/record"), "{err}");
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Integration tests for `cairn-core` query execution across `QRY-10`, `IDX-12` properties,
//! folder sources, multi-key sorting, and `PropertySideTables`.

use cairn_core::engine::CancellationToken;
use cairn_core::model::{FLAG_DIRECTORY, FLAG_HIDDEN, FLAG_READONLY, FLAG_SYSTEM, FLAG_TOMBSTONE};
use cairn_core::property_store::{PropertyKind, PropertySideTables, RecordPropertyData, SourceId};
use cairn_core::query::{QueryDegradedReason, QueryPolicy, SourceView, execute_query};
use cairn_core::sort::{SortColumn, SortDirection, SortKey, SortSpec};
use cairn_core::syntax::{QueryDefaults, parse_query, parse_query_with};
use cairn_core::{DirectoryPathCache, FileRecord, NamePool, normalize_root};

struct FixtureBuilder {
    arena: NamePool,
    records: Vec<FileRecord>,
}

impl FixtureBuilder {
    fn new() -> Self {
        Self {
            arena: NamePool::default(),
            records: Vec::new(),
        }
    }

    fn push_entry(
        &mut self,
        name: &str,
        parent_idx: u32,
        flags: u16,
        size: u64,
        modified_ts: i64,
        created_ts: i64,
    ) -> u32 {
        let idx = self.records.len() as u32;
        let (name_offset, name_len, ext_offset) = self.arena.insert(name);
        self.records.push(FileRecord {
            frn: idx as u64 + 1,
            parent_idx,
            name_offset,
            name_len,
            ext_offset,
            volume_id: 2,
            flags,
            size,
            modified_ts,
            created_ts,
        });
        idx
    }

    fn push_dir(&mut self, name: &str, parent_idx: u32) -> u32 {
        self.push_entry(
            name,
            parent_idx,
            FLAG_DIRECTORY,
            0,
            1_700_000_000,
            1_600_000_000,
        )
    }

    fn push_file(
        &mut self,
        name: &str,
        parent_idx: u32,
        flags: u16,
        size: u64,
        modified_ts: i64,
        created_ts: i64,
    ) -> u32 {
        self.push_entry(name, parent_idx, flags, size, modified_ts, created_ts)
    }

    fn names_for(&self, indices: &[u32]) -> Vec<String> {
        indices
            .iter()
            .map(|&idx| {
                let rec = &self.records[idx as usize];
                self.arena
                    .get_name(rec.name_offset, rec.name_len)
                    .to_string()
            })
            .collect()
    }
}

fn run_query(fx: &FixtureBuilder, query: &str) -> Vec<String> {
    run_query_with_root(fx, query, "C:\\")
}

fn run_query_with_root(fx: &FixtureBuilder, query: &str, root_prefix: &str) -> Vec<String> {
    let cache = DirectoryPathCache::new();
    let props = PropertySideTables::disabled();
    let root = normalize_root(root_prefix);
    let view = SourceView {
        source_id: SourceId(0),
        root_prefix: &root,
        records: &fx.records,
        arena: &fx.arena,
        path_cache: &cache,
        generation: 0,
    };
    let cancel = CancellationToken::new();
    let expr = parse_query(query);
    let result = execute_query(&view, &props, &expr, &QueryPolicy::default(), &cancel);
    fx.names_for(&result.rows)
}

fn run_query_with(fx: &FixtureBuilder, query: &str, policy: QueryPolicy<'_>) -> Vec<String> {
    let cache = DirectoryPathCache::new();
    let props = PropertySideTables::disabled();
    let root = normalize_root("C:\\");
    let view = SourceView {
        source_id: SourceId(0),
        root_prefix: &root,
        records: &fx.records,
        arena: &fx.arena,
        path_cache: &cache,
        generation: 0,
    };
    let cancel = CancellationToken::new();
    let expr = parse_query(query);
    let result = execute_query(&view, &props, &expr, &policy, &cancel);
    fx.names_for(&result.rows)
}

#[test]
fn path_matching_preserves_directory_filename_boundary_case_and_unicode_semantics() {
    let mut fx = FixtureBuilder::new();
    let cairn_dir = fx.push_dir("Cairn", FileRecord::ROOT_PARENT);
    fx.push_file("main.rs", cairn_dir, 0, 100, 10, 10);
    let other_dir = fx.push_dir("Other", FileRecord::ROOT_PARENT);
    fx.push_file("cairn.txt", other_dir, 0, 100, 10, 10);
    let ecole_dir = fx.push_dir("École", FileRecord::ROOT_PARENT);
    fx.push_file("notes.txt", ecole_dir, 0, 100, 10, 10);
    let long_dir_name = "L".repeat(130);
    let long_dir = fx.push_dir(&long_dir_name, FileRecord::ROOT_PARENT);
    fx.push_file("boundary.txt", long_dir, 0, 100, 10, 10);

    assert_eq!(
        run_query(&fx, "path:cairn"),
        vec!["Cairn", "cairn.txt", "main.rs"]
    );
    assert_eq!(run_query(&fx, "case:path:Cairn"), vec!["Cairn", "main.rs"]);
    assert_eq!(run_query(&fx, "path:Cairn\\main"), vec!["main.rs"]);
    assert_eq!(
        run_query(&fx, "path:Cairn\\main.rs ext:rs"),
        vec!["main.rs"]
    );
    assert_eq!(run_query(&fx, "path:École"), vec!["notes.txt", "École"]);
    assert_eq!(run_query(&fx, "path:école"), vec!["notes.txt", "École"]);
    let long_query = format!("path:{long_dir_name}\\boundary");
    assert_eq!(run_query(&fx, &long_query), vec!["boundary.txt"]);
}

#[test]
fn absolute_path_queries_preserve_prefix_scope_semantics() {
    let mut fx = FixtureBuilder::new();
    let cairn = fx.push_dir("Cairn", FileRecord::ROOT_PARENT);
    fx.push_file("a.txt", cairn, 0, 100, 10, 10);
    let old = fx.push_dir("Cairn-old", FileRecord::ROOT_PARENT);
    fx.push_file("b.txt", old, 0, 100, 10, 10);

    assert_eq!(
        run_query(&fx, "path:C:\\Cairn"),
        vec!["a.txt", "b.txt", "Cairn", "Cairn-old"]
    );
    assert!(run_query(&fx, "path:C:\\Cairn\\").is_empty());
    assert_eq!(run_query(&fx, "path:C:\\Cairn\\a"), vec!["a.txt"]);
    assert_eq!(
        run_query(&fx, "path:C:\\Cairn-old"),
        vec!["b.txt", "Cairn-old"]
    );
    assert_eq!(run_query(&fx, "path:c:\\cairn\\a"), vec!["a.txt"]);
    assert!(run_query(&fx, "case:path:C:\\CAIRN\\a").is_empty());
}

#[test]
fn absolute_path_queries_require_compatible_roots_and_colon_fragments() {
    let mut fx = FixtureBuilder::new();
    let users = fx.push_dir("Users", FileRecord::ROOT_PARENT);
    fx.push_file("a.txt", users, 0, 100, 10, 10);

    assert_eq!(
        run_query_with_root(&fx, "path:C:\\Users", r"\\?\C:\"),
        vec!["a.txt", "Users"]
    );

    let mut colon = FixtureBuilder::new();
    let colon_dir = colon.push_dir("a:b", FileRecord::ROOT_PARENT);
    colon.push_file("c.txt", colon_dir, 0, 100, 10, 10);
    assert_eq!(
        run_query_with_root(&colon, "path:a:b\\c", "C:\\"),
        vec!["c.txt"]
    );

    let mut direct = FixtureBuilder::new();
    direct.push_file("a.txt", FileRecord::ROOT_PARENT, 0, 100, 10, 10);
    assert_eq!(
        run_query_with_root(&direct, "path:D:\\Projects\\a", r"D:\Projects"),
        vec!["a.txt"]
    );
}

#[test]
fn relative_path_queries_do_not_match_empty_name_directory_boundaries() {
    let mut fx = FixtureBuilder::new();
    let foo = fx.push_dir("foo", FileRecord::ROOT_PARENT);
    fx.push_dir("", foo);

    assert!(run_query(&fx, r"path:foo\\").is_empty());
}

#[test]
fn presorted_order_serves_large_match_sets_and_falls_back_when_incomplete() {
    let mut fx = FixtureBuilder::new();
    fx.push_file("charlie.txt", FileRecord::ROOT_PARENT, 0, 100, 10, 10);
    fx.push_file("alpha.txt", FileRecord::ROOT_PARENT, 0, 100, 10, 10);
    fx.push_file("bravo.txt", FileRecord::ROOT_PARENT, 0, 100, 10, 10);

    let run = |order: Option<(SortColumn, &[u32])>, direction: SortDirection| {
        run_query_with(
            &fx,
            "ext:txt",
            QueryPolicy {
                sort: SortSpec::single(SortColumn::Name, direction),
                content_hit: None,
                skip_sort: false,
                presorted_order: order,
            },
        )
    };

    let ascending = [1u32, 2, 0];
    assert_eq!(
        run(
            Some((SortColumn::Name, &ascending)),
            SortDirection::Ascending
        ),
        vec!["alpha.txt", "bravo.txt", "charlie.txt"]
    );
    assert_eq!(
        run(
            Some((SortColumn::Name, &[1u32, 2])),
            SortDirection::Ascending
        ),
        vec!["alpha.txt", "bravo.txt", "charlie.txt"]
    );
    assert_eq!(
        run(
            Some((SortColumn::Name, &ascending)),
            SortDirection::Descending
        ),
        vec!["charlie.txt", "bravo.txt", "alpha.txt"]
    );
}

#[test]
fn presorted_order_requires_matching_column_and_unique_indices() {
    let mut fx = FixtureBuilder::new();
    fx.push_file("charlie.txt", FileRecord::ROOT_PARENT, 0, 20, 10, 10);
    fx.push_file("alpha.txt", FileRecord::ROOT_PARENT, 0, 30, 10, 10);
    fx.push_file("bravo.txt", FileRecord::ROOT_PARENT, 0, 10, 10, 10);

    let run = |query: &str, order: Option<(SortColumn, &[u32])>| {
        run_query_with(
            &fx,
            query,
            QueryPolicy {
                sort: SortSpec::single(SortColumn::Name, SortDirection::Ascending),
                content_hit: None,
                skip_sort: false,
                presorted_order: order,
            },
        )
    };

    let descending_indices = [2u32, 0, 1];
    assert_eq!(
        run("ext:txt", Some((SortColumn::Size, &descending_indices))),
        vec!["alpha.txt", "bravo.txt", "charlie.txt"]
    );
    assert_eq!(
        run("ext:txt", Some((SortColumn::Name, &[1u32, 1, 0]))),
        vec!["alpha.txt", "bravo.txt", "charlie.txt"]
    );
    assert_eq!(
        run(
            "ext:txt sort:size-desc",
            Some((SortColumn::Name, &descending_indices))
        ),
        vec!["alpha.txt", "charlie.txt", "bravo.txt"]
    );
}

#[test]
fn property_side_tables_zero_bytes_when_disabled_and_tracks_sparse_updates() {
    let mut store = PropertySideTables::disabled();
    assert!(!store.is_enabled());
    assert_eq!(store.allocated_bytes(), 0);

    let sample = RecordPropertyData {
        length_ms: Some(185_000),
        author: Some("Alice".to_string()),
        tags: Some("rust;search".to_string()),
        dimensions: Some((1920, 1080)),
        framerate_mfps: Some(59_940),
    };
    assert!(!store.upsert(SourceId(1), 10, &sample, 0));
    assert_eq!(store.allocated_bytes(), 0);
    assert!(store.get(SourceId(1), 10, 0).is_none());

    store.set_enabled(true);
    assert!(store.upsert(SourceId(1), 10, &sample, 0));
    assert!(store.upsert(
        SourceId(2),
        99,
        &RecordPropertyData {
            author: Some("Bob".to_string()),
            ..Default::default()
        },
        0
    ));
    assert!(store.allocated_bytes() > 0);
    assert_eq!(store.record_count(), 2);

    let view = store.get(SourceId(1), 10, 0).expect("present");
    assert_eq!(view.length_ms, Some(185_000));
    assert_eq!(view.author, Some("Alice"));
    assert_eq!(view.tags, Some("rust;search"));
    assert_eq!(view.dimensions, Some((1920, 1080)));
    assert_eq!(view.framerate_mfps, Some(59_940));

    store.clear_source(SourceId(1));
    assert!(store.get(SourceId(1), 10, 0).is_none());
    assert_eq!(
        store.get(SourceId(2), 99, 0).and_then(|v| v.author),
        Some("Bob")
    );

    store.set_enabled(false);
    assert_eq!(store.allocated_bytes(), 0);
    assert_eq!(store.record_count(), 0);
}

#[test]
fn query_supports_pinyin_diacritics_punctuation_and_whitespace_modifiers() {
    let mut fx = FixtureBuilder::new();
    fx.push_file("测试报告.md", FileRecord::ROOT_PARENT, 0, 100, 10, 10);
    fx.push_file("設計文檔.docx", FileRecord::ROOT_PARENT, 0, 100, 10, 10);
    fx.push_file("测试2026报告.txt", FileRecord::ROOT_PARENT, 0, 100, 10, 10);
    fx.push_file("绿茶.txt", FileRecord::ROOT_PARENT, 0, 100, 10, 10);
    fx.push_file("音乐.mp3", FileRecord::ROOT_PARENT, 0, 100, 10, 10);
    fx.push_file("快乐.txt", FileRecord::ROOT_PARENT, 0, 100, 10, 10);
    fx.push_file("文档报告.txt", FileRecord::ROOT_PARENT, 0, 100, 10, 10);
    fx.push_file("cafe-foo_bar.txt", FileRecord::ROOT_PARENT, 0, 100, 10, 10);
    fx.push_file("hello world.txt", FileRecord::ROOT_PARENT, 0, 100, 10, 10);
    fx.push_file("Résumé.pdf", FileRecord::ROOT_PARENT, 0, 100, 10, 10);
    fx.push_file("Resume.pdf", FileRecord::ROOT_PARENT, 0, 100, 10, 10);

    let cache = DirectoryPathCache::new();
    let props = PropertySideTables::disabled();
    let root = normalize_root("C:\\");
    let idx = SourceView {
        source_id: SourceId(0),
        root_prefix: &root,
        records: &fx.records,
        arena: &fx.arena,
        path_cache: &cache,
        generation: 0,
    };
    let cancel = CancellationToken::new();
    let policy = QueryPolicy::default();

    let run = |q: &str, defaults: &QueryDefaults| {
        let expr = parse_query_with(q, defaults);
        let res = execute_query(&idx, &props, &expr, &policy, &cancel);
        fx.names_for(&res.rows)
    };

    assert_eq!(
        run("py:csbg", &QueryDefaults::default()),
        vec!["测试报告.md"]
    );
    assert_eq!(
        run("pinyin:sheji", &QueryDefaults::default()),
        vec!["設計文檔.docx"]
    );
    assert_eq!(
        run("py:cs2026", &QueryDefaults::default()),
        vec!["测试2026报告.txt"]
    );
    assert_eq!(run("py:lvcha", &QueryDefaults::default()), vec!["绿茶.txt"]);
    assert_eq!(run("py:lucha", &QueryDefaults::default()), vec!["绿茶.txt"]);
    assert_eq!(
        run("py:yinyue", &QueryDefaults::default()),
        vec!["音乐.mp3"]
    );
    assert_eq!(
        run("py:kuaile", &QueryDefaults::default()),
        vec!["快乐.txt"]
    );
    assert!(run("py:wenb", &QueryDefaults::default()).is_empty());
    assert_eq!(
        run("^:pinyin:csbg", &QueryDefaults::default()),
        vec!["测试报告.md"]
    );
    assert!(
        run("^:pinyin:bg", &QueryDefaults::default()).is_empty(),
        "pinyin match must honor the start anchor"
    );
    assert!(
        run("$:pinyin:bg", &QueryDefaults::default()).is_empty(),
        "pinyin match must honor the end anchor"
    );
    assert_eq!(
        run("$:pinyin:bg.md", &QueryDefaults::default()),
        vec!["测试报告.md"]
    );

    assert_eq!(
        run("nopunc:cafefoobar", &QueryDefaults::default()),
        vec!["cafe-foo_bar.txt"]
    );
    assert_eq!(
        run("nows:helloworld", &QueryDefaults::default()),
        vec!["hello world.txt"]
    );
    assert_eq!(
        run("no-diac:resume", &QueryDefaults::default()),
        vec!["Resume.pdf", "Résumé.pdf"]
    );
    let ignore_diac_defaults = QueryDefaults {
        ignore_diacritics: true,
        ..Default::default()
    };
    assert_eq!(
        run("diac:Resume", &ignore_diac_defaults),
        vec!["Resume.pdf"]
    );
}

#[test]
fn query_evaluates_len_attrib_depth_children_and_duplicates() {
    let mut fx = FixtureBuilder::new();
    let src_dir = fx.push_dir("src", FileRecord::ROOT_PARENT);
    let empty_dir = fx.push_dir("empty_dir", FileRecord::ROOT_PARENT);
    let _hidden_sys = fx.push_file(
        "sys.bin",
        FileRecord::ROOT_PARENT,
        FLAG_READONLY | FLAG_HIDDEN | FLAG_SYSTEM,
        512,
        10,
        10,
    );
    let _main_rs = fx.push_file("main.rs", src_dir, FLAG_READONLY, 256, 20, 20);
    let _lib_rs = fx.push_file("shared.txt", src_dir, 0, 512, 30, 30);
    let _dup_name = fx.push_file("shared.txt", FileRecord::ROOT_PARENT, 0, 128, 40, 40);
    let _dup_part = fx.push_file("shared.md", FileRecord::ROOT_PARENT, 0, 999, 50, 50);
    let _cjk_name = fx.push_file("四字中文.txt", FileRecord::ROOT_PARENT, 0, 42, 60, 60);

    let cache = DirectoryPathCache::new();
    let props = PropertySideTables::disabled();
    let folder_root = normalize_root(r"D:\Projects\Cairn");
    let idx = SourceView {
        source_id: SourceId(1),
        root_prefix: &folder_root,
        records: &fx.records,
        arena: &fx.arena,
        path_cache: &cache,
        generation: 0,
    };
    let cancel = CancellationToken::new();
    let policy = QueryPolicy::default();

    let run = |q: &str| {
        let expr = parse_query(q);
        let res = execute_query(&idx, &props, &expr, &policy, &cancel);
        fx.names_for(&res.rows)
    };

    assert_eq!(run("depth:4"), vec!["main.rs", "shared.txt"]);
    assert_eq!(
        run(r"parent:D:\Projects\Cairn\src"),
        vec!["main.rs", "shared.txt"]
    );
    assert_eq!(run("len:8"), vec!["四字中文.txt"]);
    assert_eq!(run("len:7"), vec!["main.rs", "sys.bin"]);
    assert_eq!(run("attrib:rhs"), vec!["sys.bin"]);
    assert_eq!(run("attrib:r-h"), vec!["main.rs"]);

    assert_eq!(run("child:*.rs"), vec!["src"]);
    assert_eq!(run("childfilecount:2"), vec!["src"]);
    assert_eq!(run("childfoldercount:0"), vec!["empty_dir", "src"]);
    assert_eq!(run("empty:"), vec!["empty_dir"]);

    assert_eq!(run("dupe:"), vec!["shared.txt", "shared.txt"]);
    assert_eq!(run("sizedupe:"), vec!["shared.txt", "sys.bin"]);
    assert_eq!(
        run("namepartdupe:"),
        vec!["shared.md", "shared.txt", "shared.txt"]
    );
    let unique = run("unique:");
    assert!(!unique.iter().any(|name| name == "shared.txt"));
    assert!(unique.iter().any(|name| name == "main.rs"));
    let _ = empty_dir;
}

#[test]
fn property_queries_work_when_enabled_and_report_explicit_degradation_when_disabled() {
    let mut fx = FixtureBuilder::new();
    let clip_hd = fx.push_file("clip_hd.mp4", FileRecord::ROOT_PARENT, 0, 1000, 10, 10);
    let clip_4k = fx.push_file("clip_4k.mp4", FileRecord::ROOT_PARENT, 0, 5000, 20, 20);
    let song = fx.push_file("track.flac", FileRecord::ROOT_PARENT, 0, 3000, 30, 30);
    let plain = fx.push_file("notes.txt", FileRecord::ROOT_PARENT, 0, 100, 40, 40);

    let mut props = PropertySideTables::new(true);
    props.upsert(
        SourceId(3),
        fx.records[clip_hd as usize].frn,
        &RecordPropertyData {
            length_ms: Some(45_000),
            author: Some("Alice Studio".to_string()),
            tags: Some("demo;hd".to_string()),
            dimensions: Some((1280, 720)),
            framerate_mfps: Some(30_000),
        },
        10,
    );
    props.upsert(
        SourceId(3),
        fx.records[clip_4k as usize].frn,
        &RecordPropertyData {
            length_ms: Some(180_000),
            author: Some("Alice Studio".to_string()),
            tags: Some("demo;4k;hdr".to_string()),
            dimensions: Some((3840, 2160)),
            framerate_mfps: Some(60_000),
        },
        20,
    );
    props.upsert(
        SourceId(3),
        fx.records[song as usize].frn,
        &RecordPropertyData {
            length_ms: Some(210_000),
            author: Some("Clara".to_string()),
            tags: Some("ost;flac".to_string()),
            ..Default::default()
        },
        30,
    );
    let _ = plain;

    let cache = DirectoryPathCache::new();
    let cancel = CancellationToken::new();
    let drive_d = normalize_root("D:\\");
    let view = SourceView {
        source_id: SourceId(3),
        root_prefix: &drive_d,
        records: &fx.records,
        arena: &fx.arena,
        path_cache: &cache,
        generation: 0,
    };

    let run_enabled = |q: &str, sort: SortSpec| {
        let expr = parse_query(q);
        let res = execute_query(
            &view,
            &props,
            &expr,
            &QueryPolicy {
                sort,
                content_hit: None,
                skip_sort: false,
                presorted_order: None,
            },
            &cancel,
        );
        assert!(res.degraded.is_none());
        fx.names_for(&res.rows)
    };

    assert_eq!(
        run_enabled(
            "length:>2m",
            SortSpec::single(SortColumn::Length, SortDirection::Descending)
        ),
        vec!["track.flac", "clip_4k.mp4"]
    );
    assert_eq!(
        run_enabled("author:alice", SortSpec::default()),
        vec!["clip_4k.mp4", "clip_hd.mp4"]
    );
    assert_eq!(
        run_enabled("tags:hdr", SortSpec::default()),
        vec!["clip_4k.mp4"]
    );
    assert_eq!(
        run_enabled("dimensions:>=1920x1080", SortSpec::default()),
        vec!["clip_4k.mp4"]
    );
    assert_eq!(
        run_enabled("framerate:>30", SortSpec::default()),
        vec!["clip_4k.mp4"]
    );

    let all_by_len = run_enabled(
        "",
        SortSpec::single(SortColumn::Length, SortDirection::Descending),
    );
    assert_eq!(all_by_len.last().map(String::as_str), Some("notes.txt"));

    let disabled_props = PropertySideTables::disabled();
    let expr = parse_query("length:>1m tags:hdr");
    let degraded = execute_query(
        &view,
        &disabled_props,
        &expr,
        &QueryPolicy::default(),
        &cancel,
    );
    assert!(degraded.rows.is_empty());
    assert_eq!(
        degraded.degraded,
        Some(QueryDegradedReason::PropertyIndexDisabled {
            requested: vec![PropertyKind::Length, PropertyKind::Tags],
        })
    );
}

#[test]
fn multi_key_sort_and_hidden_system_opt_in_contract() {
    let mut fx = FixtureBuilder::new();
    fx.push_file("b.txt", FileRecord::ROOT_PARENT, 0, 200, 10, 300);
    fx.push_file("a.txt", FileRecord::ROOT_PARENT, 0, 200, 20, 100);
    fx.push_file("c.log", FileRecord::ROOT_PARENT, FLAG_HIDDEN, 50, 30, 200);
    fx.push_file(
        "gone.txt",
        FileRecord::ROOT_PARENT,
        FLAG_TOMBSTONE,
        10,
        40,
        400,
    );

    let cache = DirectoryPathCache::new();
    let props = PropertySideTables::disabled();
    let cancel = CancellationToken::new();
    let root = normalize_root("C:\\");

    let idx_with_tombstone = SourceView {
        source_id: SourceId(0),
        root_prefix: &root,
        records: &fx.records,
        arena: &fx.arena,
        path_cache: &cache,
        generation: 0,
    };
    let expr = parse_query("sort:size-desc,name-asc");
    let res = execute_query(
        &idx_with_tombstone,
        &props,
        &expr,
        &QueryPolicy::default(),
        &cancel,
    );
    assert_eq!(
        res.applied_sort,
        SortSpec {
            keys: vec![
                SortKey::new(SortColumn::Size, SortDirection::Descending),
                SortKey::new(SortColumn::Name, SortDirection::Ascending),
            ]
        }
    );
    assert_eq!(fx.names_for(&res.rows), vec!["a.txt", "b.txt", "c.log"]);

    let res_created = execute_query(
        &idx_with_tombstone,
        &props,
        &parse_query(""),
        &QueryPolicy {
            sort: SortSpec::single(SortColumn::DateCreated, SortDirection::Ascending),
            content_hit: None,
            skip_sort: false,
            presorted_order: None,
        },
        &cancel,
    );
    assert_eq!(
        fx.names_for(&res_created.rows),
        vec!["a.txt", "c.log", "b.txt"]
    );

    let res_unsorted = execute_query(
        &idx_with_tombstone,
        &props,
        &parse_query(""),
        &QueryPolicy {
            sort: SortSpec::single(SortColumn::Name, SortDirection::Ascending),
            content_hit: None,
            skip_sort: true,
            presorted_order: None,
        },
        &cancel,
    );
    assert_eq!(
        fx.names_for(&res_unsorted.rows),
        vec!["b.txt", "a.txt", "c.log"]
    );
    assert_eq!(
        res_unsorted.applied_sort,
        SortSpec::single(SortColumn::Name, SortDirection::Ascending)
    );

    let unfiltered = execute_query(
        &idx_with_tombstone,
        &props,
        &parse_query_with("", &QueryDefaults::default()),
        &QueryPolicy::default(),
        &cancel,
    );
    assert_eq!(
        fx.names_for(&unfiltered.rows),
        vec!["a.txt", "b.txt", "c.log"]
    );

    let hidden_filtered = execute_query(
        &idx_with_tombstone,
        &props,
        &parse_query_with(
            "",
            &QueryDefaults {
                exclude_hidden: true,
                ..Default::default()
            },
        ),
        &QueryPolicy::default(),
        &cancel,
    );
    assert_eq!(fx.names_for(&hidden_filtered.rows), vec!["a.txt", "b.txt"]);
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! End-to-end regressions for SPEC QRY-02 (operators), QRY-03 (modifiers) and QRY-04 (functions).
//!
//! Every case runs the real pipeline `parse_query` -> `execute_query` and asserts an exact hit
//! count, so a query that silently degrades to "the whole library" cannot pass.

use cairn_core::arena::NamePool;
use cairn_core::engine::CancellationToken;
use cairn_core::model::{FLAG_DIRECTORY, FileRecord};
use cairn_core::path_cache::DirectoryPathCache;
use cairn_core::property_store::{PropertySideTables, SourceId};
use cairn_core::query::{QueryPolicy, SourceView, execute_query};
use cairn_core::syntax::{QueryDefaults, parse_query_with};

const KB: u64 = 1024;
const MB: u64 = 1024 * KB;
const GB: u64 = 1024 * MB;

struct Item {
    name: &'static str,
    size: u64,
    modified: (i64, i64, i64),
    created: (i64, i64, i64),
    dir: bool,
}

const ITEMS: &[Item] = &[
    Item {
        name: "tiny.txt",
        size: 10,
        modified: (2025, 3, 1),
        created: (2025, 3, 1),
        dir: false,
    },
    Item {
        name: "notes.txt",
        size: KB,
        modified: (2026, 1, 15),
        created: (2024, 6, 1),
        dir: false,
    },
    Item {
        name: "guide.md",
        size: 500 * KB,
        modified: (2026, 8, 1),
        created: (2026, 8, 1),
        dir: false,
    },
    Item {
        name: "report.log",
        size: 2 * MB,
        modified: (2027, 2, 1),
        created: (2025, 1, 1),
        dir: false,
    },
    Item {
        name: "video.mkv",
        size: 5 * MB,
        modified: (2027, 5, 5),
        created: (2027, 5, 5),
        dir: false,
    },
    Item {
        name: "archive.iso",
        size: 2 * GB,
        modified: (2020, 1, 1),
        created: (2020, 1, 1),
        dir: false,
    },
    Item {
        name: "build.rs",
        size: 3 * MB,
        modified: (2026, 12, 31),
        created: (2027, 3, 1),
        dir: false,
    },
    Item {
        name: "架构图.md",
        size: MB,
        modified: (2026, 7, 2),
        created: (2026, 7, 2),
        dir: false,
    },
    Item {
        name: "apple.txt",
        size: 0,
        modified: (2027, 6, 1),
        created: (2027, 6, 1),
        dir: false,
    },
    Item {
        name: "apple banana.txt",
        size: 4 * MB,
        modified: (2026, 6, 1),
        created: (2026, 6, 1),
        dir: false,
    },
    Item {
        name: "banana.md",
        size: 600 * KB,
        modified: (2027, 1, 2),
        created: (2027, 1, 2),
        dir: false,
    },
    Item {
        name: "orange.rs",
        size: 0,
        modified: (2026, 5, 1),
        created: (2026, 5, 1),
        dir: false,
    },
    Item {
        name: "Docs",
        size: 0,
        modified: (2026, 7, 2),
        created: (2026, 7, 2),
        dir: true,
    },
];

const TOTAL: usize = ITEMS.len();

fn utc_day(y: i64, m: i64, d: i64) -> i64 {
    let era_year = if m <= 2 { y - 1 } else { y };
    let era = era_year.div_euclid(400);
    let yoe = era_year - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146097 + doe - 719468) * 86400
}

struct Fixture {
    pool: NamePool,
    records: Vec<FileRecord>,
    path_cache: DirectoryPathCache,
    cancel: CancellationToken,
}

impl Fixture {
    fn new() -> Self {
        let mut pool = NamePool::with_capacity(4096);
        let mut records = Vec::with_capacity(TOTAL);
        for (i, item) in ITEMS.iter().enumerate() {
            let (name_offset, name_len, ext_offset) = pool.insert(item.name);
            records.push(FileRecord {
                frn: 100 + i as u64,
                parent_idx: FileRecord::ROOT_PARENT,
                name_offset,
                name_len,
                ext_offset,
                volume_id: 0,
                flags: if item.dir { FLAG_DIRECTORY } else { 0 },
                size: item.size,
                modified_ts: utc_day(item.modified.0, item.modified.1, item.modified.2),
                created_ts: utc_day(item.created.0, item.created.1, item.created.2),
            });
        }
        Self {
            pool,
            records,
            path_cache: DirectoryPathCache::new(),
            cancel: CancellationToken::new(),
        }
    }

    fn names_for(&self, query: &str) -> Vec<&'static str> {
        self.names_for_with(query, &QueryDefaults::default())
    }

    fn names_for_with(&self, query: &str, defaults: &QueryDefaults) -> Vec<&'static str> {
        let expr = parse_query_with(query, defaults);
        let root = cairn_core::normalize_root("C:\\");
        let properties = PropertySideTables::disabled();
        let view = SourceView {
            source_id: SourceId::for_drive('C').expect("drive source id"),
            root_prefix: &root,
            records: &self.records,
            arena: &self.pool,
            path_cache: &self.path_cache,
            generation: 0,
        };
        let policy = QueryPolicy {
            skip_sort: true,
            ..Default::default()
        };
        execute_query(&view, &properties, &expr, &policy, &self.cancel)
            .rows
            .iter()
            .map(|idx| ITEMS[*idx as usize].name)
            .collect()
    }

    fn expect(&self, query: &str, expected: &[&'static str]) {
        let actual = self.names_for(query);
        assert_eq!(
            actual, expected,
            "query {query:?} matched {actual:?}, expected {expected:?}"
        );
    }

    fn expect_with(&self, query: &str, defaults: &QueryDefaults, expected: &[&'static str]) {
        let actual = self.names_for_with(query, defaults);
        assert_eq!(
            actual, expected,
            "query {query:?} with defaults {defaults:?} matched {actual:?}, expected {expected:?}"
        );
    }
}

#[test]
fn size_operators_are_lexed_and_executed() {
    let f = Fixture::new();

    f.expect(
        "size:>1mb",
        &[
            "report.log",
            "video.mkv",
            "archive.iso",
            "build.rs",
            "apple banana.txt",
        ],
    );
    f.expect(
        "size:>=1mb",
        &[
            "report.log",
            "video.mkv",
            "archive.iso",
            "build.rs",
            "架构图.md",
            "apple banana.txt",
        ],
    );
    f.expect("size:>10mb", &["archive.iso"]);
    f.expect(
        "size:<1mb",
        &[
            "tiny.txt",
            "notes.txt",
            "guide.md",
            "apple.txt",
            "banana.md",
            "orange.rs",
            "Docs",
        ],
    );
    f.expect(
        "size:<=1kb",
        &["tiny.txt", "notes.txt", "apple.txt", "orange.rs", "Docs"],
    );
    f.expect("size:=0", &["apple.txt", "orange.rs", "Docs"]);

    for query in [
        "size:>1mb",
        "size:>=1mb",
        "size:>10mb",
        "size:<1mb",
        "size:<=1kb",
        "size:=0",
    ] {
        assert!(
            f.names_for(query).len() < TOTAL,
            "{query} must not return the whole library ({TOTAL} records)"
        );
    }
}

#[test]
fn size_ranges_and_negation_operators() {
    let f = Fixture::new();

    f.expect(
        "size:1kb..1mb",
        &["notes.txt", "guide.md", "架构图.md", "banana.md"],
    );
    f.expect(
        "size:1mb-5mb",
        &[
            "report.log",
            "video.mkv",
            "build.rs",
            "架构图.md",
            "apple banana.txt",
        ],
    );
    f.expect(
        "size:!=1kb",
        &[
            "tiny.txt",
            "guide.md",
            "report.log",
            "video.mkv",
            "archive.iso",
            "build.rs",
            "架构图.md",
            "apple.txt",
            "apple banana.txt",
            "banana.md",
            "orange.rs",
            "Docs",
        ],
    );
}

#[test]
fn date_operators_are_lexed_and_executed() {
    let f = Fixture::new();

    f.expect(
        "dm:>2026",
        &["report.log", "video.mkv", "apple.txt", "banana.md"],
    );
    f.expect(
        "dc:>2026",
        &["video.mkv", "build.rs", "apple.txt", "banana.md"],
    );
    f.expect("dm:<2026", &["tiny.txt", "archive.iso"]);
    f.expect(
        "dm:2026",
        &[
            "notes.txt",
            "guide.md",
            "build.rs",
            "架构图.md",
            "apple banana.txt",
            "orange.rs",
            "Docs",
        ],
    );
    assert_eq!(f.names_for("dm:>=2026").len(), 11);
    assert_eq!(f.names_for("date-modified:>2026").len(), 4);
    assert_eq!(f.names_for("date-created:>2026").len(), 4);

    f.expect(
        "dm:2027-01-01..2027-06-30",
        &["report.log", "video.mkv", "apple.txt", "banana.md"],
    );
}

#[test]
fn ext_filter_supports_wildcards_and_lists() {
    let f = Fixture::new();

    f.expect(
        "ext:txt",
        &["tiny.txt", "notes.txt", "apple.txt", "apple banana.txt"],
    );
    f.expect(
        "ext:t*",
        &["tiny.txt", "notes.txt", "apple.txt", "apple banana.txt"],
    );
    f.expect(
        "ext:rs;md",
        &[
            "guide.md",
            "build.rs",
            "架构图.md",
            "banana.md",
            "orange.rs",
        ],
    );
    f.expect(
        "ext:?xt",
        &["tiny.txt", "notes.txt", "apple.txt", "apple banana.txt"],
    );
    f.expect(
        "ext:m*",
        &["guide.md", "video.mkv", "架构图.md", "banana.md"],
    );
    f.expect("ext:*.md", &["guide.md", "架构图.md", "banana.md"]);
    f.expect("ext:.md", &["guide.md", "架构图.md", "banana.md"]);
    assert_eq!(f.names_for("ext:*").len(), 12);
    assert_eq!(f.names_for("ext:md").len(), 3);
}

#[test]
fn operators_and_grouping_survive_the_full_chain() {
    let f = Fixture::new();

    f.expect("apple banana|orange", &["apple banana.txt"]);
    f.expect("apple <banana|orange>", &["apple banana.txt"]);
    f.expect("<apple|orange> ext:txt", &["apple.txt", "apple banana.txt"]);
    f.expect("!orange ext:rs", &["build.rs"]);
    f.expect("size:>1mb ext:md|ext:iso", &["archive.iso"]);
    f.expect("\"apple banana\"", &["apple banana.txt"]);
    f.expect(
        "ext:txt file:",
        &["tiny.txt", "notes.txt", "apple.txt", "apple banana.txt"],
    );
    f.expect("ext:txt folder:", &[]);
    f.expect("folder:", &["Docs"]);
    f.expect(
        "file:",
        &[
            "tiny.txt",
            "notes.txt",
            "guide.md",
            "report.log",
            "video.mkv",
            "archive.iso",
            "build.rs",
            "架构图.md",
            "apple.txt",
            "apple banana.txt",
            "banana.md",
            "orange.rs",
        ],
    );
}

#[test]
fn unconstrained_items_match_nothing_instead_of_everything() {
    let f = Fixture::new();

    for broken in ["size:", "size:notanumber", "ext:", "dm:", "dc:not-a-date"] {
        assert!(
            f.names_for(broken).is_empty(),
            "{broken} must match nothing, got {} of {TOTAL} records",
            f.names_for(broken).len()
        );
    }

    f.expect("apple size:", &[]);
    f.expect("size: ext:txt", &[]);
    f.expect("apple|size:", &["apple.txt", "apple banana.txt"]);
    f.expect("apple|", &["apple.txt", "apple banana.txt"]);

    assert_eq!(f.names_for("!size:").len(), TOTAL);

    assert_eq!(f.names_for("").len(), TOTAL);
    assert_eq!(f.names_for("   ").len(), TOTAL);

    assert_eq!(f.names_for("case:").len(), TOTAL);
}

#[test]
fn query_defaults_reach_every_word_of_the_query() {
    let f = Fixture::new();

    let case = QueryDefaults {
        case_sensitive: true,
        ..Default::default()
    };
    f.expect_with("report LOG", &case, &[]);
    f.expect_with("report log", &case, &["report.log"]);
    f.expect("report LOG", &["report.log"]);

    f.expect_with("report no-case:LOG", &case, &["report.log"]);
    f.expect("report case:LOG", &[]);

    let ww = QueryDefaults {
        whole_words: true,
        ..Default::default()
    };
    f.expect_with("txt note", &ww, &[]);
    f.expect_with("txt notes", &ww, &["notes.txt"]);
    f.expect("txt note", &["notes.txt"]);

    let regex = QueryDefaults {
        is_regex: true,
        ..Default::default()
    };
    f.expect_with("rep.rt|archi.e", &regex, &["report.log", "archive.iso"]);
    f.expect("rep.rt|archi.e", &[]);
}

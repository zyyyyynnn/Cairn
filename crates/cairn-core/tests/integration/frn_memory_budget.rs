// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use cairn_core::frn_index::{FrnLookup, IndexMemoryFootprint};

#[test]
fn single_link_files_stay_inline_and_promote_only_multi_hardlinks() {
    let mut lookup = FrnLookup::with_capacity(10_000);
    for i in 0..10_000u32 {
        lookup.push(100 + u64::from(i), i);
    }
    assert_eq!(lookup.len(), 10_000);
    assert_eq!(lookup.multi_link_count(), 0);
    assert_eq!(lookup.get(142), Some(&[42][..]));
    assert_eq!(lookup.first(142), Some(42));
    assert_eq!(lookup.get(999_999), None);

    lookup.push(142, 10_000);
    assert_eq!(lookup.multi_link_count(), 1);
    assert_eq!(lookup.get(142), Some(&[42, 10_000][..]));
    assert_eq!(lookup.get(143), Some(&[43][..]));

    lookup.push(555_555, (1u32 << 31) + 7);
    assert_eq!(lookup.get(555_555), Some(&[(1u32 << 31) + 7][..]));
}

#[test]
fn compact_lookup_reuses_tombstones_and_rehashes_without_losing_entries() {
    let mut lookup = FrnLookup::with_capacity(4);
    for i in 0..4u32 {
        lookup.push(u64::from(i), i);
    }
    assert!(lookup.remove(2));
    assert!(!lookup.remove(2));
    lookup.push(2_000_000, 99);
    assert_eq!(lookup.get(2_000_000), Some(&[99][..]));
    assert_eq!(lookup.get(2), None);

    lookup.reserve(1_024);
    for i in 4u32..2_048 {
        lookup.push(u64::from(i), i);
    }
    for i in 0u32..2_048 {
        if i == 2 {
            assert_eq!(lookup.get(u64::from(i)), None);
        } else {
            assert_eq!(lookup.get(u64::from(i)), Some(&[i][..]));
        }
    }
}

#[test]
fn compact_lookup_stays_below_twenty_bytes_per_entry() {
    let count = 100_000u32;
    let mut lookup = FrnLookup::with_capacity(count as usize);
    for i in 0..count {
        lookup.push(u64::from(i), i);
    }
    assert_eq!(lookup.len(), count as usize);
    assert!(
        lookup.allocated_bytes() < count as usize * 20,
        "compact lookup used {} bytes",
        lookup.allocated_bytes()
    );
}

#[test]
fn the_footprint_arithmetic_keeps_its_components_independent() {
    let footprint = IndexMemoryFootprint {
        record_count: 10_000,
        live_count: 9_996,
        records_bytes: 480_000,
        arena_bytes: 100_000,
        folded_arena_bytes: 100_000,
        frn_lookup_bytes: 170_000,
        presorted_bytes: 40_000,
        property_store_bytes: 12_000,
        directory_sizes_bytes: 80_000,
        path_cache_bytes: 1_024,
        scratch_bytes: 8_192,
    };
    assert_eq!(footprint.total_bytes(), 911_216);
    assert_eq!(footprint.transient_bytes(), 80_000);
    assert!((footprint.bytes_per_record() - 91.1216).abs() < 1e-9);
    assert_eq!(IndexMemoryFootprint::default().bytes_per_record(), 0.0);
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use cairn_core::frn_index::FrnLookup;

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

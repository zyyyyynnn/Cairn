// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Compact FRN-to-record-index lookup and full-ledger index memory accounting.

const OVERFLOW_FLAG: u32 = 1 << 31;
const OVERFLOW_MASK: u32 = !OVERFLOW_FLAG;
const EMPTY: u8 = 0;
const FILLED: u8 = 1;
const TOMBSTONE: u8 = 2;

const MIN_SLOTS: usize = 16;
const LOAD_NUMERATOR: usize = 3;
const LOAD_DENOMINATOR: usize = 4;
const GROWTH_HEADROOM_NUMERATOR: usize = 5;
const GROWTH_HEADROOM_DENOMINATOR: usize = 4;
const TOMBSTONE_REHASH_DIVISOR: usize = 8;

/// Estimates the heap allocation of a `std::collections::HashMap<K, V>` backing table.
pub fn hashmap_table_bytes<K, V>(capacity: usize) -> usize {
    if capacity == 0 {
        return 0;
    }
    let buckets = (capacity * 8).div_ceil(7).next_power_of_two().max(4);
    buckets * (size_of::<(K, V)>() + 1)
}

/// Compact map from 64-bit NTFS FRNs to one or more `FileRecord` indices.
///
/// Single-link files store their `u32` record index inline. Only multi-hardlink FRNs or indices
/// reaching `2^31` spill into a compact overflow table. The primary table uses separate key,
/// value, and state arrays to avoid the bucket padding of a general-purpose hash map.
#[derive(Clone, Debug, Default)]
pub struct FrnLookup {
    keys: Vec<u64>,
    values: Vec<u32>,
    states: Vec<u8>,
    len: usize,
    tombstones: usize,
    overflow: Vec<Vec<u32>>,
    free_slots: Vec<u32>,
}

impl FrnLookup {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        if capacity == 0 {
            return Self::default();
        }
        let slots = Self::slots_for_load(capacity);
        Self {
            keys: vec![0; slots],
            values: vec![0; slots],
            states: vec![EMPTY; slots],
            len: 0,
            tombstones: 0,
            overflow: Vec::new(),
            free_slots: Vec::new(),
        }
    }

    pub fn reserve(&mut self, additional: usize) {
        if additional == 0 {
            return;
        }
        let required = self.len.saturating_add(additional);
        if Self::needs_grow(required, self.keys.len())
            || self.tombstones > self.keys.len() / TOMBSTONE_REHASH_DIVISOR
        {
            let slots = if self.len == 0 {
                Self::slots_for_load(required)
            } else {
                Self::growth_slots(required)
            };
            self.rehash(slots);
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn contains_key(&self, frn: u64) -> bool {
        self.find_slot(frn).is_some()
    }

    /// Appends `record_idx` under `frn`, promoting single-link entries to overflow storage only
    /// when a second link (or an index reaching `2^31`) arrives.
    pub fn push(&mut self, frn: u64, record_idx: u32) {
        self.ensure_capacity(self.len.saturating_add(1));
        let mut slot = self.bucket(frn);
        let mut first_tombstone = None;
        loop {
            match self.states[slot] {
                EMPTY => {
                    let target = first_tombstone.unwrap_or(slot);
                    self.insert_new(frn, record_idx, target);
                    return;
                }
                TOMBSTONE => {
                    if first_tombstone.is_none() {
                        first_tombstone = Some(slot);
                    }
                }
                FILLED if self.keys[slot] == frn => {
                    self.append_value(slot, record_idx);
                    return;
                }
                _ => {}
            }
            slot = (slot + 1) % self.keys.len();
        }
    }

    /// Returns all record indices currently mapped to `frn` without allocating.
    #[inline]
    pub fn get(&self, frn: u64) -> Option<&[u32]> {
        let slot = self.find_slot(frn)?;
        let value = self.values[slot];
        if value & OVERFLOW_FLAG == 0 {
            Some(std::slice::from_ref(&self.values[slot]))
        } else {
            let overflow_slot = (value & OVERFLOW_MASK) as usize;
            Some(self.overflow[overflow_slot].as_slice())
        }
    }

    /// Returns the first record index associated with `frn`, if any.
    #[inline]
    pub fn first(&self, frn: u64) -> Option<u32> {
        self.get(frn).and_then(|indices| indices.first().copied())
    }

    /// Removes `frn` and recycles its overflow slot if it used one.
    pub fn remove(&mut self, frn: u64) -> bool {
        let Some(slot) = self.find_slot(frn) else {
            return false;
        };
        let removed = self.values[slot];
        if removed & OVERFLOW_FLAG != 0 {
            let overflow_slot = (removed & OVERFLOW_MASK) as usize;
            self.overflow[overflow_slot].clear();
            self.overflow[overflow_slot].shrink_to_fit();
            self.free_slots.push(overflow_slot as u32);
        }
        self.keys[slot] = 0;
        self.values[slot] = 0;
        self.states[slot] = TOMBSTONE;
        self.len -= 1;
        self.tombstones += 1;
        if self.tombstones > self.keys.len() / TOMBSTONE_REHASH_DIVISOR {
            self.rehash(Self::slots_for_load(self.len));
        }
        true
    }

    pub fn clear(&mut self) {
        self.states.fill(EMPTY);
        self.len = 0;
        self.tombstones = 0;
        self.overflow.clear();
        self.free_slots.clear();
    }

    pub fn clear_and_shrink(&mut self) {
        *self = Self::default();
    }

    /// Number of FRNs backed by overflow storage (multi-hardlink entries).
    pub fn multi_link_count(&self) -> usize {
        let mut count = 0;
        for index in 0..self.states.len() {
            if self.states[index] == FILLED && self.values[index] & OVERFLOW_FLAG != 0 {
                count += 1;
            }
        }
        count
    }

    /// Estimated heap bytes held by the compact table and multi-hardlink overflow buffers.
    pub fn allocated_bytes(&self) -> usize {
        let table_bytes = self.keys.capacity() * size_of::<u64>()
            + self.values.capacity() * size_of::<u32>()
            + self.states.capacity();
        let overflow_table = self.overflow.capacity() * size_of::<Vec<u32>>();
        let overflow_items: usize = self
            .overflow
            .iter()
            .map(|v| v.capacity() * size_of::<u32>())
            .sum();
        let free_bytes = self.free_slots.capacity() * size_of::<u32>();
        table_bytes + overflow_table + overflow_items + free_bytes
    }

    fn slots_for_load(entries: usize) -> usize {
        entries
            .saturating_mul(LOAD_DENOMINATOR)
            .div_ceil(LOAD_NUMERATOR)
            .max(MIN_SLOTS)
            | 1
    }

    fn growth_slots(entries: usize) -> usize {
        let headroom = entries
            .saturating_mul(GROWTH_HEADROOM_NUMERATOR)
            .div_ceil(GROWTH_HEADROOM_DENOMINATOR);
        Self::slots_for_load(headroom)
    }

    fn needs_grow(entries: usize, slots: usize) -> bool {
        slots == 0
            || entries.saturating_mul(LOAD_DENOMINATOR) > slots.saturating_mul(LOAD_NUMERATOR)
    }

    fn ensure_capacity(&mut self, required: usize) {
        if Self::needs_grow(required, self.keys.len())
            || self.tombstones > self.keys.len() / TOMBSTONE_REHASH_DIVISOR
        {
            self.rehash(Self::growth_slots(required));
        }
    }

    fn bucket(&self, frn: u64) -> usize {
        let mut hash = frn;
        hash ^= hash >> 33;
        hash = hash.wrapping_mul(0xff51_afd7_ed55_8ccd);
        hash ^= hash >> 33;
        hash = hash.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        hash ^= hash >> 33;
        (hash as usize) % self.keys.len()
    }

    fn find_slot(&self, frn: u64) -> Option<usize> {
        if self.keys.is_empty() {
            return None;
        }
        let mut slot = self.bucket(frn);
        loop {
            match self.states[slot] {
                EMPTY => return None,
                FILLED if self.keys[slot] == frn => return Some(slot),
                _ => slot = (slot + 1) % self.keys.len(),
            }
        }
    }

    fn insert_new(&mut self, frn: u64, record_idx: u32, slot: usize) {
        if self.states[slot] == TOMBSTONE {
            self.tombstones -= 1;
        }
        let value = if record_idx < OVERFLOW_FLAG {
            record_idx
        } else {
            let overflow_slot =
                Self::alloc_overflow(&mut self.overflow, &mut self.free_slots, vec![record_idx]);
            OVERFLOW_FLAG | overflow_slot
        };
        self.keys[slot] = frn;
        self.values[slot] = value;
        self.states[slot] = FILLED;
        self.len += 1;
    }

    fn append_value(&mut self, slot: usize, record_idx: u32) {
        let existing = self.values[slot];
        if existing & OVERFLOW_FLAG == 0 {
            let overflow_slot = Self::alloc_overflow(
                &mut self.overflow,
                &mut self.free_slots,
                vec![existing, record_idx],
            );
            self.values[slot] = OVERFLOW_FLAG | overflow_slot;
        } else {
            let overflow_slot = (existing & OVERFLOW_MASK) as usize;
            self.overflow[overflow_slot].push(record_idx);
        }
    }

    fn rehash(&mut self, slots: usize) {
        let old_keys = std::mem::replace(&mut self.keys, vec![0; slots]);
        let old_values = std::mem::replace(&mut self.values, vec![0; slots]);
        let old_states = std::mem::replace(&mut self.states, vec![EMPTY; slots]);
        self.len = 0;
        self.tombstones = 0;
        for index in 0..old_states.len() {
            if old_states[index] != FILLED {
                continue;
            }
            let frn = old_keys[index];
            let value = old_values[index];
            let mut slot = self.bucket(frn);
            while self.states[slot] != EMPTY {
                slot = (slot + 1) % slots;
            }
            self.keys[slot] = frn;
            self.values[slot] = value;
            self.states[slot] = FILLED;
            self.len += 1;
        }
    }

    fn alloc_overflow(
        overflow: &mut Vec<Vec<u32>>,
        free_slots: &mut Vec<u32>,
        indices: Vec<u32>,
    ) -> u32 {
        if let Some(slot) = free_slots.pop() {
            overflow[slot as usize] = indices;
            slot
        } else {
            let slot = overflow.len() as u32;
            debug_assert!(
                slot < OVERFLOW_FLAG,
                "overflow slot index must fit within 31 bits"
            );
            overflow.push(indices);
            slot
        }
    }
}

/// Resident heap-allocation ledger of a volume or multi-volume index. Transient build
/// buffers (sort entries, per-request directory indexes) are excluded from [`Self::total_bytes`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexMemoryFootprint {
    pub record_count: usize,
    pub live_count: usize,
    pub records_bytes: usize,
    pub arena_bytes: usize,
    pub folded_arena_bytes: usize,
    pub frn_lookup_bytes: usize,
    pub presorted_bytes: usize,
    pub property_store_bytes: usize,
    pub directory_sizes_bytes: usize,
    pub path_cache_bytes: usize,
    pub scratch_bytes: usize,
}

impl IndexMemoryFootprint {
    /// Total resident heap bytes across all permanently retained index structures.
    pub fn total_bytes(&self) -> usize {
        self.records_bytes
            + self.arena_bytes
            + self.folded_arena_bytes
            + self.frn_lookup_bytes
            + self.presorted_bytes
            + self.property_store_bytes
            + self.path_cache_bytes
            + self.scratch_bytes
    }

    /// Transient on-demand allocations such as directory size buffers, reported separately from
    /// the resident footprint.
    pub fn transient_bytes(&self) -> usize {
        self.directory_sizes_bytes
    }

    /// Average tracked resident bytes per indexed record (returns `0.0` when empty).
    pub fn bytes_per_record(&self) -> f64 {
        if self.record_count == 0 {
            0.0
        } else {
            self.total_bytes() as f64 / self.record_count as f64
        }
    }

    /// Accumulates `other` into `self` for multi-volume rollups.
    pub fn accumulate(&mut self, other: &Self) {
        self.record_count += other.record_count;
        self.live_count += other.live_count;
        self.records_bytes += other.records_bytes;
        self.arena_bytes += other.arena_bytes;
        self.folded_arena_bytes += other.folded_arena_bytes;
        self.frn_lookup_bytes += other.frn_lookup_bytes;
        self.presorted_bytes += other.presorted_bytes;
        self.property_store_bytes += other.property_store_bytes;
        self.directory_sizes_bytes += other.directory_sizes_bytes;
        self.path_cache_bytes += other.path_cache_bytes;
        self.scratch_bytes += other.scratch_bytes;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_reserve_admits_the_requested_entries_without_regrowth() {
        let mut lookup = FrnLookup::new();
        lookup.reserve(10_000);
        let reserved_bytes = lookup.allocated_bytes();
        assert!(reserved_bytes > 0);
        for i in 0..10_000u64 {
            lookup.push(i, i as u32);
        }
        assert_eq!(lookup.len(), 10_000);
        assert_eq!(
            lookup.allocated_bytes(),
            reserved_bytes,
            "a bulk reservation must cover every pushed entry without regrowth"
        );
        for i in [0u64, 4_999, 9_999] {
            assert_eq!(lookup.get(i), Some(&[i as u32][..]));
        }
    }

    #[test]
    fn insertion_and_removal_match_a_standard_hash_map() {
        let mut lookup = FrnLookup::new();
        let mut model: std::collections::HashMap<u64, Vec<u32>> = std::collections::HashMap::new();
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        for step in 0..10_000u32 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let frn = state % 4_096;
            if state % 11 == 0 {
                let removed = lookup.remove(frn);
                assert_eq!(
                    removed,
                    model.remove(&frn).is_some(),
                    "remove({frn}) at {step}"
                );
            } else {
                lookup.push(frn, step);
                model.entry(frn).or_default().push(step);
            }
            let expected = model.get(&frn).map(Vec::as_slice);
            assert_eq!(lookup.get(frn), expected, "frn {frn} after step {step}");
        }
        assert_eq!(lookup.len(), model.len());
        assert_eq!(
            lookup.multi_link_count(),
            model.values().filter(|v| v.len() > 1).count()
        );
    }

    #[test]
    fn reserving_zero_keeps_the_table_unallocated() {
        let mut lookup = FrnLookup::new();
        lookup.reserve(0);
        assert_eq!(lookup.allocated_bytes(), 0);
        lookup.push(7, 7);
        assert_eq!(lookup.get(7), Some(&[7][..]));
    }

    #[test]
    fn sequential_pushes_grow_logarithmically_with_headroom() {
        let mut lookup = FrnLookup::new();
        let mut allocated = lookup.allocated_bytes();
        let mut growths = 0;
        for frn in 0..20_000u64 {
            lookup.push(frn, frn as u32);
            let current = lookup.allocated_bytes();
            if current != allocated {
                allocated = current;
                growths += 1;
            }
        }
        assert_eq!(lookup.len(), 20_000);
        assert!(growths <= 40, "growths = {growths}");
        assert!(
            lookup.allocated_bytes() <= lookup.len() * 24,
            "per-entry overhead stayed at {} bytes",
            lookup.allocated_bytes() / lookup.len()
        );
    }
}

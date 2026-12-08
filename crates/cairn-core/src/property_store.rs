// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Sparse optional side tables for high-frequency extended file properties.
//!
//! When property indexing is disabled, [`PropertySideTables`] holds zero heap allocations (`0 B`).
//! Enabled stores group records by source and keep common values in packed column arrays. String
//! values use a bounded direct-mapped reuse cache, and uncommon wide numeric values spill to a
//! per-source overflow map so the common layout stays compact without truncating the public model.

use crate::frn_index::hashmap_table_bytes;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

const HAS_LENGTH: u8 = 1 << 0;
const HAS_AUTHOR: u8 = 1 << 1;
const HAS_TAGS: u8 = 1 << 2;
const HAS_DIMENSIONS: u8 = 1 << 3;
const HAS_FRAMERATE: u8 = 1 << 4;

const PROPERTY_CHUNK_KEYS: usize = 1024;
const PROPERTY_STRING_CACHE_KEYS: usize = 1 << 16;
const PROPERTY_STRING_MAX_BYTES: usize = 4096;
const INITIAL_COMPACT_BYTES: usize = 64 * 1024 * 1024;
const MAX_STRING_ARENA_BYTES: usize = u32::MAX as usize - 1;

/// Extensions the extended-property pipeline can extract. Kept in one place so eligibility and
/// the worker parser cannot drift into queueing formats no parser handles.
pub const PROPERTY_INDEX_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "bmp", "webp", "wav", "avi", "flac", "mp3", "mp4", "m4a", "mov",
    "m4v", "3gp", "pdf", "docx", "xlsx", "pptx", "odt", "ods", "odp",
];

/// First numeric [`SourceId`] assigned to indexed folder sources; `0..=25` identify NTFS drives.
pub const FOLDER_SOURCE_ID_BASE: u32 = 1_000;

/// Stable numeric identifier for an indexed source (an NTFS volume or indexed folder source).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct SourceId(pub u32);

impl SourceId {
    /// Returns the deterministic identifier for an ASCII NTFS drive letter (`A` -> `0`, `C` -> `2`).
    pub const fn for_drive(drive_letter: char) -> Option<Self> {
        let upper = drive_letter.to_ascii_uppercase();
        if upper.is_ascii_alphabetic() {
            Some(Self((upper as u8 - b'A') as u32))
        } else {
            None
        }
    }

    /// Returns the NTFS drive letter if this identifier lies in the `0..=25` drive range.
    pub const fn drive_letter(self) -> Option<char> {
        if self.0 < 26 {
            Some((b'A' + self.0 as u8) as char)
        } else {
            None
        }
    }
}

/// Extended attribute categories covered by [`PropertySideTables`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PropertyKind {
    Length,
    Author,
    Tags,
    Dimensions,
    Framerate,
}

impl PropertyKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Length => "length",
            Self::Author => "author",
            Self::Tags => "tags",
            Self::Dimensions => "dimensions",
            Self::Framerate => "framerate",
        }
    }
}

/// Owned property payload produced by extractors before insertion into [`PropertySideTables`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordPropertyData {
    pub length_ms: Option<u64>,
    pub author: Option<String>,
    pub tags: Option<String>,
    pub dimensions: Option<(u32, u32)>,
    /// Framerate scaled by 1000 (`milli-fps`, e.g. 29.97 fps -> `29_970`).
    pub framerate_mfps: Option<u32>,
}

impl RecordPropertyData {
    pub fn is_empty(&self) -> bool {
        self.length_ms.is_none()
            && self.author.as_deref().is_none_or(str::is_empty)
            && self.tags.as_deref().is_none_or(str::is_empty)
            && self.dimensions.is_none()
            && self.framerate_mfps.is_none()
    }
}

/// Zero-copy borrowed property view returned by [`PropertySideTables::get`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecordPropertyView<'a> {
    pub length_ms: Option<u64>,
    pub author: Option<&'a str>,
    pub tags: Option<&'a str>,
    pub dimensions: Option<(u32, u32)>,
    pub framerate_mfps: Option<u32>,
}

impl<'a> RecordPropertyView<'a> {
    pub fn to_owned(self) -> RecordPropertyData {
        RecordPropertyData {
            length_ms: self.length_ms,
            author: self.author.map(str::to_owned),
            tags: self.tags.map(str::to_owned),
            dimensions: self.dimensions,
            framerate_mfps: self.framerate_mfps,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct PropertyOverflow {
    length_ms: Option<u64>,
    dimensions: Option<(u32, u32)>,
    framerate_mfps: Option<u32>,
}

impl PropertyOverflow {
    fn is_empty(&self) -> bool {
        self.length_ms.is_none() && self.dimensions.is_none() && self.framerate_mfps.is_none()
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct PropertyEntry {
    key: u64,
    length_ms: u32,
    dimensions: u32,
    framerate_mfps: u16,
    stamp: u32,
    author_ref: u32,
    tags_ref: u32,
    presence: u8,
}

#[derive(Clone, Debug, Default)]
struct PropertyChunk {
    keys: Vec<u64>,
    lengths: Vec<u32>,
    dimensions: Vec<u32>,
    framerates: Vec<u16>,
    stamps: Vec<u32>,
    author_refs: Vec<u32>,
    tags_refs: Vec<u32>,
    presence: Vec<u8>,
}

impl PropertyChunk {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            keys: Vec::with_capacity(capacity),
            lengths: Vec::with_capacity(capacity),
            dimensions: Vec::with_capacity(capacity),
            framerates: Vec::with_capacity(capacity),
            stamps: Vec::with_capacity(capacity),
            author_refs: Vec::with_capacity(capacity),
            tags_refs: Vec::with_capacity(capacity),
            presence: Vec::with_capacity(capacity),
        }
    }

    fn len(&self) -> usize {
        self.keys.len()
    }

    fn first_key(&self) -> Option<u64> {
        self.keys.first().copied()
    }

    fn last_key(&self) -> Option<u64> {
        self.keys.last().copied()
    }

    fn entry_at(&self, position: usize) -> PropertyEntry {
        PropertyEntry {
            key: self.keys[position],
            length_ms: self.lengths[position],
            dimensions: self.dimensions[position],
            framerate_mfps: self.framerates[position],
            stamp: self.stamps[position],
            author_ref: self.author_refs[position],
            tags_ref: self.tags_refs[position],
            presence: self.presence[position],
        }
    }

    fn replace(&mut self, position: usize, entry: PropertyEntry) {
        self.keys[position] = entry.key;
        self.lengths[position] = entry.length_ms;
        self.dimensions[position] = entry.dimensions;
        self.framerates[position] = entry.framerate_mfps;
        self.stamps[position] = entry.stamp;
        self.author_refs[position] = entry.author_ref;
        self.tags_refs[position] = entry.tags_ref;
        self.presence[position] = entry.presence;
    }

    fn reserve_slot(&mut self) {
        let needed = self.len() + 1;
        if self.keys.capacity() >= needed
            && self.lengths.capacity() >= needed
            && self.dimensions.capacity() >= needed
            && self.framerates.capacity() >= needed
            && self.stamps.capacity() >= needed
            && self.author_refs.capacity() >= needed
            && self.tags_refs.capacity() >= needed
            && self.presence.capacity() >= needed
        {
            return;
        }
        let grow_to = needed
            .saturating_mul(2)
            .min(PROPERTY_CHUNK_KEYS)
            .max(needed);
        let additional = grow_to.saturating_sub(self.len());
        self.keys.reserve_exact(additional);
        self.lengths.reserve_exact(additional);
        self.dimensions.reserve_exact(additional);
        self.framerates.reserve_exact(additional);
        self.stamps.reserve_exact(additional);
        self.author_refs.reserve_exact(additional);
        self.tags_refs.reserve_exact(additional);
        self.presence.reserve_exact(additional);
    }

    fn push(&mut self, entry: PropertyEntry) {
        self.reserve_slot();
        self.keys.push(entry.key);
        self.lengths.push(entry.length_ms);
        self.dimensions.push(entry.dimensions);
        self.framerates.push(entry.framerate_mfps);
        self.stamps.push(entry.stamp);
        self.author_refs.push(entry.author_ref);
        self.tags_refs.push(entry.tags_ref);
        self.presence.push(entry.presence);
    }

    fn insert(&mut self, position: usize, entry: PropertyEntry) {
        self.reserve_slot();
        self.keys.insert(position, entry.key);
        self.lengths.insert(position, entry.length_ms);
        self.dimensions.insert(position, entry.dimensions);
        self.framerates.insert(position, entry.framerate_mfps);
        self.stamps.insert(position, entry.stamp);
        self.author_refs.insert(position, entry.author_ref);
        self.tags_refs.insert(position, entry.tags_ref);
        self.presence.insert(position, entry.presence);
    }

    fn remove(&mut self, position: usize) {
        self.keys.remove(position);
        self.lengths.remove(position);
        self.dimensions.remove(position);
        self.framerates.remove(position);
        self.stamps.remove(position);
        self.author_refs.remove(position);
        self.tags_refs.remove(position);
        self.presence.remove(position);
    }

    fn split_off(&mut self, position: usize) -> Self {
        let mut right = Self {
            keys: self.keys.split_off(position),
            lengths: self.lengths.split_off(position),
            dimensions: self.dimensions.split_off(position),
            framerates: self.framerates.split_off(position),
            stamps: self.stamps.split_off(position),
            author_refs: self.author_refs.split_off(position),
            tags_refs: self.tags_refs.split_off(position),
            presence: self.presence.split_off(position),
        };
        self.shrink_to_fit();
        right.shrink_to_fit();
        right
    }

    fn shrink_to_fit(&mut self) {
        self.keys.shrink_to_fit();
        self.lengths.shrink_to_fit();
        self.dimensions.shrink_to_fit();
        self.framerates.shrink_to_fit();
        self.stamps.shrink_to_fit();
        self.author_refs.shrink_to_fit();
        self.tags_refs.shrink_to_fit();
        self.presence.shrink_to_fit();
    }

    fn rewrite_string_refs(&mut self, old_refs: &[u32], new_refs: &[u32]) {
        for position in 0..self.len() {
            if self.presence[position] & HAS_AUTHOR != 0 {
                self.author_refs[position] =
                    remap_string_ref(self.author_refs[position], old_refs, new_refs);
            }
            if self.presence[position] & HAS_TAGS != 0 {
                self.tags_refs[position] =
                    remap_string_ref(self.tags_refs[position], old_refs, new_refs);
            }
        }
    }

    fn allocated_bytes(&self) -> usize {
        self.keys.capacity() * size_of::<u64>()
            + self.lengths.capacity() * size_of::<u32>()
            + self.dimensions.capacity() * size_of::<u32>()
            + self.framerates.capacity() * size_of::<u16>()
            + self.stamps.capacity() * size_of::<u32>()
            + self.author_refs.capacity() * size_of::<u32>()
            + self.tags_refs.capacity() * size_of::<u32>()
            + self.presence.capacity()
    }
}

#[derive(Clone, Debug)]
struct SourcePropertyTable {
    chunks: Vec<PropertyChunk>,
    len: usize,
    overflow: HashMap<u64, PropertyOverflow>,
    generation: u64,
}

static NEXT_PROPERTY_TABLE_GENERATION: AtomicU64 = AtomicU64::new(1);

fn next_property_table_generation() -> u64 {
    NEXT_PROPERTY_TABLE_GENERATION.fetch_add(1, Ordering::Relaxed)
}

impl Default for SourcePropertyTable {
    fn default() -> Self {
        Self {
            chunks: Vec::new(),
            len: 0,
            overflow: HashMap::new(),
            generation: next_property_table_generation(),
        }
    }
}

impl SourcePropertyTable {
    fn with_capacity(additional: usize) -> Self {
        let chunk_count = additional.div_ceil(PROPERTY_CHUNK_KEYS);
        let mut table = Self::default();
        table.chunks.reserve(chunk_count);
        if additional > 0 {
            table.chunks.push(PropertyChunk::with_capacity(
                additional.min(PROPERTY_CHUNK_KEYS),
            ));
        }
        table
    }

    fn find(&self, key: u64) -> Option<(usize, usize)> {
        let chunk_index = self
            .chunks
            .partition_point(|chunk| chunk.first_key().is_some_and(|first| first <= key));
        if chunk_index == 0 {
            return None;
        }
        let chunk = &self.chunks[chunk_index - 1];
        let position = chunk.keys.binary_search(&key).ok()?;
        Some((chunk_index - 1, position))
    }

    fn find_forward(
        &self,
        chunk_index: usize,
        position: usize,
        key: u64,
    ) -> Option<(usize, usize)> {
        for offset in 0..4 {
            let Some(chunk) = self.chunks.get(chunk_index + offset) else {
                break;
            };
            if chunk.first_key().is_some_and(|first| key < first) {
                break;
            }
            if chunk.last_key().is_some_and(|last| key <= last) {
                if offset == 0 && chunk.keys.get(position + 1) == Some(&key) {
                    return Some((chunk_index, position + 1));
                }
                return chunk
                    .keys
                    .binary_search(&key)
                    .ok()
                    .map(|position| (chunk_index + offset, position));
            }
        }
        None
    }

    fn lower_bound(&self, key: u64) -> (usize, usize) {
        let chunk_index = self
            .chunks
            .partition_point(|chunk| chunk.first_key().is_some_and(|first| first <= key));
        if chunk_index == 0 {
            return (0, 0);
        }
        let chunk = &self.chunks[chunk_index - 1];
        (
            chunk_index - 1,
            chunk.keys.partition_point(|candidate| *candidate < key),
        )
    }

    fn append(&mut self, entry: PropertyEntry) {
        if self
            .chunks
            .last()
            .is_none_or(|chunk| chunk.len() == PROPERTY_CHUNK_KEYS)
        {
            self.chunks
                .push(PropertyChunk::with_capacity(PROPERTY_CHUNK_KEYS));
        }
        self.chunks.last_mut().expect("chunk").push(entry);
        self.len += 1;
    }

    fn split_chunk(&mut self, chunk_index: usize) {
        let right = self.chunks[chunk_index].split_off(PROPERTY_CHUNK_KEYS / 2);
        self.chunks.insert(chunk_index + 1, right);
    }

    fn upsert(&mut self, entry: PropertyEntry, overflow: PropertyOverflow) {
        if let Some((chunk_index, position)) = self.find(entry.key) {
            self.chunks[chunk_index].replace(position, entry);
        } else if self
            .chunks
            .last()
            .is_some_and(|chunk| chunk.last_key().is_some_and(|last| last < entry.key))
        {
            self.append(entry);
        } else {
            let (chunk_index, position) = self.lower_bound(entry.key);
            if chunk_index == self.chunks.len() {
                self.append(entry);
            } else {
                if self.chunks[chunk_index].len() == PROPERTY_CHUNK_KEYS {
                    self.split_chunk(chunk_index);
                    let (chunk_index, position) = self.lower_bound(entry.key);
                    self.chunks[chunk_index].insert(position, entry);
                } else {
                    self.chunks[chunk_index].insert(position, entry);
                }
                self.len += 1;
            }
        }
        if overflow.is_empty() {
            self.overflow.remove(&entry.key);
            self.shrink_overflow_if_sparse();
        } else {
            self.overflow.insert(entry.key, overflow);
        }
        debug_assert_eq!(
            self.len,
            self.chunks.iter().map(PropertyChunk::len).sum::<usize>()
        );
        self.generation = next_property_table_generation();
    }

    fn remove(&mut self, key: u64) -> bool {
        let Some((chunk_index, position)) = self.find(key) else {
            return false;
        };
        self.chunks[chunk_index].remove(position);
        self.len -= 1;
        self.overflow.remove(&key);
        self.shrink_overflow_if_sparse();
        if self.chunks[chunk_index].len() == 0 {
            self.chunks.remove(chunk_index);
        }
        debug_assert_eq!(
            self.len,
            self.chunks.iter().map(PropertyChunk::len).sum::<usize>()
        );
        self.generation = next_property_table_generation();
        true
    }

    fn retain_keys(&mut self, present: &HashSet<u64>) -> bool {
        if self.entries().all(|entry| present.contains(&entry.key)) {
            return false;
        }
        let retained_count = self
            .entries()
            .filter(|entry| present.contains(&entry.key))
            .count();
        let mut retained = Self::with_capacity(retained_count);
        for chunk in &self.chunks {
            for position in 0..chunk.len() {
                let entry = chunk.entry_at(position);
                if present.contains(&entry.key) {
                    retained.append(entry);
                }
            }
        }
        for (&key, &overflow) in &self.overflow {
            if present.contains(&key) {
                retained.overflow.insert(key, overflow);
            }
        }
        *self = retained;
        true
    }

    fn shrink_overflow_if_sparse(&mut self) {
        let capacity = self.overflow.capacity();
        if capacity > 64 && self.overflow.len().saturating_mul(4) < capacity {
            self.overflow.shrink_to_fit();
        }
    }

    fn entries(&self) -> impl Iterator<Item = PropertyEntry> + '_ {
        self.chunks
            .iter()
            .flat_map(|chunk| (0..chunk.len()).map(move |position| chunk.entry_at(position)))
    }

    fn allocated_bytes(&self) -> usize {
        hashmap_table_bytes::<u64, PropertyOverflow>(self.overflow.capacity())
            + self.chunks.capacity() * size_of::<PropertyChunk>()
            + self
                .chunks
                .iter()
                .map(PropertyChunk::allocated_bytes)
                .sum::<usize>()
    }
}

fn stamp_u32(timestamp: i64) -> u32 {
    let ticks = timestamp as u64;
    let folded = ticks ^ (ticks >> 32);
    (folded ^ (folded >> 16)) as u32
}

fn string_arena_offset(len: usize) -> Option<u32> {
    (len <= MAX_STRING_ARENA_BYTES)
        .then(|| u32::try_from(len).ok())
        .flatten()
}

fn remap_string_ref(old_ref: u32, old_refs: &[u32], new_refs: &[u32]) -> u32 {
    old_refs
        .binary_search(&old_ref)
        .map(|position| new_refs[position])
        .unwrap_or(0)
}

fn string_hash(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

#[derive(Clone, Copy)]
struct PropertyLookupHint {
    instance_id: u64,
    source_id: u32,
    generation: u64,
    key: u64,
    chunk_index: usize,
    position: usize,
}

thread_local! {
    static PROPERTY_LOOKUP_HINT: RefCell<Option<PropertyLookupHint>> = const { RefCell::new(None) };
}

/// Sparse side-table storage for `length`, `author`, `tags`, `dimensions`, and `framerate`.
#[derive(Debug)]
pub struct PropertySideTables {
    instance_id: u64,
    enabled: bool,
    sources: HashMap<u32, SourcePropertyTable>,
    strings: Vec<u8>,
    string_cache: Vec<u32>,
    next_compact_bytes: usize,
    max_string_arena_bytes: usize,
}

static NEXT_PROPERTY_STORE_ID: AtomicU64 = AtomicU64::new(1);

impl Clone for PropertySideTables {
    fn clone(&self) -> Self {
        Self {
            instance_id: NEXT_PROPERTY_STORE_ID.fetch_add(1, Ordering::Relaxed),
            enabled: self.enabled,
            sources: self.sources.clone(),
            strings: self.strings.clone(),
            string_cache: self.string_cache.clone(),
            next_compact_bytes: self.next_compact_bytes,
            max_string_arena_bytes: self.max_string_arena_bytes,
        }
    }
}

impl Default for PropertySideTables {
    fn default() -> Self {
        Self {
            instance_id: NEXT_PROPERTY_STORE_ID.fetch_add(1, Ordering::Relaxed),
            enabled: false,
            sources: HashMap::new(),
            strings: Vec::new(),
            string_cache: Vec::new(),
            next_compact_bytes: INITIAL_COMPACT_BYTES,
            max_string_arena_bytes: MAX_STRING_ARENA_BYTES,
        }
    }
}

impl PropertySideTables {
    /// Constructs a disabled store with strictly zero heap capacity.
    pub fn disabled() -> Self {
        Self::default()
    }

    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }

    #[inline]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Toggles property indexing. Disabling immediately drops and frees all backing storage.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.clear_and_shrink();
        }
    }

    pub fn clear_and_shrink(&mut self) {
        self.sources = HashMap::new();
        self.strings = Vec::new();
        self.string_cache = Vec::new();
        self.next_compact_bytes = INITIAL_COMPACT_BYTES;
    }

    pub fn record_count(&self) -> usize {
        self.sources.values().map(|source| source.len).sum()
    }

    /// Inserts or updates extracted properties for `(source, record_key)`.
    ///
    /// Returns `false` if property indexing is disabled (allocating nothing) or if `data` is empty.
    pub fn upsert(
        &mut self,
        source: SourceId,
        record_key: u64,
        data: &RecordPropertyData,
        modified_ts: i64,
    ) -> bool {
        if !self.enabled {
            return false;
        }
        if data.is_empty() {
            self.remove(source, record_key);
            return false;
        }
        let author = data.author.as_deref().and_then(truncate_property_str);
        let tags = data.tags.as_deref().and_then(truncate_property_str);
        let needed_bytes = author.map_or(0, |s| s.len() + 2) + tags.map_or(0, |s| s.len() + 2);
        if self.strings.len() > self.next_compact_bytes
            || self
                .strings
                .len()
                .checked_add(needed_bytes)
                .is_none_or(|end| end > self.max_string_arena_bytes)
        {
            self.compact_strings();
        }

        let mut entry = PropertyEntry {
            key: record_key,
            stamp: stamp_u32(modified_ts),
            ..PropertyEntry::default()
        };
        let mut overflow = PropertyOverflow::default();
        if let Some(length_ms) = data.length_ms {
            entry.presence |= HAS_LENGTH;
            if let Ok(common) = u32::try_from(length_ms) {
                entry.length_ms = common;
            } else {
                overflow.length_ms = Some(length_ms);
            }
        }
        if let Some(author) = author
            && let Some(offset) = self.intern_str(author)
        {
            entry.presence |= HAS_AUTHOR;
            entry.author_ref = offset;
        }
        if let Some(tags) = tags
            && let Some(offset) = self.intern_str(tags)
        {
            entry.presence |= HAS_TAGS;
            entry.tags_ref = offset;
        }
        if let Some((width, height)) = data.dimensions {
            entry.presence |= HAS_DIMENSIONS;
            if let (Some(width), Some(height)) =
                (u16::try_from(width).ok(), u16::try_from(height).ok())
            {
                entry.dimensions = (u32::from(width) << 16) | u32::from(height);
            } else {
                overflow.dimensions = Some((width, height));
            }
        }
        if let Some(framerate_mfps) = data.framerate_mfps {
            entry.presence |= HAS_FRAMERATE;
            if let Ok(common) = u16::try_from(framerate_mfps) {
                entry.framerate_mfps = common;
            } else {
                overflow.framerate_mfps = Some(framerate_mfps);
            }
        }
        if entry.presence == 0 {
            self.remove(source, record_key);
            return false;
        }

        self.sources
            .entry(source.0)
            .or_default()
            .upsert(entry, overflow);
        true
    }

    pub fn remove(&mut self, source: SourceId, record_key: u64) -> bool {
        let Some(table) = self.sources.get_mut(&source.0) else {
            return false;
        };
        let removed = table.remove(record_key);
        if table.len == 0 {
            self.sources.remove(&source.0);
        }
        removed
    }

    pub fn clear_source(&mut self, source: SourceId) {
        self.sources.remove(&source.0);
    }

    /// Drops entries for `source` whose record key is no longer present in the source.
    pub fn retain_source_keys(&mut self, source: SourceId, present: &HashSet<u64>) -> bool {
        let Some(table) = self.sources.get_mut(&source.0) else {
            return false;
        };
        let changed = table.retain_keys(present);
        if table.len == 0 {
            self.sources.remove(&source.0);
        }
        changed
    }

    /// Drops entries whose source is no longer indexed.
    pub fn retain_sources(&mut self, present: &HashSet<u32>) -> bool {
        let before = self.sources.len();
        self.sources.retain(|source, _| present.contains(source));
        self.sources.len() != before
    }

    /// Rebuilds the string arena from live slots, dropping values no slot references. Called after
    /// full extractions and source pruning so repeated overwrites do not grow memory without bound.
    pub fn compact_strings(&mut self) {
        if self.strings.is_empty() {
            self.string_cache.clear();
            self.next_compact_bytes = INITIAL_COMPACT_BYTES;
            return;
        }
        let mut old_refs = Vec::new();
        for source in self.sources.values() {
            for entry in source.entries() {
                if entry.presence & HAS_AUTHOR != 0 {
                    old_refs.push(entry.author_ref);
                }
                if entry.presence & HAS_TAGS != 0 {
                    old_refs.push(entry.tags_ref);
                }
            }
        }
        old_refs.sort_unstable();
        old_refs.dedup();
        let Some(live_bytes) = old_refs.iter().try_fold(0usize, |total, &offset| {
            total.checked_add(self.string_record_len(offset) + 2)
        }) else {
            return;
        };
        let mut compacted = Vec::with_capacity(live_bytes);
        let mut new_refs = Vec::with_capacity(old_refs.len());
        for &old_offset in &old_refs {
            let Some(new_offset) = string_arena_offset(compacted.len()) else {
                return;
            };
            self.copy_string_record(old_offset, &mut compacted);
            new_refs.push(new_offset);
        }
        for source in self.sources.values_mut() {
            for chunk in &mut source.chunks {
                chunk.rewrite_string_refs(&old_refs, &new_refs);
            }
        }
        self.strings = compacted;
        self.string_cache.fill(0);
        self.next_compact_bytes = live_bytes.saturating_mul(2).max(INITIAL_COMPACT_BYTES);
    }

    #[inline]
    pub fn get(
        &self,
        source: SourceId,
        record_key: u64,
        modified_ts: i64,
    ) -> Option<RecordPropertyView<'_>> {
        if !self.enabled {
            return None;
        }
        let table = self.sources.get(&source.0)?;
        let (chunk_index, position) = PROPERTY_LOOKUP_HINT.with(|hint| {
            let hint = hint.borrow();
            if let Some(hint) = *hint
                && hint.instance_id == self.instance_id
                && hint.source_id == source.0
                && hint.generation == table.generation
            {
                if hint.key == record_key {
                    return Some((hint.chunk_index, hint.position));
                }
                if record_key > hint.key {
                    return table
                        .find_forward(hint.chunk_index, hint.position, record_key)
                        .or_else(|| table.find(record_key));
                }
            }
            table.find(record_key)
        })?;
        PROPERTY_LOOKUP_HINT.with(|hint| {
            *hint.borrow_mut() = Some(PropertyLookupHint {
                instance_id: self.instance_id,
                source_id: source.0,
                generation: table.generation,
                key: record_key,
                chunk_index,
                position,
            });
        });
        let entry = table.chunks[chunk_index].entry_at(position);
        if entry.stamp != stamp_u32(modified_ts) {
            return None;
        }
        let overflow = if table.overflow.is_empty() {
            None
        } else {
            table.overflow.get(&record_key)
        };
        Some(RecordPropertyView {
            length_ms: (entry.presence & HAS_LENGTH != 0).then(|| {
                overflow
                    .and_then(|value| value.length_ms)
                    .unwrap_or(u64::from(entry.length_ms))
            }),
            author: (entry.presence & HAS_AUTHOR != 0).then(|| self.read_str(entry.author_ref)),
            tags: (entry.presence & HAS_TAGS != 0).then(|| self.read_str(entry.tags_ref)),
            dimensions: (entry.presence & HAS_DIMENSIONS != 0).then(|| {
                overflow
                    .and_then(|value| value.dimensions)
                    .unwrap_or((entry.dimensions >> 16, entry.dimensions & 0xffff))
            }),
            framerate_mfps: (entry.presence & HAS_FRAMERATE != 0).then(|| {
                overflow
                    .and_then(|value| value.framerate_mfps)
                    .unwrap_or(u32::from(entry.framerate_mfps))
            }),
        })
    }

    /// Tracked heap estimate in bytes (`0` when disabled).
    pub fn allocated_bytes(&self) -> usize {
        if !self.enabled {
            return 0;
        }
        hashmap_table_bytes::<u32, SourcePropertyTable>(self.sources.capacity())
            + self
                .sources
                .values()
                .map(SourcePropertyTable::allocated_bytes)
                .sum::<usize>()
            + self.strings.capacity()
            + self.string_cache.capacity() * size_of::<u32>()
    }

    fn intern_str(&mut self, value: &str) -> Option<u32> {
        let bytes = value.as_bytes();
        if self.string_cache.is_empty() {
            self.string_cache.resize(PROPERTY_STRING_CACHE_KEYS, 0);
        }
        let hash = string_hash(bytes);
        let cache_index = (hash as usize) & (PROPERTY_STRING_CACHE_KEYS - 1);
        let cached = self.string_cache[cache_index];
        if cached != 0 {
            let offset = cached - 1;
            if self.read_str(offset) == value {
                return Some(offset);
            }
        }
        let record_len = bytes.len() + 2;
        let end = self.strings.len().checked_add(record_len)?;
        if end > self.max_string_arena_bytes {
            return None;
        }
        let offset = string_arena_offset(self.strings.len())?;
        self.strings
            .extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        self.strings.extend_from_slice(bytes);
        if let Some(next) = offset.checked_add(1) {
            self.string_cache[cache_index] = next;
        }
        Some(offset)
    }

    fn string_record_len(&self, offset: u32) -> usize {
        let start = offset as usize;
        if start + 2 > self.strings.len() {
            return 0;
        }
        let length = u16::from_le_bytes([self.strings[start], self.strings[start + 1]]);
        usize::from(length)
    }

    fn copy_string_record(&self, offset: u32, target: &mut Vec<u8>) {
        let length = self.string_record_len(offset);
        let start = offset as usize;
        let end = start.saturating_add(2).saturating_add(length);
        if end <= self.strings.len() {
            target.extend_from_slice(&self.strings[start..end]);
        }
    }

    #[inline]
    fn read_str(&self, offset: u32) -> &str {
        let length = self.string_record_len(offset);
        let start = offset as usize + 2;
        let end = start.saturating_add(length);
        if end <= self.strings.len() {
            std::str::from_utf8(&self.strings[start..end]).unwrap_or("")
        } else {
            ""
        }
    }
}

fn truncate_property_str(value: &str) -> Option<&str> {
    let mut valid_len = value.len().min(PROPERTY_STRING_MAX_BYTES);
    while valid_len > 0 && !value.is_char_boundary(valid_len) {
        valid_len -= 1;
    }
    (valid_len > 0).then(|| &value[..valid_len])
}

#[cfg(test)]
mod tests {
    #[test]
    fn string_arena_offset_rejects_lengths_beyond_the_guard() {
        assert_eq!(super::string_arena_offset(0), Some(0));
        assert_eq!(
            super::string_arena_offset(super::MAX_STRING_ARENA_BYTES),
            Some(u32::MAX - 1)
        );
        assert_eq!(
            super::string_arena_offset(super::MAX_STRING_ARENA_BYTES + 1),
            None
        );
        assert_eq!(super::string_arena_offset(usize::MAX), None);
    }

    #[test]
    fn chunk_reserve_slot_grows_on_demand_instead_of_to_full_chunk() {
        let mut chunk = super::PropertyChunk::default();
        chunk.push(super::PropertyEntry::default());
        assert_eq!(chunk.len(), 1);
        assert!(
            chunk.keys.capacity() < super::PROPERTY_CHUNK_KEYS,
            "first push must not reserve a whole chunk"
        );
        assert!(chunk.keys.capacity() >= 1);
        for _ in 0..super::PROPERTY_CHUNK_KEYS {
            chunk.push(super::PropertyEntry::default());
        }
        assert_eq!(chunk.len(), super::PROPERTY_CHUNK_KEYS + 1);
        assert!(chunk.keys.capacity() >= chunk.len());
    }

    #[test]
    fn property_stamps_keep_filetime_ticks_distinct() {
        let first = 133_800_000_000_000_000i64;
        let mut tables = super::PropertySideTables::new(true);
        let source = crate::property_store::SourceId(1);
        let data = super::RecordPropertyData {
            dimensions: Some((100, 200)),
            ..Default::default()
        };
        assert!(tables.upsert(source, 42, &data, first));
        assert!(tables.get(source, 42, first).is_some());
        assert!(
            tables.get(source, 42, first + 10_000).is_none(),
            "a modification one millisecond later must invalidate the slot"
        );
        assert!(
            tables.get(source, 42, first + (1i64 << 32)).is_none(),
            "timestamps 2^32 ticks apart must not collide as plain u32 truncation would"
        );
    }

    #[test]
    fn retaining_present_sources_drops_the_rest() {
        let mut tables = super::PropertySideTables::new(true);
        let data = super::RecordPropertyData {
            dimensions: Some((10, 20)),
            ..Default::default()
        };
        let present = crate::property_store::SourceId(1);
        let removed = crate::property_store::SourceId(2);
        assert!(tables.upsert(present, 7, &data, 12));
        assert!(tables.upsert(removed, 8, &data, 12));

        tables.retain_sources(&std::collections::HashSet::from([present.0]));

        assert!(tables.get(present, 7, 12).is_some());
        assert!(tables.get(removed, 8, 12).is_none());
    }

    #[test]
    fn compaction_on_upsert_preserves_both_author_and_tags() {
        let mut tables = super::PropertySideTables::new(true);
        let total_entries = (64 * 1024 * 1024) / 4096;
        for i in 0..=total_entries as u64 {
            let entry = super::RecordPropertyData {
                author: Some(format!("{i:08}{}", "a".repeat(4088))),
                ..Default::default()
            };
            assert!(tables.upsert(crate::property_store::SourceId(1), i, &entry, 10));
        }

        let target = crate::property_store::SourceId(2);
        let data = super::RecordPropertyData {
            author: Some("Alice Author".to_string()),
            tags: Some("rust,windows".to_string()),
            ..Default::default()
        };
        assert!(tables.upsert(target, 99, &data, 20));
        let view = tables.get(target, 99, 20).expect("stored slot");
        assert_eq!(view.author, Some("Alice Author"));
        assert_eq!(view.tags, Some("rust,windows"));
    }

    #[test]
    fn unchanged_source_retention_does_not_rebuild_or_compact() {
        let mut tables = super::PropertySideTables::new(true);
        let source = crate::property_store::SourceId(2);
        let data = super::RecordPropertyData {
            author: Some("author".to_string()),
            ..Default::default()
        };
        assert!(tables.upsert(source, 1, &data, 10));
        let before = tables.allocated_bytes();

        assert!(!tables.retain_source_keys(source, &std::collections::HashSet::from([1])));
        assert_eq!(tables.allocated_bytes(), before);
        assert_eq!(tables.get(source, 1, 10).unwrap().author, Some("author"));
    }

    #[test]
    fn retaining_keys_preserves_wide_numeric_overflow_values() {
        let mut tables = super::PropertySideTables::new(true);
        let source = crate::property_store::SourceId(2);
        let data = super::RecordPropertyData {
            length_ms: Some(u64::MAX),
            dimensions: Some((u32::MAX, u32::MAX)),
            framerate_mfps: Some(u32::MAX),
            ..Default::default()
        };
        for key in 1..=3 {
            assert!(tables.upsert(source, key, &data, 10));
        }

        tables.retain_source_keys(source, &std::collections::HashSet::from([1, 3]));

        assert_eq!(tables.get(source, 1, 10).unwrap().to_owned(), data);
        assert_eq!(tables.get(source, 3, 10).unwrap().to_owned(), data);
        assert!(tables.get(source, 2, 10).is_none());
        assert_eq!(tables.record_count(), 2);
    }

    #[test]
    fn overflow_storage_shrinks_after_values_become_common() {
        let mut tables = super::PropertySideTables::new(true);
        let source = crate::property_store::SourceId(2);
        let wide = super::RecordPropertyData {
            length_ms: Some(u64::MAX),
            dimensions: Some((u32::MAX, u32::MAX)),
            framerate_mfps: Some(u32::MAX),
            ..Default::default()
        };
        for key in 1..=512 {
            assert!(tables.upsert(source, key, &wide, 10));
        }
        let before = tables.allocated_bytes();
        let common = super::RecordPropertyData {
            length_ms: Some(1),
            dimensions: Some((1, 1)),
            framerate_mfps: Some(1),
            ..Default::default()
        };
        for key in 2..=512 {
            assert!(tables.upsert(source, key, &common, 10));
        }

        assert!(tables.allocated_bytes() < before);
        assert_eq!(tables.get(source, 1, 10).unwrap().to_owned(), wide);
        assert_eq!(tables.get(source, 2, 10).unwrap().to_owned(), common);
    }

    #[test]
    fn cloned_tables_keep_lookup_hints_isolated() {
        let source = crate::property_store::SourceId(2);
        let mut original = super::PropertySideTables::new(true);
        let data = super::RecordPropertyData {
            author: Some("author".to_string()),
            ..Default::default()
        };
        assert!(original.upsert(source, 1, &data, 10));
        assert!(original.upsert(source, 2, &data, 10));
        let mut cloned = original.clone();

        assert!(original.remove(source, 1));
        assert!(cloned.remove(source, 2));
        assert!(cloned.get(source, 1, 10).is_some());
        assert!(original.get(source, 1, 10).is_none());
        assert!(original.get(source, 2, 10).is_some());
        assert!(cloned.get(source, 2, 10).is_none());
    }

    #[test]
    fn retained_table_generation_cannot_collide_with_a_stale_lookup_hint() {
        let source = crate::property_store::SourceId(2);
        let mut tables = super::PropertySideTables::new(true);
        for (key, length_ms) in [(10u64, 111u64), (20, 222), (30, 333)] {
            let data = super::RecordPropertyData {
                length_ms: Some(length_ms),
                ..Default::default()
            };
            assert!(tables.upsert(source, key, &data, 10));
        }
        assert_eq!(tables.get(source, 30, 10).unwrap().length_ms, Some(333));

        let hint_generation = super::PROPERTY_LOOKUP_HINT
            .with(|hint| hint.borrow().map(|hint| hint.generation))
            .expect("get seeds the lookup hint");
        while super::NEXT_PROPERTY_TABLE_GENERATION.load(std::sync::atomic::Ordering::Relaxed)
            < hint_generation
        {
            drop(super::SourcePropertyTable::default());
        }

        tables.retain_source_keys(source, &std::collections::HashSet::from([30]));

        assert_eq!(tables.get(source, 30, 10).unwrap().length_ms, Some(333));
        assert!(tables.get(source, 10, 10).is_none());
        assert!(tables.get(source, 20, 10).is_none());
    }

    #[test]
    fn repeated_full_property_sets_stay_within_the_per_record_budget() {
        let mut tables = super::PropertySideTables::new(true);
        let source = crate::property_store::SourceId(2);
        let data = super::RecordPropertyData {
            length_ms: Some(30_000),
            author: Some("cairn Author Name".to_string()),
            tags: Some("alpha;beta;gamma;delta;echo".to_string()),
            dimensions: Some((3840, 2160)),
            framerate_mfps: Some(29_970),
        };
        assert!(tables.upsert(source, 1, &data, 10));
        tables.compact_strings();
        let baseline = tables.allocated_bytes();

        for record_key in 2..=100_000 {
            assert!(tables.upsert(source, record_key, &data, 10));
        }
        tables.compact_strings();

        let growth = tables.allocated_bytes().saturating_sub(baseline);
        assert!(
            growth <= 34 * 99_999,
            "full property growth {growth} bytes exceeds 34 B/record",
        );
    }

    #[test]
    fn randomized_updates_match_an_owned_reference_model() {
        let mut tables = super::PropertySideTables::new(true);
        let mut expected = std::collections::HashMap::new();
        let mut state = 0x4d59_5df4_d0f3_3173u64;
        for step in 1u32..=20_000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let record_key = (state % 20_000) + 1;
            let source = crate::property_store::SourceId(((state >> 32) % 4) as u32 + 1);
            let data = super::RecordPropertyData {
                length_ms: Some(state),
                author: Some(format!("author-{}", state % 31)),
                tags: Some(format!("tag-{}", state % 17)),
                dimensions: Some(((state >> 8) as u32, (state >> 16) as u32)),
                framerate_mfps: Some((state >> 24) as u32),
            };
            assert!(tables.upsert(source, record_key, &data, step as i64));
            expected.insert((source, record_key), (data, step as i64));

            let removed_key = ((state >> 16) % 20_000) + 1;
            let removed_source = crate::property_store::SourceId(((state >> 32) % 4) as u32 + 1);
            let remove_due = step.is_multiple_of(7);
            let expected_removed =
                remove_due && expected.remove(&(removed_source, removed_key)).is_some();
            let actual_removed = remove_due && tables.remove(removed_source, removed_key);
            assert_eq!(actual_removed, expected_removed);
            if step.is_multiple_of(113) {
                tables.compact_strings();
            }
        }

        for ((source, record_key), (data, modified_ts)) in &expected {
            assert_eq!(
                tables
                    .get(*source, *record_key, *modified_ts)
                    .unwrap()
                    .to_owned(),
                (*data).clone()
            );
        }
        for (source_id, table) in &tables.sources {
            let keys: Vec<u64> = table.entries().map(|entry| entry.key).collect();
            assert_eq!(keys.len(), table.len, "source {source_id:?} length drift");
            assert!(
                keys.windows(2).all(|pair| pair[0] < pair[1]),
                "source {source_id:?} contains duplicate or unsorted keys"
            );
        }
        assert_eq!(tables.record_count(), expected.len());
    }

    #[test]
    fn arena_compaction_runs_before_interning_both_strings_and_skips_empty_slots() {
        let mut tables = super::PropertySideTables::new(true);
        tables.max_string_arena_bytes = 32;
        let source = crate::property_store::SourceId(1);

        let initial = super::RecordPropertyData {
            author: Some("obsolete-author".to_string()),
            ..Default::default()
        };
        assert!(tables.upsert(source, 1, &initial, 10));
        assert!(tables.remove(source, 1));

        let both = super::RecordPropertyData {
            author: Some("alice-author".to_string()),
            tags: Some("rust-tags".to_string()),
            ..Default::default()
        };
        assert!(tables.upsert(source, 2, &both, 20));
        let view = tables.get(source, 2, 20).expect("entry stored");
        assert_eq!(view.author, Some("alice-author"));
        assert_eq!(view.tags, Some("rust-tags"));

        let oversized = super::RecordPropertyData {
            author: Some("exceeds-remaining-arena-budget".to_string()),
            ..Default::default()
        };
        assert!(
            !tables.upsert(source, 2, &oversized, 30),
            "when no property fits, upsert removes the old slot instead of storing presence == 0"
        );
        assert!(tables.get(source, 2, 30).is_none());
        assert_eq!(tables.record_count(), 0);
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Continuous name storage arena with Unicode case-folding support.

use serde::{Deserialize, Serialize};
use std::fmt;
use thiserror::Error;

/// Error returned when raw arena parts violate the byte-aligned dual-arena invariant.
#[derive(Error, Debug, PartialEq, Eq)]
#[error("name arena and folded arena must stay byte-aligned: {arena_len} vs {folded_len} bytes")]
pub struct NamePoolPartsError {
    pub arena_len: usize,
    pub folded_len: usize,
}

/// Continuous byte pool storing UTF-8 file names alongside a case-folded lowercase copy.
/// Ensures maximum CPU cache locality and zero individual heap allocations per file.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(try_from = "RawNamePool")]
pub struct NamePool {
    arena: Vec<u8>,
    folded_arena: Vec<u8>,
}

#[derive(Deserialize)]
struct RawNamePool {
    arena: Vec<u8>,
    folded_arena: Vec<u8>,
}

impl TryFrom<RawNamePool> for NamePool {
    type Error = NamePoolPartsError;

    fn try_from(raw: RawNamePool) -> Result<Self, Self::Error> {
        Self::try_from_raw_parts(raw.arena, raw.folded_arena)
    }
}

use crate::text_match::{self, fold_append};

impl NamePool {
    /// Exposes raw internal byte slices for persistence.
    pub fn raw_parts(&self) -> (&[u8], &[u8]) {
        (&self.arena, &self.folded_arena)
    }

    /// Reconstructs a `NamePool` from persisted raw byte vectors, rejecting parts that
    /// violate the byte-aligned dual-arena invariant.
    pub fn try_from_raw_parts(
        arena: Vec<u8>,
        folded_arena: Vec<u8>,
    ) -> Result<Self, NamePoolPartsError> {
        if arena.len() != folded_arena.len() {
            return Err(NamePoolPartsError {
                arena_len: arena.len(),
                folded_len: folded_arena.len(),
            });
        }
        Ok(Self {
            arena,
            folded_arena,
        })
    }

    /// Creates a new empty `NamePool` with pre-allocated capacity.
    pub fn with_capacity(capacity_bytes: usize) -> Self {
        Self {
            arena: Vec::with_capacity(capacity_bytes),
            folded_arena: Vec::with_capacity(capacity_bytes),
        }
    }

    /// Reserves capacity for at least `additional_bytes` more bytes in both the original and folded arenas.
    pub fn reserve(&mut self, additional_bytes: usize) {
        self.arena.reserve(additional_bytes);
        self.folded_arena.reserve(additional_bytes);
    }

    /// Inserts a filename into the arena, returning `(offset, length, ext_offset)`.
    ///
    /// - `offset`: byte offset in the arena
    /// - `length`: byte length in UTF-8
    /// - `ext_offset`: relative byte offset within the name pointing after the last '.',
    ///   or `u16::MAX` if no extension is present.
    ///
    /// Panics once the arena grows past the `u32` offset space that record offsets reserve.
    pub fn insert(&mut self, name: &str) -> (u32, u16, u16) {
        let offset = u32::try_from(self.arena.len())
            .expect("name arena exceeded the u32 offset space reserved by record offsets");
        let max_len = (u16::MAX as usize).min(name.len());
        let mut valid_len = max_len;
        while valid_len > 0 && !name.is_char_boundary(valid_len) {
            valid_len -= 1;
        }
        let valid_str = &name[..valid_len];
        let len = valid_len as u16;
        let slice = valid_str.as_bytes();
        let needed = self.arena.len().saturating_add(slice.len());
        if needed > self.arena.capacity() && self.arena.len() >= 65_536 {
            let step = (self.arena.len() / 16).max(slice.len() + 4_096);
            self.arena.reserve_exact(step);
            self.folded_arena.reserve_exact(step);
        }

        self.arena.extend_from_slice(slice);
        fold_append(valid_str, &mut self.folded_arena);
        debug_assert_eq!(self.arena.len(), self.folded_arena.len());

        let ext_offset = match slice.iter().rposition(|&b| b == b'.') {
            Some(dot_idx) if dot_idx + 1 < slice.len() => (dot_idx + 1) as u16,
            _ => u16::MAX,
        };

        (offset, len, ext_offset)
    }

    /// Folds a search query using the identical Unicode folding strategy as `insert`.
    pub fn fold_query_bytes(query: &str) -> Vec<u8> {
        text_match::fold_query_bytes(query)
    }

    /// Retrieves the original filename as a UTF-8 string slice.
    #[inline(always)]
    pub fn get_name(&self, offset: u32, len: u16) -> &str {
        let start = offset as usize;
        let end = start + len as usize;
        if end <= self.arena.len() {
            std::str::from_utf8(&self.arena[start..end]).unwrap_or("")
        } else {
            ""
        }
    }

    /// Retrieves the case-folded (lowercase) byte slice for fast substring matching.
    #[inline(always)]
    pub fn get_folded(&self, offset: u32, len: u16) -> &[u8] {
        let start = offset as usize;
        let end = start + len as usize;
        if end <= self.folded_arena.len() {
            &self.folded_arena[start..end]
        } else {
            &[]
        }
    }

    /// Retrieves the file extension (excluding the leading dot), or empty string if none.
    #[inline(always)]
    pub fn get_ext(&self, offset: u32, len: u16, ext_offset: u16) -> &str {
        if ext_offset == u16::MAX || (ext_offset as usize) >= (len as usize) {
            ""
        } else {
            let start = offset as usize + ext_offset as usize;
            let end = offset as usize + len as usize;
            if end <= self.arena.len() {
                std::str::from_utf8(&self.arena[start..end]).unwrap_or("")
            } else {
                ""
            }
        }
    }

    #[inline(always)]
    pub fn len(&self) -> usize {
        self.arena.len()
    }

    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.arena.is_empty()
    }

    pub fn clear(&mut self) {
        self.arena.clear();
        self.folded_arena.clear();
    }

    /// Clears the arena and releases all backing allocations.
    pub fn clear_and_shrink(&mut self) {
        self.arena = Vec::new();
        self.folded_arena = Vec::new();
    }

    /// Returns allocated backing capacities `(arena_bytes, folded_arena_bytes)`.
    pub fn allocated_bytes(&self) -> (usize, usize) {
        (self.arena.capacity(), self.folded_arena.capacity())
    }
}

impl fmt::Debug for NamePool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NamePool")
            .field("bytes_len", &self.arena.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_from_raw_parts_rejects_unaligned_arenas() {
        let err = NamePool::try_from_raw_parts(vec![1], Vec::new())
            .expect_err("unequal arena lengths must fail construction");
        assert_eq!(
            err,
            NamePoolPartsError {
                arena_len: 1,
                folded_len: 0,
            }
        );

        let pool = NamePool::try_from_raw_parts(vec![b'a'], vec![b'a'])
            .expect("byte-aligned parts must construct");
        assert_eq!(pool.get_name(0, 1), "a");
        assert_eq!(pool.len(), 1);
    }

    #[test]
    fn serde_deserialization_goes_through_the_alignment_check() {
        let mut pool = NamePool::default();
        let (offset, len, _) = pool.insert("Serde.TXT");
        let encoded = serde_json::to_string(&pool).expect("serialize name pool");
        let decoded: NamePool = serde_json::from_str(&encoded).expect("round-trip name pool");
        assert_eq!(decoded.get_name(offset, len), "Serde.TXT");

        let unaligned = r#"{"arena":[97],"folded_arena":[]}"#;
        let err = serde_json::from_str::<NamePool>(unaligned)
            .expect_err("deserialization must reject unaligned arenas");
        assert!(err.to_string().contains("byte-aligned"), "{err}");
    }

    #[test]
    fn test_name_pool_insert_and_retrieve() {
        let mut pool = NamePool::with_capacity(1024);
        let (off1, len1, ext1) = pool.insert("Hello World.TXT");
        assert_eq!(pool.get_name(off1, len1), "Hello World.TXT");
        assert_eq!(
            std::str::from_utf8(pool.get_folded(off1, len1)).unwrap(),
            "hello world.txt"
        );
        assert_eq!(pool.get_ext(off1, len1, ext1), "TXT");

        let (off2, len2, ext2) = pool.insert("文档.docx");
        assert_eq!(pool.get_name(off2, len2), "文档.docx");
        assert_eq!(pool.get_ext(off2, len2, ext2), "docx");

        let (off3, len3, ext3) = pool.insert("noext");
        assert_eq!(ext3, u16::MAX);
        assert_eq!(pool.get_ext(off3, len3, ext3), "");
    }
}

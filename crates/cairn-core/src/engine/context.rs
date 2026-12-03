// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use crate::arena::NamePool;
use crate::model::FileRecord;
use crate::path_cache::DirectoryPathCache;
use crate::property_store::{PropertySideTables, SourceId};
use crate::query::{DupeOracle, HierarchyOracle};
use std::sync::Arc;

/// Resolves whether a content term's full-text hits include one record, keyed by record index.
pub type ContentHitResolver<'a> = &'a (dyn Fn(&str, u32) -> bool + Sync);

#[derive(Clone, Copy)]
pub(crate) struct EvalContext<'a> {
    pub source_id: SourceId,
    pub records: &'a [FileRecord],
    pub arena: &'a NamePool,
    pub path_cache: &'a DirectoryPathCache,
    pub root: &'a Arc<str>,
    pub drive_letter: Option<char>,
    pub content_hit: Option<ContentHitResolver<'a>>,
    pub properties: Option<&'a PropertySideTables>,
    pub hierarchy: Option<&'a HierarchyOracle>,
    pub dupes: Option<&'a DupeOracle>,
}

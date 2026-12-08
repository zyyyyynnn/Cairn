// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Read projection shared by indexed sources.
//!
//! The trait covers only the query-side projection (view, presorted order, FRN lookup,
//! identity). Ingestion lifecycles stay concrete per source: NTFS volumes advance through
//! the USN journal, folder sources through directory scans and watch events.

use cairn_core::frn_index::FrnLookup;
use cairn_core::property_store::SourceId;
use cairn_core::query::SourceView;
use cairn_core::sort::SortColumn;

/// Identity of one indexed source snapshot: its table generation and exclusion epoch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceStamp {
    pub generation: u64,
    pub exclusion_epoch: u64,
}

pub trait IndexSource {
    fn stamp(&self) -> SourceStamp;
    fn view(&self) -> SourceView<'_>;
    fn presorted_order(&self, col: SortColumn) -> Option<&[u32]>;
    fn frn_lookup(&self) -> &FrnLookup;
    fn source_id(&self) -> Option<SourceId>;
}

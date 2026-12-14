// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use crate::{SearchRow, display_time};
use cairn_core::sort::{SortColumn, SortDirection, SortSpec};
use cairn_desktop::os;
use cairn_desktop::os::{RecycleBinItem, list_recycle_bin};
use cairn_desktop::results::filter_highlight_ranges;
use nsh_core::prelude::*;
use std::collections::HashSet;
use std::sync::Arc;

/// A Windows Recycle Bin listing held in the native process.
#[class]
pub struct RecycleBin {
    items: Arc<Vec<RecycleBinItem>>,
    failure: Option<String>,
}

#[class]
impl RecycleBin {
    /// Enumerates the shell namespace once for subsequent local filters.
    pub async fn read() -> Result<Self, String> {
        let items = tokio::task::spawn_blocking(list_recycle_bin)
            .await
            .map_err(|err| err.to_string())??;
        Ok(Self {
            items: Arc::new(items),
            failure: None,
        })
    }

    /// Sorts the matching entries while retaining their shell payload identities.
    pub fn filter(
        &self,
        text: String,
        case_sensitive: bool,
        sort: String,
    ) -> Result<BinMatches, String> {
        let text = text.trim();
        let lower = text.to_lowercase();
        let mut indices: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let matches = if case_sensitive {
                    item.name.contains(text) || item.original_dir.contains(text)
                } else {
                    item.name_lower.contains(&lower) || item.original_dir_lower.contains(&lower)
                };
                matches.then_some(i)
            })
            .collect();
        let keys = SortSpec::parse_clause(&sort)
            .map_err(|err| err.to_string())?
            .keys;
        if keys.iter().any(|key| {
            !matches!(
                key.column,
                SortColumn::Name | SortColumn::Path | SortColumn::Size | SortColumn::DateModified
            )
        }) {
            return Err(format!("Unsupported Recycle Bin sort: {sort}"));
        }
        indices.sort_by(|&a, &b| {
            let (a, b) = (&self.items[a], &self.items[b]);
            keys.iter()
                .map(|key| {
                    let order = match key.column {
                        SortColumn::Name => a.name_lower.cmp(&b.name_lower),
                        SortColumn::Path => a.original_dir_lower.cmp(&b.original_dir_lower),
                        SortColumn::Size => a.size.cmp(&b.size),
                        SortColumn::DateModified => a.deleted_ts.cmp(&b.deleted_ts),
                        _ => unreachable!(),
                    };
                    if key.direction == SortDirection::Descending {
                        order.reverse()
                    } else {
                        order
                    }
                })
                .find(|order| !order.is_eq())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let bytes = indices.iter().map(|&i| self.items[i].size).sum::<u64>();
        Ok(BinMatches {
            items: self.items.clone(),
            indices,
            bytes,
            needle: text.to_owned(),
            case_sensitive,
        })
    }

    /// Partial failures belong to the listing read after the operation.
    #[getter]
    pub fn failure(&self) -> Option<String> {
        self.failure.clone()
    }

    /// Performs one shell write and returns the listing read immediately after it.
    pub async fn perform(
        this: Instance<Self>,
        action: String,
        identities: Vec<String>,
        language: String,
    ) -> Result<Self, String> {
        let listing = this.with(|bin| bin.items.clone());
        let owner = os::active_window_handle();
        tokio::task::spawn_blocking(move || {
            let selected = match (action.as_str(), identities.is_empty()) {
                ("empty", true) => Vec::new(),
                ("restoreAll", true) => listing.iter().cloned().map(Arc::new).collect(),
                ("restore" | "delete", false) => {
                    let wanted: HashSet<_> = identities.into_iter().collect();
                    let selected: Vec<_> = listing
                        .iter()
                        .filter(|item| wanted.contains(&item.identity_key()))
                        .cloned()
                        .map(Arc::new)
                        .collect();
                    if selected.len() != wanted.len() {
                        return Err(super::locale::file_error(
                            &language,
                            os::BinErrorKind::MissingItem,
                            &[],
                        ));
                    }
                    selected
                }
                _ => return Err("Invalid Recycle Bin operation".to_owned()),
            };
            let outcome = match action.as_str() {
                "empty" => os::empty_recycle_bin(owner),
                "delete" => os::delete_permanently_from_recycle_bin(&selected, owner),
                _ => os::restore_from_recycle_bin(&selected, owner),
            };
            let items = list_recycle_bin()?;
            let failure = match outcome {
                Err(os::BinOperationError::Cancelled) => None,
                Err(os::BinOperationError::Failed { kind, items, .. }) => {
                    Some(super::locale::file_error(&language, kind, &items))
                }
                Ok(()) => {
                    let remaining = unprocessed(&items, &selected, action == "empty");
                    (!remaining.is_empty()).then(|| {
                        super::locale::file_error(&language, os::BinErrorKind::Generic, &remaining)
                    })
                }
            };
            Ok(Self {
                items: Arc::new(items),
                failure,
            })
        })
        .await
        .map_err(|err| err.to_string())?
    }
}

fn unprocessed(
    current: &[RecycleBinItem],
    requested: &[Arc<RecycleBinItem>],
    empty: bool,
) -> Vec<String> {
    if empty {
        return current.iter().map(|item| item.name.clone()).collect();
    }
    let live: HashSet<_> = current.iter().map(RecycleBinItem::identity_key).collect();
    requested
        .iter()
        .filter(|item| live.contains(&item.identity_key()))
        .map(|item| item.name.clone())
        .collect()
}

/// A filtered ordering over a single shell enumeration.
#[class]
pub struct BinMatches {
    items: Arc<Vec<RecycleBinItem>>,
    indices: Vec<usize>,
    bytes: u64,
    needle: String,
    case_sensitive: bool,
}

#[class]
impl BinMatches {
    #[getter]
    /// Number of entries in this filtered view.
    pub fn count(&self) -> u32 {
        self.indices.len() as u32
    }

    #[getter]
    /// Formatted total size when the matches contain data.
    pub fn total_size(&self) -> Option<String> {
        (self.bytes > 0).then(|| cairn_core::format_size_bytes(self.bytes))
    }

    /// Reads the entry at its visible index.
    pub fn row(&self, index: u32) -> Option<SearchRow> {
        let item = &self.items[*self.indices.get(index as usize)?];
        Some(SearchRow {
            name: item.name.clone(),
            path: item.original_dir.clone(),
            size: cairn_core::format_size_bytes(item.size),
            modified: display_time(item.deleted_ts),
            directory: item.is_dir,
            icon: crate::ResultIcon::resolve(&item.name, &item.extension_lower, item.is_dir),
            snippet_count: 0,
            payload: Some(item.fs_path.clone()),
            bin_key: Some(item.identity_key()),
            created: None,
            details: None,
            name_highlights: crate::char_ranges(
                &item.name,
                &filter_highlight_ranges(&item.name, &self.needle, self.case_sensitive),
            ),
            path_highlights: crate::char_ranges(
                &item.original_dir,
                &filter_highlight_ranges(&item.original_dir, &self.needle, self.case_sensitive),
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_success_is_checked_against_payload_identity_not_display_name() {
        let item = |key: &str| RecycleBinItem {
            name: "sample.txt".into(),
            name_lower: "sample.txt".into(),
            extension_lower: "txt".into(),
            original_dir: String::new(),
            original_dir_lower: String::new(),
            fs_path: key.into(),
            deleted_ts: 0,
            size: 0,
            is_dir: false,
        };
        let requested = [Arc::new(item("first")), Arc::new(item("second"))];
        assert_eq!(
            unprocessed(&[item("first"), item("third")], &requested, false),
            ["sample.txt"]
        );
        assert!(unprocessed(&[item("third")], &requested, false).is_empty());
        assert_eq!(unprocessed(&[item("third")], &[], true), ["sample.txt"]);
    }
}

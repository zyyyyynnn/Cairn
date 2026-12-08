// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use crate::filter::{DimensionsFilter, SizeFilter};
use crate::property_store::PropertyKind;
use serde::{Deserialize, Serialize};

use super::SearchTerm;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct HierarchyConstraints {
    pub(crate) parent_filter: Option<String>,
    pub(crate) depth_filter: Option<SizeFilter>,
    pub(crate) child_filter: Option<String>,
    pub(crate) child_count_filter: Option<SizeFilter>,
    pub(crate) child_file_count_filter: Option<SizeFilter>,
    pub(crate) child_folder_count_filter: Option<SizeFilter>,
    pub(crate) empty_folder_only: bool,
}

impl HierarchyConstraints {
    pub(crate) fn is_empty(&self) -> bool {
        self.parent_filter.is_none()
            && self.depth_filter.is_none()
            && self.child_filter.is_none()
            && self.child_count_filter.is_none()
            && self.child_file_count_filter.is_none()
            && self.child_folder_count_filter.is_none()
            && !self.empty_folder_only
    }

    pub(crate) fn needs_oracle(&self) -> bool {
        self.depth_filter.is_some() || self.child_filter.is_some() || self.needs_counts()
    }

    pub(crate) fn needs_counts(&self) -> bool {
        self.empty_folder_only
            || self.child_count_filter.is_some()
            || self.child_file_count_filter.is_some()
            || self.child_folder_count_filter.is_some()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PropertyConstraints {
    pub(crate) length_filter: Option<SizeFilter>,
    pub(crate) author_filter: Option<String>,
    pub(crate) tags_filter: Option<String>,
    pub(crate) dimensions_filter: Option<DimensionsFilter>,
    pub(crate) framerate_filter: Option<SizeFilter>,
}

impl PropertyConstraints {
    pub(crate) fn is_empty(&self) -> bool {
        self.length_filter.is_none()
            && self.author_filter.is_none()
            && self.tags_filter.is_none()
            && self.dimensions_filter.is_none()
            && self.framerate_filter.is_none()
    }

    pub(crate) fn required_properties(&self) -> Vec<PropertyKind> {
        let mut required = Vec::new();
        if self.length_filter.is_some() {
            required.push(PropertyKind::Length);
        }
        if self.author_filter.is_some() {
            required.push(PropertyKind::Author);
        }
        if self.tags_filter.is_some() {
            required.push(PropertyKind::Tags);
        }
        if self.dimensions_filter.is_some() {
            required.push(PropertyKind::Dimensions);
        }
        if self.framerate_filter.is_some() {
            required.push(PropertyKind::Framerate);
        }
        required
    }
}

/// Query-wide defaults applied to search items that do not state an explicit override.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryDefaults {
    pub case_sensitive: bool,
    pub whole_words: bool,
    pub match_path: bool,
    pub is_regex: bool,
    /// Route each item's text through content search instead of name/path matching.
    pub content: bool,
    pub pinyin: bool,
    pub ignore_punctuation: bool,
    pub ignore_whitespace: bool,
    pub ignore_diacritics: bool,
    pub exclude_hidden: bool,
    pub exclude_system: bool,
}

impl QueryDefaults {
    pub(super) fn attribute_filter(&self) -> Option<SearchTerm> {
        (self.exclude_hidden || self.exclude_system).then(|| SearchTerm {
            exclude_hidden: self.exclude_hidden,
            exclude_system: self.exclude_system,
            ..Default::default()
        })
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

//! Library surface for the engineering tasks whose behavior is tested outside the CLI entry point.

pub mod output;
pub mod versioning;

#[cfg(feature = "package")]
pub mod package;

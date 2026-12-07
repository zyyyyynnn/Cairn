// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Worker subprocess command-line contract shared by the service launcher and the worker.
//!
//! The extraction mode writes one property result per input file to the `--out` file; there is
//! no stdout fallback in production.

pub use crate::identity::WORKER_EXE_NAME;

pub const ARG_EXTRACT_PROPERTIES: &str = "--extract-properties";
pub const ARG_BATCH: &str = "--batch";
pub const ARG_OUT: &str = "--out";
pub const ARG_INDEX_DIR: &str = "--index-dir";
pub const ARG_MAX_BYTES: &str = "--max-bytes";
pub const ARG_DELETE_BATCH: &str = "--delete-batch";
pub const ARG_CLEAR: &str = "--clear";

/// One line of the `--extract-properties` output file: exactly one result per input task,
/// written as JSON Lines to the `--out` file (there is no stdout fallback).
pub type PropertyOutputLine = crate::PropertyExtractResult;

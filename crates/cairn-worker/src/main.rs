// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

#![forbid(unsafe_code)]

//! `CairnWorker.exe`: Isolated content and extended-property extraction subprocess.
//!
//! The service owns the MFT and the decision of which files are eligible. This process owns the
//! risky half: decoding a document, extracting its text or its extended properties, and writing
//! the Tantivy index. A malformed file can crash or stall this process without touching the
//! `LocalSystem` service.

fn main() -> std::process::ExitCode {
    cairn_worker::runner::main_entry()
}

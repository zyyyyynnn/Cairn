// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! `cairn-service` library: Engine lifecycle, persistence, IPC pipe server, and security.

pub(crate) mod caller_auth;
#[cfg(feature = "test-support")]
pub mod config;
#[cfg(not(feature = "test-support"))]
pub(crate) mod config;
pub(crate) mod exclusion;
pub(crate) mod filetime;
pub mod persistence;
pub(crate) mod pipe_server;
pub mod security;
pub mod service;
pub mod service_log;
pub(crate) mod session;
pub mod startup;
pub mod sync_engine;

#[cfg(windows)]
pub(crate) mod win32_descriptor {
    include!("../../shared/win32_descriptor.rs");
}

#[cfg(windows)]
pub(crate) mod win32_wide {
    include!("../../shared/win32_wide.rs");
}

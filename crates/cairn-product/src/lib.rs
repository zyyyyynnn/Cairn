// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::sync::LazyLock;

/// The version of the application loaded by the current process.
pub fn version() -> &'static str {
    static VERSION: LazyLock<String> = LazyLock::new(|| {
        #[cfg(feature = "embedded")]
        let manifest = include_bytes!("../../../desktop/nsh.json");
        #[cfg(not(feature = "embedded"))]
        let manifest = &std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../desktop/nsh.json"),
        )
        .expect("read the development application's desktop/nsh.json");
        let value: serde_json::Value =
            serde_json::from_slice(manifest).expect("parse desktop/nsh.json");
        value["version"]
            .as_str()
            .expect("desktop/nsh.json must specify a product version")
            .to_owned()
    });
    &VERSION
}

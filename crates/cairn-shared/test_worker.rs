// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::path::{Path, PathBuf};

pub(super) fn executable() -> PathBuf {
    let test = std::env::current_exe().expect("resolve the integration test executable");
    let profile = test
        .ancestors()
        .find(|dir| dir.ends_with("build") || dir.ends_with("deps"))
        .and_then(Path::parent)
        .expect("locate the active test profile");
    profile.join(format!("CairnWorker{}", std::env::consts::EXE_SUFFIX))
}

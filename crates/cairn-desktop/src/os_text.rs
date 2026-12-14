// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

pub fn extract_extension_lower(name: &str) -> String {
    match name.as_bytes().iter().rposition(|&b| b == b'.') {
        Some(dot_idx) if dot_idx + 1 < name.len() => name[dot_idx + 1..].to_lowercase(),
        _ => String::new(),
    }
}

pub(crate) fn recycle_bin_extension_lower(name: &str, fs_path: &str, is_dir: bool) -> String {
    if is_dir {
        return String::new();
    }
    let payload_name = std::path::Path::new(fs_path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let payload_extension = extract_extension_lower(payload_name);
    if !payload_extension.is_empty() {
        return payload_extension;
    }
    extract_extension_lower(name)
}

pub(crate) fn log_failed<T, E: std::fmt::Display>(context: &str, result: &Result<T, E>) {
    if let Err(err) = result {
        tracing::debug!("{context}: {err}");
    }
}

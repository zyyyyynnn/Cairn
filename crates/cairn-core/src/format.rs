// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Display formats for counts, sizes and indexed file properties.

include!("../../cairn-shared/format_count.rs");

/// Formats a raw byte count into a human-readable string with units (B, KB, MB, GB, TB).
pub fn format_size_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let value = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if value < MB {
        format!("{:.1} KB", value / KB)
    } else if value < GB {
        format!("{:.1} MB", value / MB)
    } else if value < TB {
        format!("{:.2} GB", value / GB)
    } else {
        format!("{:.2} TB", value / TB)
    }
}

/// Formats media duration as minutes and seconds, including hours when present.
pub fn format_length_ms(ms: Option<u64>) -> String {
    let Some(ms) = ms.filter(|&ms| ms > 0) else {
        return String::new();
    };
    let total_secs = ms / 1000;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

/// Formats an optional text property for its table cell.
pub fn format_property_text(value: Option<&str>) -> &str {
    value.unwrap_or_default().trim()
}

/// Formats the width and height in pixels when both are available.
pub fn format_dimensions(dims: Option<(u32, u32)>) -> String {
    match dims {
        Some((w, h)) if w > 0 && h > 0 => format!("{w} × {h}"),
        _ => String::new(),
    }
}

/// Formats a frame rate stored in thousandths of a frame per second.
pub fn format_framerate_mfps(mfps: Option<u32>) -> String {
    let Some(mfps) = mfps.filter(|&r| r > 0) else {
        return String::new();
    };
    let whole = mfps / 1000;
    let rem = mfps % 1000;
    if rem == 0 {
        format!("{whole} fps")
    } else {
        let frac = format!("{rem:03}");
        format!("{whole}.{} fps", frac.trim_end_matches('0'))
    }
}

#[cfg(test)]
mod tests {
    use super::{format_count, format_size_bytes};

    #[test]
    fn sizes_format_with_binary_units() {
        assert_eq!(format_size_bytes(0), "0 B");
        assert_eq!(format_size_bytes(1023), "1023 B");
        assert_eq!(format_size_bytes(1536), "1.5 KB");
        assert_eq!(format_size_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_size_bytes(3 * 1024 * 1024 * 1024), "3.00 GB");
        assert_eq!(format_size_bytes(2 * 1024 * 1024 * 1024 * 1024), "2.00 TB");
    }
    #[test]
    fn counts_are_grouped_in_threes() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1,000");
        assert_eq!(format_count(1_234_567), "1,234,567");
    }
}

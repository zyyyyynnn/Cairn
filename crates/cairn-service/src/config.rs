// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Service configuration and persistence.

use cairn_core::syntax::QUICK_FILTER_MACRO_NAMES;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// The service configuration inside the SPEC SET-02 data root.
pub fn service_config_path() -> std::path::PathBuf {
    crate::security::default_service_data_root().join("service.toml")
}

fn default_excluded_paths() -> Vec<String> {
    vec![
        r"$Recycle.Bin".to_string(),
        r"System Volume Information".to_string(),
    ]
}

fn default_content_excluded_paths() -> Vec<String> {
    [
        "Windows",
        "Program Files",
        "Program Files (x86)",
        "ProgramData",
        "AppData",
        "node_modules",
        ".git",
        "target",
        ".cargo",
        ".rustup",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

fn default_content_index_extensions() -> Vec<String> {
    vec![
        "txt", "md", "rs", "py", "js", "ts", "c", "cpp", "h", "go", "java", "json", "toml", "yaml",
        "xml", "csv", "log", "docx", "xlsx", "pptx", "pdf",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

pub const MAX_CONTENT_INDEX_MAX_BYTES: u64 = 64 * 1024 * 1024;

fn default_content_index_max_bytes() -> u64 {
    10 * 1024 * 1024
}

fn default_true() -> bool {
    true
}

fn default_folder_rescan_interval_secs() -> u64 {
    86_400
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServiceConfig {
    #[serde(default)]
    pub excluded_drives: Vec<char>,
    #[serde(default = "default_excluded_paths")]
    pub excluded_paths: Vec<String>,
    #[serde(default = "default_content_excluded_paths")]
    pub content_excluded_paths: Vec<String>,
    #[serde(default)]
    pub content_index_enabled: bool,
    #[serde(default = "default_content_index_extensions")]
    pub content_index_extensions: Vec<String>,
    #[serde(default = "default_content_index_max_bytes")]
    pub content_index_max_bytes: u64,
    #[serde(default)]
    pub admin_only_query: bool,
    #[serde(default)]
    pub folder_sources: Vec<String>,
    #[serde(default)]
    pub property_index_enabled: bool,
    #[serde(default = "default_true")]
    pub index_journal_enabled: bool,
    #[serde(default = "default_folder_rescan_interval_secs")]
    pub folder_rescan_interval_secs: u64,
    /// Per-macro extension overrides for the quick-filter macros. A macro named here uses this
    /// `;`-separated list instead of its built-in one; the map stays empty by default.
    #[serde(default)]
    pub quick_filter_extensions: BTreeMap<String, String>,
    /// Process-local optimistic-concurrency revision of the in-memory configuration. It lives
    /// beside the document it versions (the engine holds both behind one lock), starts at 0, and
    /// advances by one on every applied change. It is never serialized into service.toml: after a
    /// service restart the revision starts again at 0 and clients re-read it before submitting.
    #[serde(skip)]
    pub revision: u64,
}

const MAX_QUICK_FILTER_EXTENSIONS: usize = 64;
const MAX_QUICK_FILTER_EXTENSION_LEN: usize = 24;

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            excluded_drives: Vec::new(),
            excluded_paths: default_excluded_paths(),
            content_excluded_paths: default_content_excluded_paths(),
            content_index_enabled: false,
            content_index_extensions: default_content_index_extensions(),
            content_index_max_bytes: default_content_index_max_bytes(),
            admin_only_query: false,
            folder_sources: Vec::new(),
            property_index_enabled: false,
            index_journal_enabled: true,
            folder_rescan_interval_secs: default_folder_rescan_interval_secs(),
            quick_filter_extensions: BTreeMap::new(),
            revision: 0,
        }
    }
}

impl ServiceConfig {
    /// Whether `drive` is excluded from every indexing and query path.
    pub fn is_drive_excluded(&self, drive: char) -> bool {
        self.excluded_drives
            .iter()
            .any(|&excluded| excluded.eq_ignore_ascii_case(&drive))
    }

    pub fn load<P: AsRef<Path>>(path: P) -> Result<Self, Box<dyn std::error::Error>> {
        let content = fs::read_to_string(path.as_ref())?;
        let cfg: ServiceConfig = toml::from_str(&content)?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.content_index_max_bytes > MAX_CONTENT_INDEX_MAX_BYTES {
            return Err(format!(
                "content_index_max_bytes must not exceed {MAX_CONTENT_INDEX_MAX_BYTES} bytes"
            ));
        }
        for (macro_name, extensions) in &self.quick_filter_extensions {
            if !QUICK_FILTER_MACRO_NAMES.contains(&macro_name.as_str()) {
                return Err(format!(
                    "quick_filter_extensions key `{macro_name}` is not a built-in macro; allowed: {}",
                    QUICK_FILTER_MACRO_NAMES.join(", ")
                ));
            }
            let segments: Vec<&str> = extensions.split(';').collect();
            let well_formed = !extensions.is_empty()
                && segments.len() <= MAX_QUICK_FILTER_EXTENSIONS
                && segments.iter().all(|segment| {
                    (1..=MAX_QUICK_FILTER_EXTENSION_LEN).contains(&segment.len())
                        && segment
                            .chars()
                            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
                });
            if !well_formed {
                return Err(format!(
                    "quick_filter_extensions[{macro_name}] must be up to {MAX_QUICK_FILTER_EXTENSIONS} `;`-separated lowercase alphanumeric extensions, each at most {MAX_QUICK_FILTER_EXTENSION_LEN} characters"
                ));
            }
        }
        Ok(())
    }

    pub fn load_or_default<P: AsRef<Path>>(path: P) -> Self {
        Self::load(path).unwrap_or_default()
    }

    pub fn save_atomic<P: AsRef<Path>>(&self, path: P) -> Result<(), std::io::Error> {
        let path = path.as_ref();
        let serialized = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        crate::persistence::atomic_write_bytes(path, serialized.as_bytes())
    }

    /// Writes the privileged service configuration (SPEC SET-02): the bytes land in a temporary
    /// file in the same directory, the temporary's descriptor is restricted to SYSTEM and
    /// Administrators while it is still temporary, and only then does it atomically replace the
    /// target, so `service.toml` never exists with new contents under an inherited,
    /// user-writable ACL that a standard account could edit before the service reads it.
    /// Enforcement covers the descriptor and owner of the temporary itself, so the replacement
    /// carries both and needs no post-replacement step that could fail after the new contents
    /// have landed. If the temporary enforcement is refused, the target is left untouched.
    pub fn save_atomic_secure<P: AsRef<Path>>(&self, path: P) -> Result<(), std::io::Error> {
        let path = path.as_ref();
        let serialized = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        crate::persistence::atomic_write_bytes_prepared(path, serialized.as_bytes(), |tmp| {
            crate::security::enforce_restricted_acl(tmp)
                .map_err(|err| std::io::Error::other(err.to_string()))
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_filter_extensions_validate_names_and_value_shapes() {
        let valid = ServiceConfig {
            quick_filter_extensions: BTreeMap::from([(
                "audio".to_string(),
                "mp3;opus".to_string(),
            )]),
            ..Default::default()
        };
        valid
            .validate()
            .expect("a known macro with well-formed extensions passes");

        let unknown = BTreeMap::from([("foo".to_string(), "mp3".to_string())]);
        let uppercase_key = BTreeMap::from([("AUDIO".to_string(), "mp3".to_string())]);
        let empty_value = BTreeMap::from([("audio".to_string(), String::new())]);
        let empty_segment = BTreeMap::from([("audio".to_string(), "mp3;;opus".to_string())]);
        let uppercase_extension = BTreeMap::from([("audio".to_string(), "MP3".to_string())]);
        for bad in [
            unknown,
            uppercase_key,
            empty_value,
            empty_segment,
            uppercase_extension,
        ] {
            let cfg = ServiceConfig {
                quick_filter_extensions: bad,
                ..Default::default()
            };
            assert!(
                cfg.validate().is_err(),
                "must reject {:?}",
                cfg.quick_filter_extensions
            );
        }
    }

    #[test]
    fn content_index_size_limit_accepts_the_boundary_and_rejects_larger_values() {
        let cfg = ServiceConfig {
            content_index_max_bytes: MAX_CONTENT_INDEX_MAX_BYTES,
            ..ServiceConfig::default()
        };
        assert!(cfg.validate().is_ok());
        let too_large = ServiceConfig {
            content_index_max_bytes: MAX_CONTENT_INDEX_MAX_BYTES + 1,
            ..cfg
        };
        assert!(too_large.validate().is_err());
    }

    #[test]
    fn test_service_config_load_and_error_handling() {
        let temp = tempfile::tempdir().unwrap();
        let valid_path = temp.path().join("service.toml");
        let invalid_path = temp.path().join("invalid.toml");
        let missing_path = temp.path().join("missing.toml");

        let cfg = ServiceConfig {
            admin_only_query: true,
            content_index_enabled: true,
            ..Default::default()
        };
        cfg.save_atomic(&valid_path).unwrap();

        let loaded = ServiceConfig::load(&valid_path).unwrap();
        assert!(loaded.admin_only_query);
        assert!(loaded.content_index_enabled);

        fs::write(&invalid_path, "invalid toml syntax [[[[").unwrap();
        assert!(ServiceConfig::load(&invalid_path).is_err());
        assert!(ServiceConfig::load(&missing_path).is_err());

        let def = ServiceConfig::load_or_default(&missing_path);
        assert!(!def.admin_only_query);

        std::thread::scope(|scope| {
            for idx in 0u32..6 {
                let path_ref = &valid_path;
                scope.spawn(move || {
                    let next = ServiceConfig {
                        admin_only_query: idx.is_multiple_of(2),
                        content_index_enabled: !idx.is_multiple_of(2),
                        ..Default::default()
                    };
                    next.save_atomic(path_ref).unwrap();
                });
            }
        });
        assert!(ServiceConfig::load(&valid_path).is_ok());
        let leftover_temps: Vec<_> = fs::read_dir(temp.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftover_temps.is_empty());
    }

    #[test]
    fn the_revision_is_process_local_and_never_enters_the_toml_document() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("service.toml");
        let cfg = ServiceConfig {
            revision: 41,
            ..Default::default()
        };
        let serialized = toml::to_string_pretty(&cfg).unwrap();
        assert!(
            !serialized.contains("revision"),
            "the revision must not be persisted: {serialized}"
        );

        cfg.save_atomic(&path).unwrap();
        let loaded = ServiceConfig::load(&path).unwrap();
        assert_eq!(loaded.revision, 0, "a loaded document starts at revision 0");

        fs::write(&path, "revision = 9\nadmin_only_query = true\n").unwrap();
        let tampered = ServiceConfig::load(&path).unwrap();
        assert_eq!(
            tampered.revision, 0,
            "a revision key in the document is not read back"
        );
        assert!(tampered.admin_only_query);
    }

    #[test]
    fn a_secure_write_replaces_only_restricted_contents_and_leaves_no_temporary() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("service.toml");
        fs::write(&path, "original = true\n").unwrap();

        let next = ServiceConfig {
            admin_only_query: true,
            ..Default::default()
        };
        match next.save_atomic_secure(&path) {
            Ok(()) => {
                #[cfg(windows)]
                {
                    let trust = crate::security::inspect_path_trust(&path)
                        .expect("inspect replaced config")
                        .expect("config exists");
                    assert!(
                        trust.acl_compliant && trust.owner_trusted,
                        "a replaced config must be restricted: {}",
                        trust.summary()
                    );
                }
                let loaded = ServiceConfig::load(&path).unwrap();
                assert!(loaded.admin_only_query);
            }
            Err(_) => {
                assert_eq!(
                    fs::read_to_string(&path).unwrap(),
                    "original = true\n",
                    "a refused secured write must not replace the existing file"
                );
            }
        }

        let leftover_temps: Vec<_> = fs::read_dir(temp.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftover_temps.is_empty(),
            "temporaries left: {leftover_temps:?}"
        );
    }
}

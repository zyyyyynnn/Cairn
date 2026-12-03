// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Client user preferences persistence in `%APPDATA%\Cairn\settings.toml` (SET-01, UI-02).
//!
//! ## Design notes
//! - `LANGUAGE_SYSTEM`, `LANGUAGE_ZH_CN` and `LANGUAGE_EN_US` are the only stored language values; the Settings menu, the startup selection and the persisted value all read them, so a third locale cannot be offered before the bundle can resolve it.
//! - `effective_language` passes any non-`system` value through unchanged: only supported locale codes are ever persisted.
//! - `system_language` reduces the Windows UI language to the two shipped locales; any non-Chinese language uses the English bundle rather than a half-translated third locale.
//! - `ColumnSettings` stores widths in `crate::app::COLUMN_WIDTH_STORAGE_UNIT`; load and save both convert through it, so the factor cancels while the shell's rem follows zoom.

use crate::table::columns::{OptionalColumn, TableColumn};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const LANGUAGE_SYSTEM: &str = "system";
pub const LANGUAGE_ZH_CN: &str = "zh-CN";
pub const LANGUAGE_EN_US: &str = "en-US";

pub const THEME_SYSTEM: &str = "system";
pub const THEME_LIGHT: &str = "light";
pub const THEME_DARK: &str = "dark";

pub const AUTOSTART_FLAG: &str = "--autostart";

#[cfg(windows)]
const AUTOSTART_RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const AUTOSTART_VALUE_NAME: &str = "Cairn";

fn default_language() -> String {
    LANGUAGE_SYSTEM.to_string()
}

fn default_theme() -> String {
    THEME_SYSTEM.to_string()
}

pub fn effective_language(choice: &str) -> String {
    if choice == LANGUAGE_SYSTEM {
        system_language().to_string()
    } else {
        choice.to_string()
    }
}

pub fn system_language() -> &'static str {
    cairn_ui::locale::system_language()
}

fn default_zoom_level() -> f32 {
    1.0
}

fn default_name_width() -> f32 {
    310.0
}

fn default_path_width() -> f32 {
    360.0
}

fn default_size_width() -> f32 {
    110.0
}

fn default_modified_width() -> f32 {
    160.0
}

fn default_sort_spec() -> String {
    "name-asc".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ColumnSettings {
    #[serde(default = "default_name_width")]
    pub name_width: f32,
    #[serde(default = "default_path_width")]
    pub path_width: f32,
    #[serde(default = "default_size_width")]
    pub size_width: f32,
    #[serde(default = "default_modified_width")]
    pub modified_width: f32,
    #[serde(default = "default_sort_spec")]
    pub sort_spec: String,
    #[serde(default = "default_true")]
    pub show_path: bool,
    #[serde(default = "default_true")]
    pub show_size: bool,
    #[serde(default = "default_true")]
    pub show_modified: bool,
    #[serde(default)]
    pub show_created: bool,
    #[serde(default)]
    pub show_length: bool,
    #[serde(default)]
    pub show_author: bool,
    #[serde(default)]
    pub show_tags: bool,
    #[serde(default)]
    pub show_dimensions: bool,
    #[serde(default)]
    pub show_framerate: bool,
}

impl ColumnSettings {
    pub fn is_column_shown(&self, col: TableColumn) -> bool {
        match col {
            TableColumn::Name => true,
            TableColumn::Path => self.show_path,
            TableColumn::Size => self.show_size,
            TableColumn::DateModified => self.show_modified,
            TableColumn::Optional(opt) => self.is_optional_shown(opt),
        }
    }

    pub fn set_column_shown(&mut self, col: TableColumn, shown: bool) {
        match col {
            TableColumn::Name => {}
            TableColumn::Path => self.show_path = shown,
            TableColumn::Size => self.show_size = shown,
            TableColumn::DateModified => self.show_modified = shown,
            TableColumn::Optional(opt) => self.set_optional_shown(opt, shown),
        }
    }

    pub fn is_optional_shown(&self, col: OptionalColumn) -> bool {
        match col {
            OptionalColumn::DateCreated => self.show_created,
            OptionalColumn::Length => self.show_length,
            OptionalColumn::Author => self.show_author,
            OptionalColumn::Tags => self.show_tags,
            OptionalColumn::Dimensions => self.show_dimensions,
            OptionalColumn::Framerate => self.show_framerate,
        }
    }

    pub fn set_optional_shown(&mut self, col: OptionalColumn, shown: bool) {
        match col {
            OptionalColumn::DateCreated => self.show_created = shown,
            OptionalColumn::Length => self.show_length = shown,
            OptionalColumn::Author => self.show_author = shown,
            OptionalColumn::Tags => self.show_tags = shown,
            OptionalColumn::Dimensions => self.show_dimensions = shown,
            OptionalColumn::Framerate => self.show_framerate = shown,
        }
    }
}

impl Default for ColumnSettings {
    fn default() -> Self {
        Self {
            name_width: default_name_width(),
            path_width: default_path_width(),
            size_width: default_size_width(),
            modified_width: default_modified_width(),
            sort_spec: default_sort_spec(),
            show_path: true,
            show_size: true,
            show_modified: true,
            show_created: false,
            show_length: false,
            show_author: false,
            show_tags: false,
            show_dimensions: false,
            show_framerate: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CloseAction {
    #[default]
    MinimizeToTray,
    Exit,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AppSettings {
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_zoom_level")]
    pub zoom_level: f32,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
    pub exclude_hidden: bool,
    #[serde(default)]
    pub exclude_system: bool,
    #[serde(default)]
    pub close_action: CloseAction,
    #[serde(default)]
    pub columns: ColumnSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            language: default_language(),
            theme: default_theme(),
            zoom_level: default_zoom_level(),
            autostart: false,
            exclude_hidden: false,
            exclude_system: false,
            close_action: CloseAction::MinimizeToTray,
            columns: ColumnSettings::default(),
        }
    }
}

pub fn default_settings_path() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("Cairn").join("settings.toml");
        }
    }
    if let Ok(userprofile) = std::env::var("USERPROFILE") {
        return PathBuf::from(userprofile)
            .join(".cairn")
            .join("settings.toml");
    }
    PathBuf::from("settings.toml")
}

fn autostart_command(exe: &Path) -> String {
    format!("\"{}\" {AUTOSTART_FLAG}", exe.to_string_lossy())
}

fn autostart_value_targets_exe(value: &str, exe: &Path) -> bool {
    let value = value.trim();
    let expected = autostart_command(exe);
    let quoted = expected
        .strip_suffix(AUTOSTART_FLAG)
        .map(str::trim_end)
        .unwrap_or(expected.as_str());
    value.eq_ignore_ascii_case(&exe.to_string_lossy())
        || value.eq_ignore_ascii_case(quoted)
        || value.eq_ignore_ascii_case(&expected)
}

#[cfg(windows)]
fn read_autostart_value() -> Option<String> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::{HSTRING, PCWSTR};

    let subkey = HSTRING::from(AUTOSTART_RUN_KEY);
    let value_name = HSTRING::from(AUTOSTART_VALUE_NAME);
    let mut buffer = [0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: `subkey` and `value_name` outlive the call; `buffer` provides the byte capacity
    // passed in `size`.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value_name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr() as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let length = (size as usize / 2).saturating_sub(1).min(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..length]))
}

#[cfg(windows)]
pub fn reconcile_autostart_entry() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(current) = read_autostart_value() else {
        return;
    };
    if autostart_value_targets_exe(&current, &exe)
        && current != autostart_command(&exe)
        && let Err(err) = set_autostart_registry(true)
    {
        tracing::warn!("failed to upgrade the autostart entry: {err}");
    }
}

#[cfg(windows)]
pub fn set_autostart_registry(enable: bool) -> Result<(), Box<dyn std::error::Error>> {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
        RegSetValueExW,
    };
    use windows::core::{HSTRING, PCWSTR};

    let subkey = HSTRING::from(AUTOSTART_RUN_KEY);
    let value_name = HSTRING::from(AUTOSTART_VALUE_NAME);
    let current_exe = enable.then(std::env::current_exe).transpose()?;

    // SAFETY: `subkey` and `value_name` outlive the calls, `wide` stays valid for
    // `RegSetValueExW`, and `hkey` is closed before returning.
    unsafe {
        let mut hkey = windows::Win32::System::Registry::HKEY::default();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if status.is_err() {
            return Err(format!("RegOpenKeyExW failed with code {status:?}").into());
        }

        if let Some(current_exe) = current_exe {
            let exe_str = autostart_command(&current_exe);
            let wide: Vec<u16> = exe_str.encode_utf16().chain(std::iter::once(0)).collect();

            let res = RegSetValueExW(
                hkey,
                PCWSTR(value_name.as_ptr()),
                None,
                REG_SZ,
                Some(std::slice::from_raw_parts(
                    wide.as_ptr() as *const u8,
                    wide.len() * 2,
                )),
            );
            let _ = RegCloseKey(hkey);
            if res.is_err() {
                return Err(format!("RegSetValueExW failed: {res:?}").into());
            }
        } else {
            let res = RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr()));
            let _ = RegCloseKey(hkey);
            if res != ERROR_SUCCESS && res != ERROR_FILE_NOT_FOUND {
                return Err(format!("RegDeleteValueW failed: {res:?}").into());
            }
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn set_autostart_registry(_enable: bool) -> Result<(), Box<dyn std::error::Error>> {
    Ok(())
}

impl AppSettings {
    pub fn is_dark(&self, system_dark: bool) -> bool {
        match self.theme.as_str() {
            THEME_DARK => true,
            THEME_LIGHT => false,
            _ => system_dark,
        }
    }

    pub fn effective_language(&self) -> String {
        effective_language(&self.language)
    }

    pub fn load() -> Self {
        let path = default_settings_path();
        Self::load_from_path(&path).unwrap_or_else(|err| {
            tracing::warn!(
                path = %path.display(),
                error = %err,
                "failed to load settings; falling back to defaults"
            );
            Self::default()
        })
    }

    pub fn load_from_path(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = fs::read_to_string(path)?;
        let settings = toml::from_str(&content)?;
        Ok(settings)
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = default_settings_path();
        self.save_to_path(&path)
    }

    pub fn save_to_path(&self, path: &Path) -> std::io::Result<()> {
        use std::io::Write as _;
        use std::sync::atomic::{AtomicU64, Ordering};

        static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let toml_str =
            toml::to_string_pretty(self).map_err(|e| std::io::Error::other(e.to_string()))?;

        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("settings.toml");

        let temp_path = loop {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!("{file_name}.{}.{seq}.tmp", std::process::id()));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(mut file) => {
                    let write_res = (|| -> std::io::Result<()> {
                        file.write_all(toml_str.as_bytes())?;
                        file.flush()?;
                        file.sync_all()
                    })();
                    drop(file);
                    if let Err(err) = write_res {
                        let _ = fs::remove_file(&candidate);
                        return Err(err);
                    }
                    break candidate;
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        };

        if let Err(err) = crate::shell::os::atomic_replace_file(&temp_path, path) {
            let _ = fs::remove_file(&temp_path);
            return Err(err);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_empty_toml_keep_compatible_settings() {
        use crate::table::columns::OptionalColumn;

        let default_settings = AppSettings::default();
        assert_eq!(default_settings.language, LANGUAGE_SYSTEM);
        assert_eq!(default_settings.theme, THEME_SYSTEM);
        assert_eq!(default_settings.zoom_level, 1.0);
        assert!(!default_settings.autostart);
        assert!(!default_settings.exclude_hidden);
        assert!(!default_settings.exclude_system);
        assert_eq!(default_settings.columns.name_width, 310.0);
        assert_eq!(default_settings.columns.sort_spec, "name-asc");
        for col in OptionalColumn::ALL {
            assert!(!default_settings.columns.is_optional_shown(col));
        }

        let legacy: AppSettings = toml::from_str("").unwrap();
        assert_eq!(legacy, default_settings);
    }

    #[test]
    fn save_and_load_roundtrips_all_custom_fields() {
        use crate::table::columns::OptionalColumn;

        let dir = tempfile::tempdir().unwrap();
        let settings_path = dir.path().join("Cairn").join("settings.toml");

        let mut custom_settings = AppSettings {
            language: "en-US".to_string(),
            theme: "dark".to_string(),
            zoom_level: 1.25,
            autostart: true,
            exclude_hidden: true,
            exclude_system: true,
            close_action: CloseAction::Exit,
            columns: ColumnSettings {
                name_width: 350.0,
                sort_spec: "size-desc,name-asc".to_string(),
                ..Default::default()
            },
        };
        for col in OptionalColumn::ALL {
            custom_settings.columns.set_optional_shown(col, true);
        }

        custom_settings.save_to_path(&settings_path).unwrap();

        let loaded = AppSettings::load_from_path(&settings_path).unwrap();
        assert_eq!(loaded, custom_settings);
        for col in OptionalColumn::ALL {
            assert!(loaded.columns.is_optional_shown(col));
        }
    }

    #[test]
    fn autostart_entry_quotes_the_exe_and_requests_a_hidden_start() {
        assert_eq!(
            autostart_command(Path::new(r"C:\Program Files\Cairn\Cairn.exe")),
            r#""C:\Program Files\Cairn\Cairn.exe" --autostart"#
        );
    }

    #[test]
    fn legacy_autostart_values_are_recognized_for_reconciliation() {
        let exe = Path::new(r"C:\Program Files\Cairn\Cairn.exe");
        assert!(autostart_value_targets_exe(
            r"C:\Program Files\Cairn\Cairn.exe",
            exe
        ));
        assert!(autostart_value_targets_exe(
            r#""C:\Program Files\Cairn\Cairn.exe""#,
            exe
        ));
        assert!(autostart_value_targets_exe(
            r#""C:\Program Files\Cairn\Cairn.exe" --autostart"#,
            exe
        ));
        assert!(!autostart_value_targets_exe(
            r"C:\Program Files\Other\Cairn.exe",
            exe
        ));
        assert!(autostart_value_targets_exe(
            r"  c:\program files\cairn\cairn.exe  ",
            exe
        ));
        assert!(autostart_value_targets_exe(
            r#""C:\PROGRAM FILES\CAIRN\CAIRN.EXE" --AUTOSTART"#,
            exe
        ));
    }

    #[test]
    fn close_action_defaults_to_tray_and_roundtrips_the_exit_choice() {
        assert_eq!(
            AppSettings::default().close_action,
            CloseAction::MinimizeToTray
        );
        let legacy: AppSettings = toml::from_str("").unwrap();
        assert_eq!(legacy.close_action, CloseAction::MinimizeToTray);

        let settings = AppSettings {
            close_action: CloseAction::Exit,
            ..AppSettings::default()
        };
        let encoded = toml::to_string(&settings).unwrap();
        assert!(encoded.contains("close_action = \"exit\""));
        assert_eq!(
            toml::from_str::<AppSettings>(&encoded)
                .unwrap()
                .close_action,
            CloseAction::Exit
        );
    }

    #[test]
    fn the_system_theme_follows_the_os_and_explicit_choices_pin_the_palette() {
        let mut settings = AppSettings::default();
        assert!(!settings.is_dark(false));
        assert!(settings.is_dark(true));

        settings.theme = THEME_LIGHT.to_string();
        assert!(!settings.is_dark(true));

        settings.theme = THEME_DARK.to_string();
        assert!(settings.is_dark(false));
    }

    #[test]
    fn a_system_language_resolves_to_a_bundle_the_app_ships() {
        let resolved = effective_language(LANGUAGE_SYSTEM);
        assert!(
            resolved == LANGUAGE_ZH_CN || resolved == LANGUAGE_EN_US,
            "system language resolved to an unsupported locale: {resolved}"
        );
        assert_eq!(effective_language(LANGUAGE_EN_US), LANGUAGE_EN_US);
        assert_eq!(effective_language(LANGUAGE_ZH_CN), LANGUAGE_ZH_CN);
    }

    #[test]
    fn test_settings_missing_or_invalid_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let invalid_path = dir.path().join("invalid.toml");
        fs::write(&invalid_path, "invalid toml syntax [[[[").unwrap();

        assert!(AppSettings::load_from_path(&invalid_path).is_err());

        let non_existent = dir.path().join("missing.toml");
        let fallback = AppSettings::load_from_path(&non_existent).unwrap();
        assert_eq!(fallback, AppSettings::default());
    }

    #[test]
    fn base_columns_default_visible_and_name_stays_locked() {
        use crate::table::columns::TableColumn;

        let mut cols = ColumnSettings::default();
        assert!(cols.show_path);
        assert!(cols.show_size);
        assert!(cols.show_modified);
        assert!(cols.is_column_shown(TableColumn::Name));
        assert!(cols.is_column_shown(TableColumn::Path));
        assert!(cols.is_column_shown(TableColumn::Size));
        assert!(cols.is_column_shown(TableColumn::DateModified));

        cols.set_column_shown(TableColumn::Name, false);
        assert!(cols.is_column_shown(TableColumn::Name));

        cols.set_column_shown(TableColumn::Path, false);
        assert!(!cols.show_path);
        assert!(!cols.is_column_shown(TableColumn::Path));

        let parsed: ColumnSettings = toml::from_str("").unwrap();
        assert!(parsed.show_path && parsed.show_size && parsed.show_modified);
    }

    #[test]
    fn repeated_atomic_saves_leave_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        for zoom in [0.9f32, 1.0, 1.1] {
            let settings = AppSettings {
                zoom_level: zoom,
                ..AppSettings::default()
            };
            settings.save_to_path(&path).unwrap();
        }
        let loaded = AppSettings::load_from_path(&path).unwrap();
        assert_eq!(loaded.zoom_level, 1.1);
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
    }
}

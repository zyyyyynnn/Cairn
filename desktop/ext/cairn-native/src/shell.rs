// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use cairn_desktop::{os, rename};
use nsh_core::prelude::*;
use std::path::Path;

/// Explorer commands acting on the selected search result.
#[module]
pub struct Shell;

fn shell_outcome(
    language: &str,
    result: Result<(), os::BinOperationError>,
) -> Result<bool, String> {
    match result {
        Ok(()) => Ok(true),
        Err(os::BinOperationError::Cancelled) => Ok(false),
        Err(os::BinOperationError::Failed { kind, items, .. }) => {
            Err(super::locale::file_error(language, kind, &items))
        }
    }
}

#[module]
impl Shell {
    /// Requests an explicit service start. Cancelling the UAC prompt leaves the window open.
    pub async fn start_service() -> Result<bool, String> {
        if !cfg!(feature = "application") {
            return Err("Service control requires Cairn.exe".into());
        }
        match tokio::task::spawn_blocking(cairn_desktop::service::start)
            .await
            .map_err(|error| error.to_string())?
        {
            Ok(()) => Ok(true),
            Err(cairn_desktop::elevation::ElevationError::Cancelled) => Ok(false),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Moves every listed path to the Recycle Bin in one shell operation.
    pub async fn trash(paths: Vec<String>, language: String) -> Result<bool, String> {
        let owner = os::active_window_handle();
        tokio::task::spawn_blocking(move || {
            shell_outcome(&language, os::delete_to_recycle_bin(&paths, owner))
        })
        .await
        .map_err(|err| err.to_string())?
    }

    /// Prompts for a folder on a Windows shell STA.
    pub async fn pick_folder(title: String) -> Result<Option<String>, String> {
        let owner = os::active_window_handle();
        tokio::task::spawn_blocking(move || {
            os::pick_folder(&title, owner).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Opens the selected file or folder using its registered handler.
    pub async fn open(path: String, language: String) -> Result<(), String> {
        tokio::task::spawn_blocking(move || {
            os::open_file(&path).map_err(|error| super::locale::open_message(&language, &error))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    /// Opens the parent directory and selects the item.
    pub async fn reveal(path: String) -> Result<(), String> {
        tokio::task::spawn_blocking(move || {
            os::open_folder_and_select(&path).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Opens the native properties sheet.
    pub async fn properties(path: String) -> Result<(), String> {
        tokio::task::spawn_blocking(move || {
            os::show_properties_dialog(&path).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Applies a filename edit. A Windows dismissal leaves the original name in place.
    pub async fn rename(path: String, proposed: String, language: String) -> Result<bool, String> {
        tokio::task::spawn_blocking(move || {
            let path = Path::new(&path);
            let current = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| {
                    super::locale::rename_message(&language, &rename::RenameError::Empty)
                })?;
            match rename::validate_name(current, &proposed)
                .and_then(|name| os::rename_path(path, &name))
            {
                Ok(()) => Ok(true),
                Err(rename::RenameError::Cancelled) => Ok(false),
                Err(reason) => Err(super::locale::rename_message(&language, &reason)),
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Puts Unicode text on the Windows clipboard.
    pub fn copy_text(text: String) -> Result<(), String> {
        os::set_clipboard_text(&text).map_err(|err| err.to_string())
    }
}

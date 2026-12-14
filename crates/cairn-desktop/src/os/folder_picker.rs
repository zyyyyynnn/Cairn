// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::{ComApartment, hresult_is_cancelled, owner_hwnd, shell_string};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    SIGDN_FILESYSPATH,
};
use windows::core::HSTRING;

/// Selects one filesystem folder, returning an empty selection on user dismissal.
pub fn pick_folder(title: &str, owner: isize) -> windows::core::Result<Option<String>> {
    let _apartment = ComApartment::enter();
    // SAFETY: the dialog and its returned item belong to this apartment for the duration of the call.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(
            dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST,
        )?;
        dialog.SetTitle(&HSTRING::from(title))?;
        if let Err(error) = dialog.Show(Some(owner_hwnd(owner))) {
            return if hresult_is_cancelled(error.code()) {
                Ok(None)
            } else {
                Err(error)
            };
        }
        Ok(Some(shell_string(
            dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?,
        )))
    }
}

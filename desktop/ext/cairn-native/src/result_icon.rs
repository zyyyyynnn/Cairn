// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use cairn_core::FileKind;
use cairn_desktop::results::row_file_kind;
use nsh_core::prelude::*;

#[derive(Debug, Default, Clone, Copy, PartialEq, PropEnum)]
pub enum ResultIcon {
    Folder,
    Cpu,
    FileCog,
    AppWindow,
    FileBox,
    FileText,
    Presentation,
    FileSpreadsheet,
    FileCode,
    FileBraces,
    FileTerminal,
    FileArchive,
    Disc,
    FileImage,
    Palette,
    FileVideoCamera,
    FileMusic,
    FileType,
    Database,
    FileSymlink,
    Logs,
    #[default]
    File,
}

impl ResultIcon {
    pub(crate) fn resolve(name: &str, extension: &str, directory: bool) -> Self {
        if directory {
            return Self::Folder;
        }
        match row_file_kind(name, extension) {
            FileKind::Driver => Self::Cpu,
            FileKind::SystemFile => Self::FileCog,
            FileKind::Application => Self::AppWindow,
            FileKind::Installer => Self::FileBox,
            FileKind::Library => Self::FileCog,
            FileKind::Document => Self::FileText,
            FileKind::Presentation => Self::Presentation,
            FileKind::Spreadsheet => Self::FileSpreadsheet,
            FileKind::SourceCode => Self::FileCode,
            FileKind::Config => Self::FileBraces,
            FileKind::Script => Self::FileTerminal,
            FileKind::Archive => Self::FileArchive,
            FileKind::DiscImage => Self::Disc,
            FileKind::Image => Self::FileImage,
            FileKind::Design => Self::Palette,
            FileKind::Video => Self::FileVideoCamera,
            FileKind::Audio => Self::FileMusic,
            FileKind::Font => Self::FileType,
            FileKind::Database => Self::Database,
            FileKind::Shortcut => Self::FileSymlink,
            FileKind::Log => Self::Logs,
            FileKind::Other => Self::File,
        }
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Scoped SVG asset source combining GPUI Kit component defaults with only the additional
//! icons referenced by `CairnApp`.

use std::borrow::Cow;

use gpui_kit::assets::{Assets, icon_assets};
use gpui_kit::gpui::{AssetSource, Result, SharedString};

pub(crate) const RADIO_DOT_ICON_PATH: &str = "icons/cairn-radio-dot.svg";
const RADIO_DOT_SVG: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="5" fill="currentColor"/></svg>"#;

icon_assets!(
    CairnExtraIcons,
    [
        AppWindow,
        Database,
        Disc,
        Download,
        FileArchive,
        FileBox,
        FileBraces,
        FileCode,
        FileCog,
        FileImage,
        FileMusic,
        FileSpreadsheet,
        FileSymlink,
        FileTerminal,
        FileType,
        FileVideoCamera,
        FolderCog,
        FolderX,
        Logs,
        Presentation,
        Recycle,
        RotateCcw,
        Timer,
        X,
    ]
);

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct CairnAssets;

impl AssetSource for CairnAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == RADIO_DOT_ICON_PATH {
            return Ok(Some(Cow::Borrowed(RADIO_DOT_SVG)));
        }
        if let Some(bytes) = CairnExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut names = Assets.list(path)?;
        names.extend(CairnExtraIcons.list(path)?);
        if path.is_empty() || path == "icons" {
            names.push(RADIO_DOT_ICON_PATH.into());
        }
        names.sort();
        names.dedup();
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::CairnAssets;
    use gpui_kit::gpui::AssetSource as _;

    #[test]
    fn bundled_icons_are_valid_svg() {
        let paths = CairnAssets.list("icons").expect("list bundled icons");
        assert!(!paths.is_empty());
        for path in paths {
            let bytes = CairnAssets
                .load(path.as_ref())
                .unwrap_or_else(|err| panic!("failed to load {path}: {err}"))
                .unwrap_or_else(|| panic!("missing icon asset {path}"));
            let text = std::str::from_utf8(&bytes)
                .unwrap_or_else(|err| panic!("non-UTF8 svg for {path}: {err}"));
            assert!(text.contains("<svg"), "{path} is not an SVG document");
        }
        use gpui_kit::assets::IconName;

        for icon in [
            IconName::AppWindow,
            IconName::Database,
            IconName::Disc,
            IconName::Download,
            IconName::FileArchive,
            IconName::FileBox,
            IconName::FileBraces,
            IconName::FileCode,
            IconName::FileCog,
            IconName::FileImage,
            IconName::FileMusic,
            IconName::FileSpreadsheet,
            IconName::FileSymlink,
            IconName::FileTerminal,
            IconName::FileType,
            IconName::FileVideoCamera,
            IconName::FolderCog,
            IconName::FolderX,
            IconName::Logs,
            IconName::Presentation,
            IconName::Recycle,
            IconName::RotateCcw,
            IconName::Timer,
            IconName::X,
        ] {
            let path = icon.path();
            let bytes = CairnAssets
                .load(path.as_ref())
                .unwrap_or_else(|err| panic!("failed to load {icon:?} ({path}): {err}"))
                .unwrap_or_else(|| panic!("missing icon asset {icon:?} ({path})"));
            assert!(
                std::str::from_utf8(&bytes).is_ok_and(|text| text.contains("<svg")),
                "icon asset {icon:?} ({path}) is not an SVG document"
            );
        }
        let radio = CairnAssets
            .load(super::RADIO_DOT_ICON_PATH)
            .expect("radio dot query")
            .expect("radio dot asset");
        assert!(
            std::str::from_utf8(&radio).is_ok_and(|text| text.contains("<circle")),
            "radio dot is not a circle"
        );
    }
}

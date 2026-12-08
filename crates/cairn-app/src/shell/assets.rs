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
    use super::{CairnAssets, CairnExtraIcons};
    use gpui_kit::assets::IconName;
    use gpui_kit::gpui::AssetSource as _;

    fn collect_rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read src dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    fn extract_icon_variants_from_code(source: &str) -> Vec<String> {
        struct IconRefCollector {
            variants: Vec<String>,
        }

        impl syn::visit::Visit<'_> for IconRefCollector {
            fn visit_path(&mut self, path: &syn::Path) {
                let mut reversed = path.segments.iter().rev();
                if let (Some(variant), Some(owner)) = (reversed.next(), reversed.next()) {
                    let owner = owner.ident.to_string();
                    let variant = variant.ident.to_string();
                    if (owner == "IconName" || owner == "AssetIconName")
                        && variant != "ALL"
                        && variant
                            .chars()
                            .next()
                            .is_some_and(|ch| ch.is_ascii_uppercase())
                    {
                        self.variants.push(variant);
                    }
                }
                syn::visit::visit_path(self, path);
            }
        }

        let file = syn::parse_file(source).expect("source under src parses");
        let mut collector = IconRefCollector {
            variants: Vec::new(),
        };
        syn::visit::Visit::visit_file(&mut collector, &file);
        collector.variants
    }

    #[test]
    fn every_referenced_icon_in_cairn_app_resolves_as_valid_svg() {
        let by_name: std::collections::HashMap<String, IconName> = IconName::ALL
            .iter()
            .copied()
            .map(|icon| (format!("{icon:?}"), icon))
            .collect();

        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs_files(&src_dir, &mut files);
        files.sort();

        let mut referenced = std::collections::BTreeSet::new();
        for file in files {
            if file.file_name().and_then(|name| name.to_str()) == Some("assets.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&file)
                .unwrap_or_else(|err| panic!("failed to read {}: {err}", file.display()));
            for variant in extract_icon_variants_from_code(&text) {
                referenced.insert((variant, file.display().to_string()));
            }
        }

        assert!(
            !referenced.is_empty(),
            "expected IconName references under {}",
            src_dir.display()
        );
        let mut referenced_paths = std::collections::BTreeSet::new();
        for (variant, file) in referenced {
            let icon = by_name
                .get(&variant)
                .unwrap_or_else(|| panic!("unknown icon variant `{variant}` referenced in {file}"));
            let path = icon.path();
            referenced_paths.insert(path.to_string());
            let bytes = CairnAssets
                .load(path.as_ref())
                .unwrap_or_else(|err| {
                    panic!("failed to load {variant} ({path}) referenced in {file}: {err}")
                })
                .unwrap_or_else(|| {
                    panic!("missing icon asset {variant} ({path}) referenced in {file}")
                });
            let text = std::str::from_utf8(&bytes)
                .unwrap_or_else(|err| panic!("non-UTF8 svg for {variant}: {err}"));
            assert!(
                text.contains("<svg"),
                "asset {variant} ({path}) referenced in {file} is not an SVG document"
            );
        }

        for extra_path in CairnExtraIcons.list("icons").expect("list extra icons") {
            assert!(
                referenced_paths.contains(extra_path.as_ref()),
                "CairnExtraIcons contains unreferenced icon asset `{extra_path}`"
            );
        }
    }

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

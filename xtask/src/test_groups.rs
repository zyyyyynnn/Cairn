// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use clap::ValueEnum;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum Group {
    Engine,
    Service,
    Tooling,
    Desktop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum Suite {
    Engine,
    Desktop,
}

impl Suite {
    pub(crate) fn groups(self) -> &'static [Group] {
        match self {
            Self::Engine => &[Group::Engine, Group::Service, Group::Tooling],
            Self::Desktop => &[Group::Desktop],
        }
    }

    pub(crate) fn packages(self) -> Vec<String> {
        self.groups()
            .iter()
            .flat_map(|g| g.packages())
            .map(|s| (*s).to_owned())
            .collect()
    }

    pub(crate) fn args(self) -> Vec<&'static str> {
        self.groups()
            .iter()
            .flat_map(|group| group.args())
            .collect()
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Engine => "engine",
            Self::Desktop => "desktop",
        }
    }
}

impl Group {
    fn packages(self) -> &'static [&'static str] {
        match self {
            Self::Engine => &[
                "cairn-protocol",
                "cairn-core",
                "cairn-ntfs",
                "cairn-content",
                "cairn-client",
                "cairn-worker",
            ],
            Self::Service => &["cairn-service", "cairn-cli"],
            Self::Tooling => &["xtask"],
            Self::Desktop => &[
                "cairn-product",
                "cairn-i18n",
                "cairn-desktop",
                "cairn-native",
                "cairn-maintenance",
                "cairn-host",
                "cairn-setup",
                "cairn-app",
                "nsh-icon",
                "cairn-setup-bin",
                "cairn-install-guard",
            ],
        }
    }

    pub(crate) fn args(self) -> Vec<&'static str> {
        let mut args: Vec<_> = self
            .packages()
            .iter()
            .flat_map(|&pkg| ["-p", pkg])
            .collect();
        match self {
            Self::Tooling => args.extend(["--all-features"]),
            Self::Desktop => args.extend(["--features", "cairn-setup/setup-preview"]),
            Self::Engine | Self::Service => {}
        }
        args
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;
    #[test]
    fn every_workspace_package_belongs_to_one_group() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let expected: BTreeSet<_> = xtask::versioning::workspace_members(root)
            .unwrap()
            .into_iter()
            .map(|p| {
                let doc = std::fs::read_to_string(p)
                    .unwrap()
                    .parse::<toml::Table>()
                    .unwrap();
                doc["package"]["name"].as_str().unwrap().to_owned()
            })
            .collect();
        let mut seen = BTreeSet::new();
        for group in [Suite::Engine, Suite::Desktop]
            .into_iter()
            .flat_map(Suite::groups)
        {
            for &name in group.packages() {
                assert!(seen.insert(name.to_owned()), "duplicate package {name}");
            }
        }
        assert_eq!(expected, seen);
    }
}

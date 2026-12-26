// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use toml::Spanned;
use xtask::versioning::{msi_version, read_toml, workspace_members};

#[derive(Deserialize)]
struct Manifest {
    workspace: Workspace,
}

#[derive(Deserialize)]
struct Workspace {
    package: Product,
}

#[derive(Deserialize)]
struct Product {
    version: Spanned<String>,
}

#[derive(Deserialize)]
struct Lockfile {
    package: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    version: Spanned<String>,
    source: Option<String>,
}

pub(crate) fn sync(root: &Path, next: &str) -> Result<(), String> {
    msi_version(next)?;
    let manifest = root.join("Cargo.toml");
    let mut text = fs::read_to_string(&manifest).map_err(|err| err.to_string())?;
    let current = toml::from_str::<Manifest>(&text)
        .map_err(|err| err.to_string())?
        .workspace
        .package
        .version;
    let mut members = BTreeSet::new();
    for path in workspace_members(root)? {
        let member = read_toml(&path)?;
        if let Some(name) = xtask::versioning::product_member(&member)
            .map_err(|err| format!("{}: {err}", path.display()))?
        {
            members.insert(name.to_owned());
        }
    }

    let replacement = format!("\"{next}\"");
    let mut updates = Vec::new();
    for name in ["Cargo.lock", "xtask/nsh.lock"] {
        let path = root.join(name);
        let mut data = fs::read_to_string(&path).map_err(|err| format!("{name}: {err}"))?;
        let lock: Lockfile = toml::from_str(&data).map_err(|err| format!("{name}: {err}"))?;
        let mut matched = 0;
        for pkg in lock.package.into_iter().rev() {
            if pkg.source.is_some() || !members.contains(&pkg.name) {
                continue;
            }
            if pkg.version.get_ref() != current.get_ref() {
                return Err(format!(
                    "{name}: {} is at {}, expected {}",
                    pkg.name,
                    pkg.version.get_ref(),
                    current.get_ref()
                ));
            }
            data.replace_range(pkg.version.span(), &replacement);
            matched += 1;
        }
        if matched == 0 {
            return Err(format!("{name}: no workspace packages found"));
        }
        updates.push((path, data));
    }
    text.replace_range(current.span(), &replacement);
    updates.push((manifest, text));
    for (path, contents) in updates {
        fs::write(&path, contents).map_err(|err| format!("{}: {err}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_updates_local_members_in_both_graphs_and_preserves_other_records() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("xtask")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"xtask\", \"internal\"]\n[workspace.package]\nversion = \"1.2.9\"\n",
        )
        .unwrap();
        fs::write(
            root.join("xtask/Cargo.toml"),
            "[package]\nname = \"runner\"\nversion.workspace = true\n",
        )
        .unwrap();
        fs::create_dir(root.join("internal")).unwrap();
        fs::write(
            root.join("internal/Cargo.toml"),
            "[package]\nname = \"internal\"\npublish.workspace = true\n",
        )
        .unwrap();
        let internal = "[[package]]\nname = \"internal\"\nversion = \"0.0.0\"\n";
        let local = "[[package]]\nname = \"runner\"\nversion = \"1.2.9\"\n";
        let external =
            format!("{local}source = \"registry+https://github.com/rust-lang/crates.io-index\"\n");
        let generated = "[[package]]\nname = \"generated-host\"\nversion = \"0.0.0\"\n";
        let root_lock = root.join("Cargo.lock");
        let nsh_lock = root.join("xtask/nsh.lock");
        fs::write(&root_lock, format!("{local}{external}{internal}")).unwrap();
        fs::write(&nsh_lock, format!("{generated}{local}{internal}")).unwrap();

        for _ in 0..2 {
            sync(root, "1.2.10").unwrap();
        }
        let updated = local.replace("1.2.9", "1.2.10");
        assert_eq!(
            fs::read_to_string(&root_lock).unwrap(),
            format!("{updated}{external}{internal}")
        );
        assert_eq!(
            fs::read_to_string(&nsh_lock).unwrap(),
            format!("{generated}{updated}{internal}")
        );

        fs::write(&nsh_lock, local).unwrap();
        let error = sync(root, "1.2.11").unwrap_err();
        assert!(error.contains("xtask/nsh.lock: runner"), "{error}");
        assert_eq!(
            fs::read_to_string(root_lock).unwrap(),
            format!("{updated}{external}{internal}")
        );
        assert_eq!(
            read_toml(&root.join("Cargo.toml")).unwrap()["workspace"]["package"]["version"]
                .as_str(),
            Some("1.2.10")
        );
    }
}

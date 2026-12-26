// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::path::Path;
use std::process::Command;

const REQUEST: &str = "CAIRN_NSH_CARGO";

pub(crate) fn prepare(root: &Path, project: &str) -> Result<(), String> {
    let workspace = root.join("desktop/.nsh").join(project);
    let lock = workspace.join("Cargo.lock");
    let source = root.join("xtask/nsh.lock");
    let pinned = std::fs::read(&source).map_err(|e| format!("{}: {e}", source.display()))?;
    if std::fs::read(&lock).is_ok_and(|current| current == pinned) {
        return Ok(());
    }
    std::fs::create_dir_all(&workspace).map_err(|e| e.to_string())?;
    std::fs::write(&lock, pinned).map_err(|e| format!("pin {}: {e}", lock.display()))
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub(crate) enum Hosts {
    Headless,
    Windows,
    All,
}

impl Hosts {
    pub(crate) fn configure(self, command: &mut Command) -> Result<(), String> {
        use clap::ValueEnum;
        route(
            command,
            self.to_possible_value().unwrap().get_name().as_ref(),
        )
    }

    fn targets(self) -> &'static [&'static str] {
        match self {
            Self::Headless => &["describe", "test"],
            Self::Windows => &["describe", "windows-host"],
            Self::All => &["describe", "test", "windows-host"],
        }
    }
}

fn route(command: &mut Command, role: &std::ffi::OsStr) -> Result<(), String> {
    command
        .env("CARGO", std::env::current_exe().map_err(|e| e.to_string())?)
        .env(REQUEST, role)
        .env_remove("CARGO_TARGET_DIR");
    Ok(())
}

pub(crate) fn check(workspace: &Path) -> Result<(), String> {
    let desktop = workspace.join("desktop");
    prepare(workspace, "rust-describe")?;
    let targets = xtask::target_dir(workspace).join("bindings");
    let mut check = Command::new("nsh");
    route(&mut check, targets.as_os_str())?;
    check.current_dir(&desktop).arg("check");
    crate::run(&mut check)
}

pub(crate) fn run_cargo_request() -> Option<std::process::ExitCode> {
    use std::process::ExitCode;
    let role = std::env::var_os(REQUEST)?;
    Some(match dispatch(&role) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("NSH build failed: {err}");
            ExitCode::FAILURE
        }
    })
}

fn dispatch(role: &std::ffi::OsStr) -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut forge = Command::new("forge");
    forge.env_remove(REQUEST).env("CARGO", "forge");
    crate::forge_env::configure_dev(&mut forge)?;
    match args.first().and_then(|arg| arg.to_str()) {
        Some("check") if Path::new(role).is_absolute() => {
            forge.env("CARGO_TARGET_DIR", Path::new(role));
            if let Some((workspace, unified)) = unified_extension_check(&args)? {
                forge.current_dir(workspace).args(unified);
            } else {
                forge.args(&args).arg("--locked");
            }
        }
        Some("build") => {
            forge.args(&args).arg("--locked");
            if !Path::new(role).is_absolute() {
                use clap::ValueEnum;
                let hosts =
                    Hosts::from_str(role.to_str().ok_or("invalid NSH host selection")?, false)?;
                for package in companions(hosts, &args) {
                    forge.arg("-p").arg(package);
                }
            }
        }
        _ => {
            forge.args(&args);
        }
    }
    crate::run(&mut forge)
}

fn unified_extension_check(
    args: &[std::ffi::OsString],
) -> Result<Option<(std::path::PathBuf, Vec<std::ffi::OsString>)>, String> {
    let Some(pos) = args.iter().position(|arg| arg == "--manifest-path") else {
        return Ok(None);
    };
    let Some(manifest) = args.get(pos + 1).map(Path::new) else {
        return Ok(None);
    };
    let Some(ext_root) = manifest.parent().and_then(Path::parent) else {
        return Ok(None);
    };
    if ext_root.file_name() != Some(std::ffi::OsStr::new("ext")) {
        return Ok(None);
    }
    let Some(workspace) = ext_root.parent().and_then(Path::parent) else {
        return Ok(None);
    };
    if !workspace.join("Cargo.toml").is_file() {
        return Ok(None);
    }
    let mut packages = Vec::new();
    for entry in std::fs::read_dir(ext_root).map_err(|e| format!("{}: {e}", ext_root.display()))? {
        let entry = entry.map_err(|e| format!("{}: {e}", ext_root.display()))?;
        let cargo_toml = entry.path().join("Cargo.toml");
        if !cargo_toml.is_file() {
            continue;
        }
        let text = std::fs::read_to_string(&cargo_toml)
            .map_err(|e| format!("{}: {e}", cargo_toml.display()))?;
        let table: toml::Table = text
            .parse()
            .map_err(|e| format!("{}: {e}", cargo_toml.display()))?;
        if let Some(name) = table
            .get("package")
            .and_then(toml::Value::as_table)
            .and_then(|pkg| pkg.get("name"))
            .and_then(toml::Value::as_str)
        {
            packages.push(name.to_owned());
        }
    }
    if packages.is_empty() {
        return Ok(None);
    }
    packages.sort();
    let mut rewritten = Vec::with_capacity(args.len() + packages.len() * 2 + 1);
    let mut idx = 0;
    while idx < args.len() {
        if idx == pos {
            idx += 2;
            continue;
        }
        rewritten.push(args[idx].clone());
        idx += 1;
    }
    rewritten.push("--locked".into());
    for package in packages {
        rewritten.push("-p".into());
        rewritten.push(package.into());
    }
    Ok(Some((workspace.to_path_buf(), rewritten)))
}

fn companions(hosts: Hosts, args: &[std::ffi::OsString]) -> Vec<String> {
    let package = args
        .windows(2)
        .find(|pair| pair[0] == "-p")
        .and_then(|pair| pair[1].to_str());
    let Some(name) = package.filter(|name| args[0] == "build" && name.starts_with("nsh-app-"))
    else {
        return Vec::new();
    };
    let targets = hosts.targets();
    for &target in targets {
        if let Some(prefix) = name.strip_suffix(&format!("-{target}")) {
            return targets
                .iter()
                .copied()
                .filter(|other| *other != target)
                .map(|other| format!("{prefix}-{other}"))
                .collect();
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    #[test]
    fn preparation_uses_the_current_checkout_lock_across_version_changes() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        std::fs::create_dir(root.join("xtask")).unwrap();
        for lock in ["before", "after"] {
            std::fs::write(root.join("xtask/nsh.lock"), lock).unwrap();
            for project in ["rust", "rust-describe"] {
                super::prepare(root, project).unwrap();
                let file = root.join("desktop/.nsh").join(project).join("Cargo.lock");
                assert_eq!(std::fs::read_to_string(file).unwrap(), lock);
            }
        }
    }

    #[test]
    fn shared_hosts_keep_one_feature_graph_for_every_nsh_request() {
        use super::Hosts;
        let select = |command: &str| {
            let args: Vec<_> = command.split_whitespace().map(Into::into).collect();
            super::companions(Hosts::All, &args)
        };
        for (hosts, target) in [(Hosts::Headless, "test"), (Hosts::Windows, "windows-host")] {
            let args = ["build", "-p", "nsh-app-x-describe"].map(Into::into);
            assert_eq!(
                super::companions(hosts, &args),
                [format!("nsh-app-x-{target}")]
            );
            let args = [
                "build".into(),
                "-p".into(),
                format!("nsh-app-x-{target}").into(),
            ];
            assert_eq!(super::companions(hosts, &args), ["nsh-app-x-describe"]);
        }
        for target in ["test", "describe", "windows-host"] {
            let package = format!("nsh-app-x-abc-{target}");
            let mut packages = select(&format!("build --manifest-path Cargo.toml -p {package}"));
            packages.push(package);
            packages.sort();
            assert_eq!(
                packages,
                [
                    "nsh-app-x-abc-describe",
                    "nsh-app-x-abc-test",
                    "nsh-app-x-abc-windows-host"
                ]
            );
        }
        assert_eq!(
            select("build -p nsh-app-x-describe"),
            ["nsh-app-x-test", "nsh-app-x-windows-host"]
        );
        assert_eq!(
            select("build -p nsh-app-x-windows-host"),
            ["nsh-app-x-describe", "nsh-app-x-test"]
        );
        for command in [
            "tree -p nsh-app-x-describe",
            "metadata --format-version 1",
            "build -p another-describe",
        ] {
            assert!(select(command).is_empty());
        }
    }

    #[test]
    fn extension_checks_unify_into_one_workspace_feature_graph() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        let mut invocations = Vec::new();
        for ext in ["cairn-maintenance", "cairn-native", "nsh-icon"] {
            let manifest = root.join("desktop/ext").join(ext).join("Cargo.toml");
            let args: Vec<std::ffi::OsString> = vec![
                "check".into(),
                "--manifest-path".into(),
                manifest.into_os_string(),
                "--all-targets".into(),
            ];
            let (dir, rewritten) = super::unified_extension_check(&args)
                .unwrap()
                .expect("desktop extension check should unify");
            assert_eq!(dir, root);
            invocations.push(rewritten);
        }
        assert_eq!(invocations[0], invocations[1]);
        assert_eq!(invocations[1], invocations[2]);
        let rendered: Vec<_> = invocations[0]
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            rendered,
            vec![
                "check",
                "--all-targets",
                "--locked",
                "-p",
                "cairn-maintenance",
                "-p",
                "cairn-native",
                "-p",
                "nsh-icon",
            ]
        );
    }
}

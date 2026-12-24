// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::path::Path;
use std::process::Command;

const REQUEST: &str = "CAIRN_NSH_HOST";

pub(crate) fn prepare(desktop: &Path, project: &str) -> Result<(), String> {
    let workspace = desktop.join(".nsh").join(project);
    let lock = workspace.join("Cargo.lock");
    let pinned = include_bytes!("../nsh.lock");
    if std::fs::read(&lock).is_ok_and(|current| current == pinned) {
        return Ok(());
    }
    std::fs::create_dir_all(&workspace).map_err(|e| e.to_string())?;
    std::fs::write(&lock, pinned).map_err(|e| format!("pin {}: {e}", lock.display()))
}

pub(crate) fn configure(command: &mut Command, hosts: &str) -> Result<(), String> {
    command
        .env("CARGO", std::env::current_exe().map_err(|e| e.to_string())?)
        .env(REQUEST, hosts)
        .env_remove("CARGO_TARGET_DIR");
    Ok(())
}

pub(crate) fn request() -> Option<std::ffi::OsString> {
    std::env::var_os(REQUEST)
}

pub(crate) fn build_host(host: std::ffi::OsString) -> std::process::ExitCode {
    use std::process::ExitCode;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut forge = Command::new("forge");
    forge.env_remove(REQUEST).env("CARGO", "forge").args(&args);
    if args.first().is_some_and(|arg| arg == "build") {
        forge
            .arg("--locked")
            .arg("--config")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("nsh-host.toml"));
    }
    for package in companions(&args, &host) {
        forge.arg("-p").arg(package);
    }
    match forge.status() {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("launch Forge for NSH: {err}");
            ExitCode::FAILURE
        }
    }
}

fn companions(args: &[std::ffi::OsString], host: &std::ffi::OsStr) -> Vec<String> {
    let package = args
        .windows(2)
        .find(|pair| pair[0] == "-p")
        .and_then(|pair| pair[1].to_str());
    let Some(name) = package.filter(|name| args[0] == "build" && name.starts_with("nsh-app-"))
    else {
        return Vec::new();
    };
    let targets = ["describe", "test", "windows-host"];
    for target in targets {
        if let Some(prefix) = name.strip_suffix(&format!("-{target}")) {
            return targets
                .into_iter()
                .filter(|other| {
                    *other != target && (host == "all" || (target == "describe" && host == *other))
                })
                .map(|other| format!("{prefix}-{other}"))
                .collect();
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    #[test]
    fn shared_hosts_keep_one_feature_graph_for_every_nsh_request() {
        let select = |command: &str, host: &str| {
            let args: Vec<_> = command.split_whitespace().map(Into::into).collect();
            super::companions(&args, std::ffi::OsStr::new(host))
        };
        for target in ["test", "describe", "windows-host"] {
            let package = format!("nsh-app-x-abc-{target}");
            let mut packages = select(
                &format!("build --manifest-path Cargo.toml -p {package}"),
                "all",
            );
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
            select("build -p nsh-app-x-describe", "test"),
            ["nsh-app-x-test"]
        );
        assert!(select("build -p nsh-app-x-windows-host", "windows-host").is_empty());
        for command in [
            "tree -p nsh-app-x-describe",
            "metadata --format-version 1",
            "build -p another-describe",
        ] {
            assert!(select(command, "all").is_empty());
        }
    }
}

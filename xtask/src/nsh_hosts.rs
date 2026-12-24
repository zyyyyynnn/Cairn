// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use std::path::Path;
use std::process::Command;

const REQUEST: &str = "CAIRN_NSH_CARGO";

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

pub(crate) fn configure(command: &mut Command) -> Result<(), String> {
    route(command, "hosts".as_ref())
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
    prepare(&desktop, "rust-describe")?;
    let targets = xtask::target_dir(workspace).join("bindings");
    let manifest = std::fs::read(desktop.join("nsh.json")).map_err(|e| e.to_string())?;
    let app: serde_json::Value = serde_json::from_slice(&manifest).map_err(|e| e.to_string())?;
    let mut check = Command::new("nsh");
    route(&mut check, targets.as_os_str())?;
    check.current_dir(&desktop).arg("check");
    std::thread::scope(|scope| {
        let mut workers = Vec::new();
        for dep in app["dependencies"]
            .as_object()
            .into_iter()
            .flat_map(|deps| deps.values())
        {
            let Some(path) = dep["path"].as_str() else {
                continue;
            };
            let dir = desktop.join(path);
            if !dir.join("Cargo.toml").is_file() || dir.join("assets").is_dir() {
                continue;
            }
            let mut command = Command::new("forge");
            command
                .current_dir(&dir)
                .env("CARGO", "forge")
                .env("CARGO_TARGET_DIR", check_target(&targets, &dir)?)
                .args(["check", "--manifest-path"])
                .arg(dir.join("Cargo.toml"))
                .args(["--all-targets", "--locked"]);
            workers.push(scope.spawn(move || crate::run(&mut command)));
        }
        for worker in workers {
            worker.join().map_err(|_| "extension check panicked")??;
        }
        crate::run(&mut check)
    })
}

fn check_target(targets: &Path, dir: &Path) -> Result<std::path::PathBuf, String> {
    Ok(targets.join(dir.file_name().ok_or("missing extension directory name")?))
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
    forge.env_remove(REQUEST).env("CARGO", "forge").args(&args);
    match args.first().and_then(|arg| arg.to_str()) {
        Some("check") if Path::new(role).is_absolute() => {
            let dir = std::env::current_dir().map_err(|e| e.to_string())?;
            forge
                .env("CARGO_TARGET_DIR", check_target(Path::new(role), &dir)?)
                .arg("--locked");
        }
        Some("build") => {
            forge.arg("--locked");
            if role == "hosts" {
                for package in companions(&args) {
                    forge.arg("-p").arg(package);
                }
            }
        }
        _ => {}
    }
    crate::run(&mut forge)
}

fn companions(args: &[std::ffi::OsString]) -> Vec<String> {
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
    fn shared_hosts_keep_one_feature_graph_for_every_nsh_request() {
        let select = |command: &str| {
            let args: Vec<_> = command.split_whitespace().map(Into::into).collect();
            super::companions(&args)
        };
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
}

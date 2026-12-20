// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

pub const SERVICE_NAME: &str = "CairnService";

pub fn encode_lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

pub const SERVICE_EXE_NAME: &str = "CairnService.exe";
pub const APP_EXE_NAME: &str = "Cairn.exe";
pub const WORKER_EXE_NAME: &str = "CairnWorker.exe";
pub const CLI_EXE_NAME: &str = "CairnCli.exe";
pub const SETUP_EXE_NAME: &str = "CairnSetup.exe";
pub const UNINSTALLER_EXE_NAME: &str = "CairnUninstall.exe";
pub const XTASK_EXE_NAME: &str = "CairnXtask.exe";
pub const MSI_ARTIFACT_NAME: &str = "cairn.msi";
pub const SHA256SUMS_NAME: &str = "SHA256SUMS.txt";
pub const PRODUCT_DIR_NAME: &str = "Cairn";
pub const APP_ID: &str = "io.github.zyyyyynnn.cairn";
pub const SETUP_APP_ID: &str = "io.github.zyyyyynnn.cairn.setup";
pub const UPDATE_GITHUB_REPO: &str = "zyyyyynnn/Cairn";
pub const UPDATE_PUBLIC_KEY: &str = "aWxgJI1IJ8fRE9WlLvvqRnBci+akoyNhUly5q5pBp94=";
pub const UPDATE_PACKAGE_ROOTS: [&str; 1] = ["iTiKpfosPC6TE7jx6UDMA3qAULkH5Ay7HVeHlxeHcmk="];
pub const AUTOSTART_FLAG: &str = "--autostart";
pub const AUTOSTART_RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const AUTOSTART_VALUE_NAME: &str = "Cairn";

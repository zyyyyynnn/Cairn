// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Cairn's privileged maintenance surface: the GPUI installer and uninstaller.
//!
//! The MSI remains the transaction engine. This crate owns the visible flow, the elevated shell,
//! and the few things an MSI cannot express well: one product-owned entry in Apps & features, a
//! bilingual appearance that follows Windows, a folder picker, and default cleanup of the data the
//! MSI does not own.

#[cfg(feature = "gui")]
pub(crate) mod app;
pub mod args;
#[cfg(feature = "gui")]
pub(crate) mod i18n;
#[cfg(feature = "gui")]
pub(crate) mod install_dir;
pub mod identity {
    include!("../../shared/identity.rs");
}

pub use identity::{MSI_ARTIFACT_NAME, SERVICE_NAME, SHA256SUMS_NAME, encode_lower_hex};

#[cfg(all(windows, feature = "gui"))]
pub(crate) mod win32_descriptor {
    include!("../../shared/win32_descriptor.rs");
}

#[cfg(all(windows, feature = "gui"))]
pub(crate) mod win32_wide {
    include!("../../shared/win32_wide.rs");
}

#[cfg(all(windows, feature = "gui"))]
pub(crate) mod win32_path {
    include!("../../shared/win32_path.rs");
}

pub mod install_path;
#[cfg(feature = "gui")]
pub(crate) mod installation;
#[cfg(feature = "gui")]
pub(crate) mod installed;
#[cfg(feature = "gui")]
pub(crate) mod log_dialog;
#[cfg(feature = "gui")]
pub(crate) mod model;
#[cfg(feature = "gui")]
pub(crate) mod motion;
#[cfg(feature = "gui")]
pub(crate) mod msi;
/// Loads Win32 setup binaries with DLL search restricted to System32.
#[cfg(windows)]
pub fn enable_safe_dll_search() -> std::io::Result<()> {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
    };

    // SAFETY: `LOAD_LIBRARY_SEARCH_SYSTEM32` is a constant bitmask flag with no pointer arguments.
    let ok = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// No-op fallback on non-Windows hosts where `SetDefaultDllDirectories` does not exist.
#[cfg(not(windows))]
pub fn enable_safe_dll_search() -> std::io::Result<()> {
    Ok(())
}

/// Restricts DLL search, collects argv, and parses arguments for the setup entry binaries.
/// Exits the process with the established codes when either step fails.
pub fn bootstrap_entry<T, E: std::fmt::Display>(
    program: &str,
    usage: &str,
    parse: impl FnOnce(&[String]) -> Result<T, E>,
) -> T {
    if let Err(error) = enable_safe_dll_search() {
        eprintln!("failed to restrict DLL search: {error}");
        std::process::exit(1);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse(&args) {
        Ok(arguments) => arguments,
        Err(error) => {
            eprintln!("{program}: {error}");
            eprintln!("usage: {usage}");
            std::process::exit(2);
        }
    }
}

/// The payload format is a contract between the packaging step that writes it and this crate
/// that reads it, so both ends stay published: `xtask` packaging calls the writer, and the setup
/// binary and the packaging test call the reader.
pub mod payload;
#[cfg(feature = "gui")]
pub(crate) mod platform;
#[cfg(feature = "gui")]
pub(crate) mod preview;
#[cfg(feature = "gui")]
pub mod quiet;
#[cfg(feature = "gui")]
pub(crate) mod registry;
#[cfg(feature = "gui")]
pub mod run;
#[cfg(feature = "gui")]
pub(crate) mod service;
#[cfg(feature = "gui")]
pub(crate) mod view;

/// The product upgrade code the MSI and the uninstaller agree on.
pub const MSI_UPGRADE_CODE: &str = "4C65A8E1-7F89-4D12-9A4B-3D8F42D8E6C0";

/// The `HKLM` key the MSI registers as the one visible Apps & features entry.
pub const ARP_REGISTRY_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Cairn";

/// The product's own `HKLM` key for the installed version, install folder, and product code.
pub const PRODUCT_REGISTRY_KEY: &str = r"Software\Cairn";

/// The installed desktop application.
pub const PRODUCT_APP: &str = identity::APP_EXE_NAME;
/// The LocalSystem indexing service host.
pub const PRODUCT_SERVICE: &str = identity::SERVICE_EXE_NAME;
/// The command-line client.
pub const PRODUCT_CLI: &str = identity::CLI_EXE_NAME;
/// The property-extraction worker.
pub const PRODUCT_WORKER: &str = identity::WORKER_EXE_NAME;
/// The outer installer that carries the MSI payload and is never installed by the MSI.
pub const PRODUCT_SETUP: &str = identity::SETUP_EXE_NAME;
/// The product-owned Apps & features entry.
pub const PRODUCT_UNINSTALLER: &str = identity::UNINSTALLER_EXE_NAME;

/// Every file packaging stages into one release. It is the single source for the MSI file
/// entries, the install-folder cleanup after uninstall, and the staging copy step, so a rename
/// can never leave a component out of the package.
pub const PRODUCT_FILES: [&str; 6] = [
    PRODUCT_APP,
    PRODUCT_SERVICE,
    PRODUCT_CLI,
    PRODUCT_WORKER,
    PRODUCT_SETUP,
    PRODUCT_UNINSTALLER,
];

#[cfg(feature = "gui")]
pub(crate) const PRODUCT_VERSION: &str = env!("CARGO_PKG_VERSION");

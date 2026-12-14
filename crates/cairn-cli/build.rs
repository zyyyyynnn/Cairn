// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

include!("../../crates/cairn-shared/build_winres.rs");
include!("../../crates/cairn-shared/identity.rs");

fn main() {
    let root = workspace_root();
    let icon = icon_path(&root);
    emit_rerun_directives(&icon, &root.join("crates/cairn-shared/build_winres.rs"));
    println!(
        "cargo:rerun-if-changed={}",
        root.join("crates/cairn-shared/identity.rs").display()
    );

    #[cfg(windows)]
    if should_embed_winres()
        && std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows"
    {
        let res = build_resource(
            &icon,
            "Cairn CLI",
            Some(CLI_EXE_NAME),
            Some("Cairn Contributors"),
        );
        if let Err(e) = res.compile() {
            panic!("failed to compile the {CLI_EXE_NAME} Windows resource: {e}");
        }
    }
}

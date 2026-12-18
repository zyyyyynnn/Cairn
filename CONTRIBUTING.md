# Contributing

Cairn is a local file search and indexing workbench for Windows built with Rust and NSH.

## Prerequisites

- Windows 10 / 11 (x64) and PowerShell 7+
- Rust stable pinned in [rust-toolchain.toml](rust-toolchain.toml)
- NSH CLI on `PATH` (pinned version in [Frontend and NSH](docs/engineering/frontend.md))
- WiX 7 (`dotnet tool install --global wix --version 7.0.1`; `wix extension add -g WixToolset.Util.wixext/7.0.1 -acceptEula wix7`) for installer packaging

## Local Checks

Run `cargo xtask verify` before submitting changes (`fmt`, repository gates, `clippy`, and workspace tests) and `cargo xtask-desktop --all` for desktop UI tests. Workspace tests and worker prebuild use Forge when installed; pass `--cargo` to `verify` for Cargo/`cargo-nextest`. See [testing.md](docs/engineering/testing.md) for gate details, dev profiles, Forge behavior, and elevated manual tests.

## Engineering Standards

1. **High cohesion, low coupling**: Keep responsibilities inside their owning crates and collaborate via typed interfaces or IPC contracts.
2. **Root-cause fixes**: Converge directly to the active implementation without compatibility shims, removing obsolete code and tests together.
3. **Boundary validation**: Validate inputs and errors at Win32, MFT parsing, named pipe IPC, and user-input boundaries.
4. **Conventional Commits**: Use `<type>[optional scope]: <description>` for commits and PR titles.

## Pull Requests and Changelog

1. Branch from `main` with a descriptive name (`feature/...`, `fix/...`).
2. Write PR titles, descriptions (following [.github/pull_request_template.md](.github/pull_request_template.md)), and [CHANGELOG.md](CHANGELOG.md) in English.
3. Record user-facing changes under `## Unreleased` in [CHANGELOG.md](CHANGELOG.md); omit pure dependency, doc, CI, test, or internal-refactor entries. Release automation is defined in [release.md](docs/engineering/release.md).

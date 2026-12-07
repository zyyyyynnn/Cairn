# Contributing

Cairn is a local file search and indexing workbench for Windows built with Rust and GPUI.

## Prerequisites

- Windows 10 / 11 (x64)
- Rust nightly pinned in [rust-toolchain.toml](rust-toolchain.toml)
- WiX 5 (`dotnet tool install --global wix`) for installer packaging

## Local Checks

Run `cargo xtask verify` before submitting changes (`fmt`, repository gates, `clippy`, and workspace tests). For gate definitions, scoped runs, dev-build settings, linker setup, and elevated manual tests, see [testing.md](docs/engineering/testing.md).

Optionally, enable [sccache](https://github.com/mozilla/sccache) to share compilation results between local builds: install sccache and set `RUSTC_WRAPPER=sccache` (for example in your shell profile). `cargo xtask verify` and `cargo xtask package` work unchanged with or without it; CI uses an S3-backed sccache when R2 credentials are available and builds without it otherwise.

## Engineering Standards

1. **High cohesion, low coupling**: Keep responsibilities inside their owning crates and collaborate through typed interfaces or IPC contracts.
2. **Root-cause fixes**: Converge directly to the active implementation without compatibility shims, and remove obsolete code and tests together.
3. **Boundary validation**: Validate inputs and errors at Win32 API, MFT parsing, named pipe IPC, and user-input boundaries instead of silently degrading.
4. **Commits and PR titles**: Use [Conventional Commits](https://www.conventionalcommits.org/) (`<type>[optional scope]: <description>`), enforced on PRs by [.github/workflows/pr-title.yml](.github/workflows/pr-title.yml).

## Pull Requests and Changelog

1. Branch from `main` using a descriptive branch name (for example, `feature/...` or `fix/...`).
2. Write PR titles, PR descriptions, and [CHANGELOG.md](CHANGELOG.md) in English, following [.github/pull_request_template.md](.github/pull_request_template.md).
3. Add user-facing changes under `## Unreleased` in [CHANGELOG.md](CHANGELOG.md), validated by `cargo xtask check-changelog`; omit entries for pure dependency bumps, docs, CI, tests, or internal refactoring. Release automation contracts are documented in [release.md](docs/engineering/release.md).

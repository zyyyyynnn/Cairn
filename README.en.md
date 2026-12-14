<div align="center">
  <h1 align="center" style="border-bottom: none">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/cairn-header-dark.png">
      <source media="(prefers-color-scheme: light)" srcset="docs/cairn-header-light.png">
      <img src="docs/cairn-header-dark.png" alt="Cairn" height="44">
    </picture>
  </h1>
  <p><strong>A high-performance local file search and indexing workbench for Windows 10/11</strong></p>
  <p>
    <a href="LICENSE"><img alt="Apache-2.0 License" height="24" src="https://img.shields.io/github/license/zyyyyynnn/Cairn?style=for-the-badge&amp;label=LICENSE&amp;labelColor=3F444A&amp;color=6B6E75"></a>
    <img src="https://img.shields.io/badge/-Rust-786B65?style=for-the-badge&amp;logo=rust&amp;logoColor=white&amp;labelColor=3F444A" height="24" alt="Rust" title="Rust">
    <img src="https://img.shields.io/badge/UI-NSH-5A6F73?style=for-the-badge&amp;labelColor=3F444A" height="24" alt="NSH" title="NSH">
    <img src="https://img.shields.io/badge/Kernel-NTFS%20%2F%20USN-566778?style=for-the-badge&amp;labelColor=3F444A" height="24" alt="NTFS / USN" title="NTFS / USN">
    <img src="https://img.shields.io/badge/Search-Tantivy-5C6E64?style=for-the-badge&amp;labelColor=3F444A" height="24" alt="Tantivy" title="Tantivy">
  </p>
</div>

<p align="center">
  <a href="README.md">中文</a> | English
</p>

## Overview

Cairn is a local file search and indexing workbench for Windows 10/11 (x64), built from a read-only background service (`CairnService`), an isolated extraction worker (`CairnWorker`), and a non-elevated Native Shell (NSH) desktop client:

- **Real-time multi-source indexing**: streams NTFS `$MFT` and USN Journal updates, plus folder sources, directory size aggregation, optional extended-property tables, and a bounded read-only index journal.
- **Structured and full-text search**: boolean logic, wildcards, linear-time regex, size/date/property/pinyin filters, multi-key sorting, and optional Tantivy full-text search across plain text, source code, PDF, and Office files.
- **Native desktop experience**: virtualized results table, Chinese/English UI, Chinese IME support, Windows Recycle Bin view, and native shell operations.
- **Privilege boundaries**: named pipes reject remote clients and authorize via caller access tokens; the service stays strictly read-only while writes run non-elevated via `IFileOperation`.

## Quick Start

### Requirements

- Windows 10 / 11 (x64), PowerShell 7+
- Rust nightly pinned in [rust-toolchain.toml](rust-toolchain.toml) (`x86_64-pc-windows-msvc`)
- NSH CLI on `PATH` (pinned version in [Frontend and NSH](docs/engineering/frontend.md))
- WiX Toolset v5 (for installer builds)

### Run and Build

```powershell
# Start the background service in console mode
cargo run -p cairn-service -- --console

# Start the desktop client
cargo run --profile dev-ui -p cairn-app

# Query status and search from the CLI
cargo run -p cairn-cli -- --status
cargo run -p cairn-cli -- "ext:rs" --max 50 --sort size-desc

# Release build and installer package (output in dist/)
cargo build --workspace --release
cargo run -p xtask --features package -- package
```

### Local Verification

```powershell
cargo xtask verify          # fmt, 8 repository gates, clippy, and workspace tests
cargo xtask check           # 8 repository gates only
cargo deny check            # license and dependency policy
```

See [testing.md](docs/engineering/testing.md) for test layering, NSH tests, and `#[ignore]` cases.

## Repository Layout

| Directory | Responsibility |
| --- | --- |
| `crates/` | Rust workspace (engine, protocol, NTFS, service, worker, desktop backend, CLI, setup; layering boundaries in [architecture.md](docs/engineering/architecture.md)) |
| `desktop/` | NSH search and maintenance UI, themes, locales, native extensions (`ext/`), and Windows tests |
| `xtask/` | Repository gates, benchmarks, and WiX installer packaging |
| `assets/` | Icons, fonts, and empty-state illustrations |
| `docs/` | Product specifications, engineering guides, and competitor research |

## Documentation

| Document | Scope |
| --- | --- |
| [Product Specification](docs/SPEC.md) | Goals, requirement IDs, priorities, and acceptance criteria |
| [UI and Interaction](docs/product/ui.md) | Layout, interaction contracts, visual constraints, and motion rules |
| [Query Syntax](docs/product/search-syntax.md) | Operators, modifiers, filter functions, and macros |
| [Brand Assets](docs/product/brand.md) | Icon masters, raster ladder, and placement |
| [Architecture](docs/engineering/architecture.md) | Workspace layering, process isolation, and storage paths |
| [Indexing and Synchronization](docs/engineering/indexing.md) | `$MFT`/USN, lock order, folder sources, content, and properties |
| [Frontend and NSH](docs/engineering/frontend.md) | Entry bundles, lock boundaries, state ownership, and local commands |
| [IPC and Security](docs/engineering/ipc-security.md) | Pipe protocol, error codes, ACL/privileges, and security baseline |
| [Performance and Benchmarks](docs/engineering/performance.md) | NFRs, memory model, measurement rules, and baseline numbers |
| [Testing and Gates](docs/engineering/testing.md) | Repository gates, test layering, fixture offsets, and `#[ignore]` ledger |
| [Build and Release](docs/engineering/release.md) | MSI/Setup packaging, updates, release automation, and version registry |
| [Research](docs/research/README.md) | External product research and primary references |
| [Changelog](CHANGELOG.md) | User-facing release history |
| [Contributing](CONTRIBUTING.md) | Dev setup, engineering standards, and PR workflow |

## License

Cairn is licensed under the [Apache-2.0 License](LICENSE).

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-en-dark.webp">
  <img alt="Cairn — Find any file In milliseconds" src="docs/assets/hero-en-light.webp" width="960">
</picture>

<p>
  <a href="https://github.com/zyyyyynnn/Cairn/releases/latest"><strong>Download latest</strong></a>
  &nbsp;&middot;&nbsp;
  <a href="https://github.com/zyyyyynnn/Cairn/releases">All releases</a>
  &nbsp;&middot;&nbsp;
  <a href="CHANGELOG.md">Changelog</a>
  &nbsp;&middot;&nbsp;
  <a href="docs/SPEC.md">Specification</a>
  &nbsp;&middot;&nbsp;
  <a href="./README.zh-CN.md">中文</a>
</p>

  <p>
    <a href="LICENSE"><img alt="Apache-2.0 License" height="24" src="https://img.shields.io/github/license/zyyyyynnn/Cairn?style=for-the-badge&amp;label=LICENSE&amp;labelColor=3F444A&amp;color=6B6E75"></a>
    <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/-Rust-786B65?style=for-the-badge&amp;logo=rust&amp;logoColor=white&amp;labelColor=3F444A" height="24" alt="Rust" title="Rust"></a>
    <a href="https://github.com/longbridge/nsh"><img src="https://img.shields.io/badge/UI-NSH-5A6F73?style=for-the-badge&amp;labelColor=3F444A" height="24" alt="NSH" title="NSH"></a>
    <a href="docs/engineering/indexing.md"><img src="https://img.shields.io/badge/Index-NTFS%20%2F%20USN-566778?style=for-the-badge&amp;labelColor=3F444A" height="24" alt="NTFS / USN" title="NTFS / USN"></a>
    <a href="https://github.com/quickwit-oss/tantivy"><img src="https://img.shields.io/badge/Search-Tantivy-5C6E64?style=for-the-badge&amp;labelColor=3F444A" height="24" alt="Tantivy" title="Tantivy"></a>
  </p>

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/showcase-en-dark.webp">
  <img alt="Cairn desktop main window" src="docs/assets/showcase-en-light.webp" width="960">
</picture>

</div>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/divider-dark.svg">
    <img alt="" src="docs/assets/divider-light.svg" width="960">
  </picture>
</p>

## Overview

Cairn consists of a read-only background service (`CairnService`), an isolated extraction worker (`CairnWorker`), and a non-elevated Native Shell (NSH) desktop client:

- **Real-time multi-source indexing**: streams NTFS `$MFT` and USN Journal updates, plus folder sources, directory size aggregation, optional extended-property tables, and a read-only index journal.
- **Structured and full-text search**: boolean logic, wildcards, linear-time regex, size/date/property/pinyin filters, multi-key sorting, and optional Tantivy full-text search across plain text, source code, PDF, and Office files.
- **Native desktop experience**: virtualized results table, Chinese/English UI, Chinese IME support, Windows Recycle Bin view, and native shell operations.
- **Privilege boundaries**: named pipes reject remote clients and authorize via caller access tokens; the service stays strictly read-only while file mutations run non-elevated in the desktop client.

## Quick Start

### Installation

Download `CairnSetup.exe` from [GitHub Releases](https://github.com/zyyyyynnn/Cairn/releases).

### Requirements

- Windows 10 / 11 (x64), PowerShell 7+
- Rust stable pinned in [rust-toolchain.toml](rust-toolchain.toml)
- NSH CLI on `PATH` (see [Frontend and NSH](docs/engineering/frontend.md))
- WiX Toolset v7 and `mt.exe` (packaging)

### Run and Build

```powershell
# Background service (elevated PowerShell)
forge run --release --locked --no-llvm-fallback -p cairn-service -- --console

# Desktop client
forge run --release --locked --no-llvm-fallback -p cairn-app

# CLI queries
forge run --release --locked --no-llvm-fallback -p cairn-cli -- --status
forge run --release --locked --no-llvm-fallback -p cairn-cli -- "ext:rs" --max 50 --sort size-desc

# Release build and package
./scripts/xtask.ps1 ci-release --smoke
```

### Local Verification

```powershell
./scripts/xtask.ps1 verify          # fmt, repository gates, clippy, and tests
./scripts/xtask.ps1 check           # repository gates only
cargo deny check            # license and dependency policy
```

## Repository Layout

| Directory | Responsibility |
| --- | --- |
| `crates/` | Rust workspace (layering in [architecture.md](docs/engineering/architecture.md)) |
| `desktop/` | NSH desktop and maintenance UI, native extensions (`ext/`), and tests |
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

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
    <img src="https://img.shields.io/badge/UI-GPUI%20Kit-5A6F73?style=for-the-badge&amp;labelColor=3F444A" height="24" alt="GPUI Kit" title="GPUI Kit">
    <img src="https://img.shields.io/badge/Kernel-NTFS%20%2F%20USN-566778?style=for-the-badge&amp;labelColor=3F444A" height="24" alt="NTFS / USN" title="NTFS / USN">
    <img src="https://img.shields.io/badge/Search-Tantivy-5C6E64?style=for-the-badge&amp;labelColor=3F444A" height="24" alt="Tantivy" title="Tantivy">
  </p>
</div>

<p align="center">
  <a href="README.md">中文</a> | English
</p>

## Project Overview

Cairn unifies local file search and multi-source indexing in a single desktop workbench.
It parses the NTFS `$MFT` master file table directly and subscribes to the USN change journal,
delivering cold-start loading, directory size aggregation, and real-time incremental
synchronization at low memory cost.

The desktop client uses GPUI Kit for a hardware-accelerated interface and communicates
asynchronously with the background indexing service `CairnService` over Windows named pipes.
Optional full-text search runs in the isolated `CairnWorker.exe` process, which extracts
document text and writes the Tantivy index.

## Core Capabilities

- **Real-time NTFS indexing**: reads `$MFT` records and non-resident runlists, and combines USN Journal incremental replay, cache validation, and offline volume reconnection recovery.
- **Structured query engine**: boolean logic, wildcards, regular expressions, size and time ranges, type filters, and parallel multi-volume Schwartzian-transform sorting.
- **Process-isolated full-text search**: a CJK bigram and Latin mixed tokenizer; extracts text from plain text, source code, PDF, DOCX, XLSX, and PPTX files.
- **Index platform**: arbitrary folder sources, optional extended-property indexes, and a
  bounded read-only index journal, all managed by the background service; `CairnCli` manages
  sources, rescans, property indexes, journal queries, and offline `$MFT` image import.
- **Native Shell and Recycle Bin integration**: a virtualized results table, Chinese and English
  switching, Windows Recycle Bin enumeration and restore, and native properties dialog integration.
- **Security and privilege boundaries**: named pipes reject remote clients, authorization follows
  the caller access token, and configuration files and index storage are bound to system-level
  security descriptors.

## Technology Stack

| Layer | Technology | Responsibility |
| --- | --- | --- |
| Desktop UI | Rust, GPUI Kit, Fluent | GPU rendering, fixed-row-height virtual scrolling, and Chinese/English localization |
| Process communication | Tokio Named Pipe, Postcard, CRC32 | Fixed-size frame codec, timeouts and backpressure, session paging, and incremental state sync |
| File system | Win32 Storage / IO API, `cairn-ntfs` | Streaming `$MFT` sector parsing, USN polling, and directory size aggregation |
| Full-text index | Tantivy 0.27, lopdf, quick-xml, zip | CJK bigram tokenization, multi-format text extraction, and match snippet generation |
| System service | `windows-service`, Win32 Security / Shell COM | SCM hosting, caller token authentication, SDDL hardening, and Recycle Bin operations |
| Distribution | `xtask`, WiX Toolset v5 | MSI, GPUI installer (`CairnSetup.exe`), checksums, and build gates |

## Quick Start

### Requirements

- Windows 10 / 11 (x64) and PowerShell 7+
- Rust nightly (see `rust-toolchain.toml`; `x86_64-pc-windows-msvc`)
- CMake and NASM (Windows assembly backend for `aws-lc-rs`)
- WiX Toolset v5 (installer builds)

### Local Development

```powershell
# Start the background indexing service in console mode
cargo run -p cairn-service -- --console

# Start the desktop client
cargo run --profile dev-ui -p cairn-app

# Query status and search from the CLI
cargo run -p cairn-cli -- --status
cargo run -p cairn-cli -- "ext:rs" --max 50 --sort size-desc
```

### Build and Package

```powershell
cargo build --workspace --release
cargo run -p xtask -- package
```

Artifacts are written to `dist/`, including `CairnSetup.exe`, `cairn.msi`, and `SHA256SUMS.txt`. See [Build and Release](docs/engineering/release.md) for the full release procedure.

## Verification

| Command | Coverage |
| --- | --- |
| `cargo fmt --all --check` | Formatting rules |
| `cargo clippy --workspace --all-targets -- -D warnings` | Static checks with zero warnings |
| `$env:RUSTDOCFLAGS="-D warnings"; cargo doc --workspace --no-deps` | Documentation links and warnings |
| `cargo test --workspace` | Unit, integration, and property tests |
| `cargo deny check` | Licenses, advisories, and yanked dependencies |
| `cargo run -p xtask -- check` | All repository gates (see [quality.md](docs/engineering/quality.md)) |

The `#[ignore]` cases that require external binaries, network access, or elevation prerequisites
are registered in [testing.md](docs/engineering/testing.md) and checked by `xtask check-hygiene`.
Run the content backfill and extended-property Worker end-to-end cases through the local entry
points in that document.

## Repository Layout

| Crate | Responsibility |
| --- | --- |
| `cairn-core` | Query syntax AST, filter evaluation, natural ordering, and directory size aggregation |
| `cairn-protocol` | Named Pipe frame protocol, Postcard payloads, and status data structures |
| `cairn-ntfs` | NTFS boot sector, `$MFT` records, runlists, and USN journal parsing |
| `cairn-content` | Tantivy full-text index and CJK tokenizer |
| `cairn-client` | Async Named Pipe client, version handshake, and error classification |
| `cairn-service` | `CairnService` system service, multi-volume sync engine, session cache, and caller authentication |
| `cairn-worker` | Isolated subprocess for document text extraction, extended-property parsing, and index writes |
| `cairn-app` | GPUI Kit desktop client, virtual table, and Shell integration |
| `cairn-cli` | Command-line search and CSV / JSON export tool |
| `cairn-ui` | Shared brand, theme tokens, and component theme adaptation |
| `cairn-setup` | GPUI install and uninstall frontend and MSI payload |
| `cairn-setup-bin` | Entry points for `CairnSetup.exe`, `CairnUninstall.exe`, and `CairnInstallGuard.exe` |

| Directory | Responsibility |
| --- | --- |
| `xtask/` | Internationalization alignment checks, benchmarks, and WiX installer build automation |
| `assets/icons/` | Application SVG masters and fixed-ladder raster icon assets |
| `docs/` | Product specification, engineering architecture, and external research documents |

## Documentation

| Document | Scope |
| --- | --- |
| [Product Specification](docs/SPEC.md) | Product scope, requirement IDs, performance budgets, and acceptance criteria |
| [UI and Interaction](docs/product/ui.md) | Window layout, design tokens, keyboard navigation, and accessibility |
| [Query Syntax](docs/product/search-syntax.md) | Boolean expressions, macros, property filters, and full-text search syntax |
| [Brand Assets](docs/product/brand.md) | Icon master, raster size ladder, and usage placement |
| [Architecture](docs/engineering/architecture.md) | Crate boundaries, process topology, and module responsibilities |
| [Indexing and Synchronization](docs/engineering/indexing.md) | `$MFT` scanning, USN alignment, cache persistence, and the content-index pipeline |
| [Index Platform Design](docs/engineering/index-platform.md) | Folder sources, property indexes, and the read-only index journal: scope, interfaces, and risks |
| [Frontend and GPUI](docs/engineering/frontend.md) | Layout, focus, IME, and window behavior |
| [IPC and Security](docs/engineering/ipc-security.md) | Frame limits, pipe ACLs, caller-token authentication, and configuration protection |
| [Performance](docs/engineering/performance.md) | Performance targets, memory budgets, and query latency |
| [Performance Benchmarks and Gates](docs/engineering/performance-benchmarks.md) | Gate thresholds, measurement protocol, and rollback conditions |
| [Quality](docs/engineering/quality.md) | Test layers and local quality commands |
| [Testing and Verification](docs/engineering/testing.md) | Layered test rules, the `#[ignore]` ledger, and manual verification methods |
| [Build and Release](docs/engineering/release.md) | GPUI Setup, WiX MSI, checksums, and release gates |
| [Third-Party Patches](docs/engineering/third-party-patches.md) | Patched dependency pinning, diff audit, and upgrade workflow |
| [Research and Competitors](docs/research/README.md) | External product research and evidence index |
| [Changelog](CHANGELOG.md) | User-facing release changelog |
| [Contributing](CONTRIBUTING.md) | Development environment, engineering standards, and PR workflow |

## License

Cairn is licensed under the [Apache-2.0 License](LICENSE).
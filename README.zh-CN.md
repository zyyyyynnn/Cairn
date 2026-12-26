<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-zh-dark.webp">
  <img alt="Cairn — 全盘检索 毫秒即达" src="docs/assets/hero-zh-light.webp" width="960">
</picture>

<p>
  <a href="https://github.com/zyyyyynnn/Cairn/releases/latest"><strong>下载最新版</strong></a>
  &nbsp;&middot;&nbsp;
  <a href="https://github.com/zyyyyynnn/Cairn/releases">全部版本</a>
  &nbsp;&middot;&nbsp;
  <a href="CHANGELOG.md">更新日志</a>
  &nbsp;&middot;&nbsp;
  <a href="docs/SPEC.md">产品规格</a>
  &nbsp;&middot;&nbsp;
  <a href="./README.md">English</a>
</p>

  <p>
    <a href="LICENSE"><img alt="Apache-2.0 许可证" height="24" src="https://img.shields.io/github/license/zyyyyynnn/Cairn?style=for-the-badge&amp;label=LICENSE&amp;labelColor=3F444A&amp;color=6B6E75"></a>
    <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/-Rust-786B65?style=for-the-badge&amp;logo=rust&amp;logoColor=white&amp;labelColor=3F444A" height="24" alt="Rust" title="Rust"></a>
    <a href="https://github.com/longbridge/nsh"><img src="https://img.shields.io/badge/UI-NSH-5A6F73?style=for-the-badge&amp;labelColor=3F444A" height="24" alt="NSH" title="NSH"></a>
    <a href="docs/engineering/indexing.md"><img src="https://img.shields.io/badge/Index-NTFS%20%2F%20USN-566778?style=for-the-badge&amp;labelColor=3F444A" height="24" alt="NTFS / USN" title="NTFS / USN"></a>
    <a href="https://github.com/quickwit-oss/tantivy"><img src="https://img.shields.io/badge/Search-Tantivy-5C6E64?style=for-the-badge&amp;labelColor=3F444A" height="24" alt="Tantivy" title="Tantivy"></a>
  </p>

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/showcase-zh-dark.webp">
  <img alt="Cairn 桌面端主窗口" src="docs/assets/showcase-zh-light.webp" width="960">
</picture>

</div>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/divider-dark.svg">
    <img alt="" src="docs/assets/divider-light.svg" width="960">
  </picture>
</p>

## 概览

Cairn 由只读后台服务 `CairnService`、隔离子进程 `CairnWorker` 与基于 Native Shell（NSH）的免提权桌面端组成：

- **实时多源索引**：直读 NTFS `$MFT` 与 USN 日志，支持文件夹源、目录大小聚合、可选扩展属性侧表与只读索引日志。
- **结构化检索与全文搜索**：支持布尔逻辑、通配符、线性时间正则、大小/时间/属性/拼音过滤及多键排序；可选 Tantivy 全文检索支持纯文本、代码与 PDF/Office 文档。
- **原生桌面体验**：虚拟滚动结果表、中英双语、中文 IME 适配、Windows 回收站视图与原生文件操作。
- **严格权限边界**：命名管道拒绝远程客户端并按调用方访问令牌鉴权；服务只读，文件写操作仅在免提权桌面端执行。

## 快速开始

### 安装

从 [GitHub Releases](https://github.com/zyyyyynnn/Cairn/releases) 下载 `CairnSetup.exe`。

### 环境要求

- Windows 10 / 11（x64）、PowerShell 7+
- Rust stable（见 [rust-toolchain.toml](rust-toolchain.toml)）
- NSH CLI（加入 `PATH`，见 [前端与 NSH](docs/engineering/frontend.md)）
- WiX Toolset v7 与 `mt.exe`（打包）

### 运行与构建

```powershell
# 后台索引服务（需管理员权限）
forge run --release --locked --no-llvm-fallback -p cairn-service -- --console

# 桌面客户端
forge run --release --locked --no-llvm-fallback -p cairn-app

# 命令行检索
forge run --release --locked --no-llvm-fallback -p cairn-cli -- --status
forge run --release --locked --no-llvm-fallback -p cairn-cli -- "ext:rs" --max 50 --sort size-desc

# 发布构建与打包
./scripts/xtask.ps1 ci-release --smoke
```

### 本地验证

```powershell
./scripts/xtask.ps1 verify          # fmt、仓库门禁、clippy 与测试
./scripts/xtask.ps1 check           # 仅运行仓库门禁
cargo deny check            # 许可证与依赖安全策略
```

## 仓库结构

| 目录 | 职责 |
| --- | --- |
| `crates/` | Rust 工作区（分层见 [architecture.md](docs/engineering/architecture.md)） |
| `desktop/` | NSH 桌面与安装维护界面、原生扩展（`ext/`）与测试 |
| `xtask/` | 仓库门禁、性能基准与 WiX 安装包构建 |
| `assets/` | 图标、字体与空态插图 |
| `docs/` | 产品规格、工程规范与外部调研 |

## 文档导航

| 文档 | 范围 |
| --- | --- |
| [产品规格](docs/SPEC.md) | 产品目标、需求 ID、优先级与验收标准 |
| [界面与交互](docs/product/ui.md) | 布局、交互契约、视觉约束与动效原则 |
| [查询语法](docs/product/search-syntax.md) | 运算符、修饰符、过滤函数与宏 |
| [品牌资产](docs/product/brand.md) | 图标母版、光栅阶梯与使用位置 |
| [系统架构](docs/engineering/architecture.md) | Workspace 分层、进程权限隔离与存储路径 |
| [索引与同步](docs/engineering/indexing.md) | `$MFT`/USN、锁序、文件夹源、内容与属性索引 |
| [前端与 NSH](docs/engineering/frontend.md) | 入口封装、锁定约束、状态归属与本地命令 |
| [IPC 与安全](docs/engineering/ipc-security.md) | 管道协议、错误码、ACL/特权与安全基线 |
| [性能与基准](docs/engineering/performance.md) | NFR、内存模型、测量口径与基线实测 |
| [测试与门禁](docs/engineering/testing.md) | 仓库门禁、测试分层、夹具偏移与 `#[ignore]` 台账 |
| [打包与发布](docs/engineering/release.md) | MSI/Setup 打包、更新链路、自动发版与版本登记 |
| [竞品研究](docs/research/README.md) | 外部产品研究与权威出处索引 |
| [变更日志](CHANGELOG.md) | 用户可见版本变更 |
| [贡献指南](CONTRIBUTING.md) | 开发环境、工程规范与 PR 流程 |

## 许可证

Cairn 采用 [Apache-2.0 License](LICENSE)。

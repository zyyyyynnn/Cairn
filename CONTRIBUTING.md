# 贡献指南 / Contributing

Cairn 使用 Rust 与 GPUI 构建 Windows 高性能本地文件搜索与索引工作台。参与开发与提交变更时，请遵循以下工程约定与工作流程。

## 开发环境准备

| 项目 | 要求 |
| --- | --- |
| 操作系统 | Windows 10 / 11（x64） |
| Rust 工具链 | Rust nightly，版本见根目录 [rust-toolchain.toml](rust-toolchain.toml) |
| 打包依赖 | WiX 5（`dotnet tool install --global wix`） |
| 构建依赖 | CMake 与 NASM（`aws-lc-rs` 的 Windows 汇编后端） |

### 本地检查命令

| 命令 | 覆盖范围 |
| --- | --- |
| `cargo fmt --all --check` | 格式规则 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 静态检查，零警告 |
| `cargo xtask check` | 全部仓库门禁，详见 [quality.md](docs/engineering/quality.md) |
| `cargo xtask check-changelog` | 校验根目录 [CHANGELOG.md](CHANGELOG.md) 格式、分类顺序、版本约束与引用卫生 |
| `cargo xtask verify` | 本地提交前一站式验证：fmt、仓库门禁、clippy、test |

所有 crate 通过 `[lints] workspace = true` 继承根目录 `[workspace.lints]` 与 [rustfmt.toml](rustfmt.toml)。开发构建优化、会话级 `lld-link.exe` 配置、Windows Defender 排除项及 `cargo xtask` 参数细节见 [testing.md](docs/engineering/testing.md)。

## 架构原则与编码规范

1. **高内聚低耦合**：核心职责收敛在对应 crate（`cairn-core`、`cairn-service`、`cairn-client`、`cairn-app`、`cairn-ntfs`）。跨模块协作使用清晰的强类型接口或 IPC 协议，杜绝循环依赖与跨层穿透。
2. **根因修复**：替换旧方案时直接收敛到当前实现，不保留历史兼容层；同步清理废弃代码与测试。
3. **真实边界防御**：在 Win32 API、MFT 解析、命名管道 IPC 与用户输入边界执行必要校验，不用静默降级或吞错掩盖异常。
4. **提交与 PR 标题**：使用 `<type>[optional scope]: <description>`（[Conventional Commits](https://www.conventionalcommits.org/)）；PR 标题由 [.github/workflows/pr-title.yml](.github/workflows/pr-title.yml) 强制校验。

## Pull Request 流程

1. **分支策略**：从 `main` 切出具象的功能分支，例如 `feature/xxx` 或 `fix/xxx`。
2. **有效验证**：提交前运行 `cargo xtask verify`；局部快检与提权手工验证方法见 [testing.md](docs/engineering/testing.md)。
3. **提交 PR**：PR 标题、PR 正文与 `CHANGELOG.md` 统一使用英文撰写；按内置 PR 模板填写 `Summary`、`Evidence`、`Merge Danger`、`Related Issues` 与 `Changelog`。

## 变更日志

1. **用户可观测变更**：涉及面向用户的行为新增、变更、性能提升或缺陷修复时，必须在 PR 中以纯英文补充条目到根目录 [CHANGELOG.md](CHANGELOG.md) 的 `## Unreleased` 下（按 `Breaking changes` / `Notable changes` / `New features` / `Improvements` / `Performance improvements` / `Bug fixes` 顺序分组，严禁包含 `#<number>` 或内部实现路径），合入前由 `cargo xtask check-changelog` 校验。
2. **非用户变更**：纯依赖升级（无行为变化）、文档、CI、测试与内部重构请勿添加条目；自动发版工作流契约见 [release.md](docs/engineering/release.md)。

<details>
<summary>English</summary>

## Development Environment

| Item | Requirement |
| --- | --- |
| OS | Windows 10 / 11 (x64) |
| Rust Toolchain | Rust nightly, pinned in [rust-toolchain.toml](rust-toolchain.toml) |
| Packaging | WiX 5 (`dotnet tool install --global wix`) |
| Build Dependencies | CMake and NASM (`aws-lc-rs` Windows assembly backend) |

### Local Check Commands

| Command | Scope |
| --- | --- |
| `cargo fmt --all --check` | Formatting rules |
| `cargo clippy --workspace --all-targets -- -D warnings` | Static analysis with zero warnings |
| `cargo xtask check` | All repository gates; see [quality.md](docs/engineering/quality.md) |
| `cargo xtask check-changelog` | Validate root [CHANGELOG.md](CHANGELOG.md) format, category order, version constraints, and reference hygiene |
| `cargo xtask verify` | Pre-push verification: `fmt`, repository gates, `clippy`, and `test` |

All crates inherit `[workspace.lints]` and [rustfmt.toml](rustfmt.toml) via `[lints] workspace = true`. For dev-build settings, session-scoped `lld-link.exe` setup, Windows Defender exclusions, and `cargo xtask` flags, see [testing.md](docs/engineering/testing.md).

## Architecture and Coding Standards

1. **High cohesion, low coupling**: Keep core responsibilities isolated inside their crates (`cairn-core`, `cairn-service`, `cairn-client`, `cairn-app`, `cairn-ntfs`), and collaborate through strongly typed interfaces or IPC contracts.
2. **Root-cause fixes**: Converge directly to the current implementation when replacing old approaches without keeping compatibility shims, and remove obsolete code and tests together.
3. **Boundary validation**: Validate inputs and errors at Win32 API, MFT parsing, named pipe IPC, and user-input boundaries instead of swallowing errors or silently degrading.
4. **Commits and PR titles**: Follow [Conventional Commits](https://www.conventionalcommits.org/) (`<type>[optional scope]: <description>`); PR titles are enforced by [.github/workflows/pr-title.yml](.github/workflows/pr-title.yml).

## Pull Request Workflow

1. **Branching**: Create a descriptive branch from `main` (such as `feature/xxx` or `fix/xxx`).
2. **Verification**: Run `cargo xtask verify` before submitting; see [testing.md](docs/engineering/testing.md) for scoped checks and elevated manual verification.
3. **PR Submission**: Write PR titles, PR descriptions, and `CHANGELOG.md` in English, and fill in `Summary`, `Evidence`, `Merge Danger`, `Related Issues`, and `Changelog` in the PR template.

## Changelog

1. **User-facing changes**: For user-observable feature additions, behavior changes, performance gains, or bug fixes, add English entries under `## Unreleased` in root [CHANGELOG.md](CHANGELOG.md) using the ordered categories `Breaking changes`, `Notable changes`, `New features`, `Improvements`, `Performance improvements`, and `Bug fixes` (without `#<number>` references or internal paths); `cargo xtask check-changelog` enforces these rules.
2. **Non-user-facing changes**: Omit entries for pure dependency bumps (with no behavior change), docs, CI, tests, or internal refactoring. For release workflow contracts, see [release.md](docs/engineering/release.md).

</details>

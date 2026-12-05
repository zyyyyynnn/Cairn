# 贡献指南 / Contributing

Cairn 使用 Rust 与 GPUI 构建 Windows 高性能本地文件搜索与索引工作台。参与开发与提交变更时，请遵循以下工程约定与工作流程。

## 开发环境准备

| 项目 | 要求 |
| --- | --- |
| 操作系统 | Windows 10 / 11（x64） |
| Rust 工具链 | Rust nightly，版本见根目录 `rust-toolchain.toml` |
| 打包依赖 | WiX 5（`dotnet tool install --global wix`） |
| 构建依赖 | CMake 与 NASM（`aws-lc-rs` 的 Windows 汇编后端） |

### 环境检查

| 命令 | 覆盖范围 |
| --- | --- |
| `cargo fmt --all --check` | 格式规则 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 静态检查，零警告 |
| `cargo xtask check` | 八项轻量仓库门禁；默认全部执行并汇总，`--fail-fast` 遇首个失败停止 |
| `cargo xtask check-changelog` | 校验根目录 `CHANGELOG.md` 格式、分类顺序、版本约束与引用卫生 |
| `cargo xtask verify` | 本地提交前验证：fmt、仓库门禁、clippy、test；默认 fail-fast |

`cargo xtask` 是仓库 `.cargo/config.toml` 中的轻量别名，仅用于无需 `bench` / `package` 特性的快速命令。`bench-query` 与 `package` 仍使用 `cargo run -p xtask -- ...`。

所有 crate 通过 `[lints] workspace = true` 继承根目录 `[workspace.lints]` 与 `rustfmt.toml`。未编写 `// SAFETY:` 的 `unsafe` 块与未显式隔离的 `unsafe` 调用会被拒绝。

### 本地构建与调试

根 `Cargo.toml` 的 `[profile.dev]` 使用 `debug = "line-tables-only"`，保留 panic 的文件与行号堆栈，同时减少调试信息体积。需要查看局部变量时，临时设置 `CARGO_PROFILE_DEV_DEBUG=true`。

优先使用系统或包管理器维护的独立 `lld-link.exe`。若复用工具链自带的 `rust-lld.exe`，建议只在 Cairn 开发会话中设置 `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER`；
写入用户级 `%USERPROFILE%\.cargo\config.toml` 会作用于本机全部 Rust 项目，且 `rustup` 升级后需要刷新静态副本。
Windows Defender 排除项只在管理员会话中可靠读取和修改，详见 [testing.md](docs/engineering/testing.md)。

## 架构原则与编码规范

1. **高内聚低耦合**：核心职责收敛在对应 crate（`cairn-core`、`cairn-service`、`cairn-client`、`cairn-app`、`cairn-ntfs`）。跨模块协作使用清晰的强类型接口或 IPC 协议，杜绝循环依赖与跨层穿透。
2. **根因修复**：替换旧方案时直接收敛到当前实现，不保留历史兼容层；同步清理废弃代码与测试。
3. **真实边界防御**：在 Win32 API、MFT 解析、命名管道 IPC 与用户输入边界执行必要校验，不用静默降级或吞错掩盖异常。
4. **提交信息**：提交历史遵循 [Conventional Commits](https://www.conventionalcommits.org/)：

```text
<type>[optional scope]: <description>

示例:
  feat(core): implement USN journal transaction boundary recovery
  fix(app): resolve table row selection jump on scroll reconciliation
  perf(ntfs): streamline MFT record attribute decompression
  docs(arch): clarify IPC message frame sequencing
```

## Pull Request 流程

1. **分支策略**：从 `main` 切出具象的功能分支，例如 `feature/xxx` 或 `fix/xxx`。
2. **有效验证**：确保通过本地编译检查与全量测试：

```powershell
cargo xtask verify
```

局部快检可使用 `cargo xtask verify -p cairn-app`；`--keep-going` 继续执行后续顶层命令，`--skip-tests` 跳过测试。测试分层、价值判定与需要提权的人工验证见 [testing.md](docs/engineering/testing.md)。

3. **提交 PR**：PR 标题、PR 正文与 `CHANGELOG.md` 统一使用英文撰写；仓库内置 PR 模板，按以下字段填写：

| 字段 | 内容 |
| --- | --- |
| Summary | 变更逻辑，以及调用树或组件树示意 |
| Evidence | 变更前后的对比证据，例如测试通过日志或截图 |
| Merge Danger | 风险门级（单向门 / 双向门）与影响面（Blast Radius） |
| Changelog | 用户可观测变更同步更新 `CHANGELOG.md`；纯依赖、文档、CI 或内部重构可省略 |

## 变更日志与自动发版

1. **何时更新 `CHANGELOG.md`**：涉及面向用户的行为新增、变更、性能提升或缺陷修复时，必须在 PR 中同步补充英文条目到根目录 `CHANGELOG.md` 的 `## Unreleased` 节下；纯依赖升级（无行为变化）、文档、CI、测试与内部重构不写入。
2. **写法与分类约束**：
   - 严格按顺序仅保留有条目的分组：`### Breaking changes`、`### Notable changes`、`### New features`、`### Improvements`、`### Performance improvements`、`### Bug fixes`。
   - 仅描述用户可观测的最终行为：Breaking 用 `Remove ...` / `Disable ...` / `<Surface> now ...` 并附迁移步骤；New features 用 `Add ...`；Improvements 用祈使动词；Performance 用 `Speed up ...` / `Reduce ...`；Bug fixes 用 `<Surface> now ...` / `<Surface> no longer ...`。
   - 严禁出现 PR 号、Issue 号（`#<number>`）、内部文件路径或内部实现细节；合入前由 `cargo xtask check-changelog` 校验。
3. **自动发版流程**：当携带 `## Unreleased` 条目的 PR 合入 `main` 后，工作流自动递增 `Cargo.toml` 补丁号、同步 `Cargo.lock`、将 `## Unreleased` 切分为 `## [X.Y.Z] - YYYY-MM-DD`，并在固定分支 `release/prepare` 上滚动维护 PR（`chore(release): prepare vX.Y.Z`）。合并该 Release PR 即自动创建 `vX.Y.Z` Tag、构建 Windows 安装包并发布 GitHub Release。

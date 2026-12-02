# 贡献指南 / Contributing

Cairn 使用 Rust 与 GPUI 构建 Windows 高性能本地文件搜索与索引工作台。参与开发与提交变更时，请遵循以下工程约定与工作流程。

## 开发环境准备

| 项目 | 要求 |
| --- | --- |
| 操作系统 | Windows 10 / 11（x64） |
| Rust 工具链 | Rust stable，版本见根目录 `rust-toolchain.toml` |
| 打包依赖 | WiX 5（`dotnet tool install --global wix`） |
| 构建依赖 | CMake 与 NASM（`aws-lc-rs` 的 Windows 汇编后端） |

### 环境检查

| 命令 | 覆盖范围 |
| --- | --- |
| `cargo fmt --all --check` | 格式规则 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 静态检查，零警告 |
| `cargo run -p xtask -- check` | 国际化、大小、测试、注释、文档、卫生与版本门禁 |
| `cargo test --workspace` | 单元、集成与属性测试 |

所有 crate 通过 `[lints] workspace = true` 继承根目录 `[workspace.lints]` 与 `rustfmt.toml`。未编写 `// SAFETY:` 的 `unsafe` 块与未显式隔离的 `unsafe` 调用会被拒绝。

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
cargo test --workspace
```

测试分层、价值判定与需要提权的人工验证见 [testing.md](docs/engineering/testing.md)。

3. **提交 PR**：仓库内置 PR 模板，按以下字段填写：

| 字段 | 内容 |
| --- | --- |
| Summary | 变更逻辑，以及调用树或组件树示意 |
| Evidence | 变更前后的对比证据，例如测试通过日志或截图 |
| Merge Danger | 风险门级（单向门 / 双向门）与影响面（Blast Radius） |

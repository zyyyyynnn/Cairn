# 测试、门禁与验证

## 1. 本地验证与仓库门禁

| 命令 | 用途 |
| --- | --- |
| `cargo xtask verify` | 提交前一站式校验（`fmt`、`check`、`clippy -D warnings` 与 workspace 测试；选 `cairn-service` 时自动预构建 `CairnWorker`；workspace 测试与 worker 预构建在检测到 Forge 时默认走 Forge，`--cargo` 回退 Cargo/`cargo-nextest` 配 [.config/nextest.toml](../../.config/nextest.toml)；`fmt` 与 `clippy` 仍用 Cargo/LLVM；支持 `-p`/`--skip-tests`/`--keep-going`/`--verbose`）。 |
| `cargo xtask-desktop` | 分层桌面测试：默认 headless 夹具，`--integration` 合成管道集成，`--windows-smoke` Win32 冒烟，`--all` 全跑；`--filter`/`--nsh` 透传 `nsh test`，详见 [frontend.md](frontend.md)。 |
| `cargo xtask check` | 运行全部 8 项轻量门禁（`--fail-fast` 首错即停；`--docs-only` 仅文档相关门禁）。 |
| `cargo doc --workspace --all-features --no-deps` | `RUSTDOCFLAGS=-D warnings` 零警告。 |
| `cargo deny check` | 按 `x86_64-pc-windows-msvc` 校验许可证与漏洞（例外见 [deny.toml](../../deny.toml)）。 |
| `cargo run --release -p xtask --features bench -- bench-query --check` | 内存与查询延迟回归门禁（口径见 [performance.md](performance.md)）。 |

### `xtask check` 8 项门禁

| 顺序 | 门禁 | 约束 |
| --- | --- | --- |
| 1 | `check-i18n` | `zh-CN`/`en-US` `.ftl` 键与插值变量 100% 对齐。 |
| 2 | `check-size` | 单 Rust 文件总行数 ≤ 2000，生产代码 ≤ 1000。 |
| 3 | `check-tests` | 拦截静默跳过、裸 `is_err()`、非虚拟时钟 `sleep`、无兜底条件断言与多余集成测试入口。 |
| 4 | `check-comments` | 强制许可证头；注释仅允许模块/公开 API 文档、邻接 `unsafe` 的 `SAFETY:` 与经验证决策链接（见 [comment_check.rs](../../xtask/src/comment_check.rs)）。 |
| 5 | `check-docs` | 校验必需文档存在、相对链接有效，以及错误码表与 [ipc-security.md](ipc-security.md) 一致。 |
| 6 | `check-hygiene` | 校验 `[workspace.lints]`、`#![forbid(unsafe_code)]` 清单、解析依赖隔离、反抑制 lint、`#[ignore]` 台账同步与文案符号。 |
| 7 | `version` | 校验产品版本唯一来源（`Cargo.toml`/`Cargo.lock`/`CHANGELOG.md`）、MSI 数字格式与 [release.md](release.md) 路径有效。 |
| 8 | `check-changelog` | 校验 `CHANGELOG.md` 结构、分类顺序、无 `#<num>` 引用及有效发布版本/日期。 |

### CI 与本机构建要点

- **CI 分流**（[.github/workflows/ci.yml](../../.github/workflows/ci.yml)）：按改动路径跳过无关引擎/基准作业；Windows Rust lint/文档（clippy/rustdoc）、引擎/服务/桌面 Rust 测试、基准与发布作业通过 `setup-windows-rust` 安装 Forge，使用 `--no-llvm-fallback` 编译，Forge 共享存储放在 runner 临时目录且不进入 R2 target 归档；PR 打包预检降级优化与 MSI 压缩（`CAIRN_MSI_COMPRESSION=none`）以缩短反馈，`merge_group` 与 [release.yml](../../.github/workflows/release.yml) 保持全优化发布配置；Windows 作业接入 R2 槽位缓存，桌面绑定检查和 UI 测试各用独立的 Cargo 目标缓存及 `sccache`（无凭据自动回退）。
- **本机构建开关**：开发调试需完整局部变量时临时设 `CARGO_PROFILE_DEV_DEBUG=true`，快速验包可用 `[profile.release-fast]`，开发期需嵌入图标资源时设非零 `CAIRN_EMBED_WINRES`。建议将仓库目录、`$env:CARGO_HOME` 与 `$env:RUSTUP_HOME` 加入 Windows Defender 排除列表。

### Forge 开发构建与测试

Windows x64 MSVC 本机默认自动探测 `FORGE_HOME` 或 `target/tools/forge-*` 中的 [Forge](https://github.com/0xtlt/forge) 发行包。安装脚本将固定版本校验后默认解压到 `target/tools`，CI 通过 `setup-windows-rust` 指定 runner 临时目录并导出 `FORGE_HOME`、`FORGE_STORE` 与 `PATH`：

```powershell
$env:FORGE_HOME = ./scripts/install-forge.ps1
cargo xtask verify
cargo xtask forge build -p cairn-core
cargo xtask forge test -p cairn-core
```

`cargo xtask verify` 的 worker 预构建与 workspace 测试在检测到 Forge 时默认以隔离目录（`target/forge/store` 与 `target/forge/target`）和 `--no-llvm-fallback` 构建并运行 `forge test --fast`，同时清除 `RUSTC_WRAPPER` 环境变量；`--verbose` 为 Forge 快跑器追加 `--no-capture`，传 `--cargo` 强制回退 Cargo/LLVM。`forge build` 省略 `-p` 时构建整个工作区，`forge test` 支持 `--list`，`--store <目录>` 可跨工作树复用缓存。

[Forge 验证工作流](../../.github/workflows/forge.yml) 并行运行开发命令、完整发布构建、引擎、服务工具和桌面三组清单验证。每组并行导出 Cargo nextest 和 Forge 的测试清单，按二进制标识和测试名比对。Forge 只读复用对应 Rust 测试作业的缓存，Cargo 单独缓存。运行 `./scripts/forge-validation.ps1` 可在本地执行全部验证，追加 `-Stage Desktop` 可单独核对桌面组。

## 2. 测试分层与规则

| 层 | 适用对象 | 位置 |
| --- | --- | --- |
| 纯逻辑 | 值到值计算（AST、排序、预算、过滤、错误码） | `src` 内 `#[cfg(test)]` |
| 公开入口与协议 | crate 公开 API、内存/伪造端口协调与命名管道往返 | `src` 或 `crates/*/tests/` |
| 属性与差分 | 解析无 panic、独立参考实现差分与 `NamePool` 不变量（默认 `PROPTEST_CASES=256`） | `crates/*/tests/` |
| UI 与无障碍 | Headless 夹具、隔离合成管道集成测试与 Win32 实窗冒烟（本地与 CI 统一走 `cargo xtask-desktop`） | [frontend.md](frontend.md) |
| 性能与真机 | `bench-query --check` 与权限/SCM/UAC/MSI/IME 实机验收 | `xtask` / `--ignored` / 手工 |

- **单一层级覆盖**：一个行为在最贴近用户的层级测一次；断言外部可观察契约，禁止生产代码留测试后门（跨模块观测仅用 `#[cfg(test)]` 只读访问器，桌面测试管道覆盖仅在 `#[cfg(not(feature = "application"))]` 下启用）。
- **回归与隔离**：修缺陷先复现红测，重复缺陷须同步溯源并固化回归；临时目录用 `tempfile`，异步测试统一设 30s 超时（虚拟时钟除外）。
- **变异测试**（不阻塞合入，全量经 [.github/workflows/mutants.yml](../../.github/workflows/mutants.yml) 手动触发）：

```powershell
New-Item -ItemType Directory -Force scratch | Out-Null
git diff origin/main --output=scratch/changes.diff
cargo mutants -p cairn-core -p cairn-ntfs --exclude crates/cairn-ntfs/src/volume.rs --exclude crates/cairn-ntfs/src/file_id.rs --exclude crates/cairn-ntfs/src/volume_identity.rs --in-diff scratch/changes.diff
```

## 二进制夹具偏移

测试夹具按以下外部格式偏移构造，与生产解析器共同受测试约束：

| 结构 | 偏移 |
| --- | --- |
| NTFS FILE 记录 | 签名 `0`、USA 偏移 `4`、USA 数 `6`、序列 `0x10`、首属性 `0x14`、标志 `0x16`、已用长度 `0x1C`、记录号 `0x2C`、USA 数组 `48`、扇区尾 `510` / `1022` |
| MFT 属性头 | 类型 `0`、长度 `4`、非驻留标志 `8`、值长度 `16`、值偏移 `20`、驻留值 `24`；非驻留 Runlist 偏移 `32`、分配大小 `40`、实际大小 `48`、Runlist `64` |
| 文件名属性 | 父 FRN `0`、创建时间 `8`、修改时间 `16`、标志 `56`、名称长度 `64`、命名空间 `65`、名称 `66` |
| NTFS 引导扇区 | OEM `3`、每扇区字节 `0x0B`、每簇扇区 `0x0D`、MFT LCN `0x30`、每 MFT 记录簇数 `0x40` |
| USN 记录 | 长度 `0`、主版本 `4`、FRN `8`、父 FRN `16`、时间戳 `32`、原因 `40`、属性 `52`、名称长度 `56`、名称偏移 `58`、名称 `60` |
| 媒体容器夹具 | MP4：`mvhd` timescale `12`/duration `16`，`tkhd` width `76`/height `80`，`mdhd` timescale `12`/duration `16`，`stts` entry_count `4`/sample_count `8`/sample_delta `12`，`hdlr` type `8`，`data` type `3`；BMP：header `14`/width `18`/height `22`；FLAC：sample rate `10–12`/total samples `14–17`；JPEG 使用 SOI/SOF0（`0xFFC0`）；PDF 用 `lopdf` 构造 |

## 3. 真机与权限验证清单

仅真机出现的差异（权限、SCM、UAC、DPI、真实 IME）走人工验证；提权脚本集中一次 UAC 并在结束时恢复服务与临时文件：

- **热键、托盘与自启**：`Ctrl+Alt+Space` 呼出/隐藏（被占用启动提示一次）；关闭到托盘工作集回落，退出客户端服务仍响应；`--autostart` 隐藏启动并可恢复查询。
- **权限与事务**：开启属性索引后用 `CairnCli "probe dimensions:<宽>x<高>"` 验 USN 增量重抽；提权运行 `cargo test -p cairn-service a_secure_write_replaces_only_restricted_contents_and_leaves_no_temporary` 验 `service.toml` ACL；独立目录验证安装/升级/卸载、应用内更新 UAC 与回收站批量操作。
- **中文 IME**（微软拼音、搜狗拼音、微信输入法，覆盖 `1.0×`–`2.0×` 与多屏）：长拼音选词零丢字/零重复、组字期 Backspace/方向/数字键稳定、候选窗贴光标不遮挡输入行、Shift/CapsLock 切换无乱码、已有中文前缀续输光标精确。

## 被忽略的测试

`#[ignore]` 仅用于无法在默认 `cargo test` 中构造前置条件的测试，增删须同步更新本表。

| 测试 | 忽略理由 | 运行方式与前条件 |
| --- | --- | --- |
| `cairn-service` `sync_engine::journal_reconciliation::tests::test_live_scan_reconciles_with_the_real_change_journal` | 需要启用 USN 日志的真实 NTFS 卷，并以管理员身份读取裸卷。 | 提权后执行 `cargo test -p cairn-service test_live_scan_reconciles_with_the_real_change_journal -- --ignored`；`C:` 必须已启用 USN 日志。 |
| `cairn-desktop` `os::tests::a_deleted_file_lists_and_restores_through_the_shell` | 手工验证删除/列举/还原均经 Shell 真实回收站。 | 手动运行 `cargo test -p cairn-desktop a_deleted_file_lists_and_restores_through_the_shell -- --ignored`，会触碰真实回收站中 `cairn-bin-round-trip.txt`。 |
| `cairn-desktop` `update::tests::the_update_check_reaches_the_release_api` | 需要访问 GitHub Releases API。 | WinHTTP 传输、TLS 策略或代理配置变更后，执行 `cargo test -p cairn-desktop the_update_check_reaches_the_release_api -- --ignored` 验证实际请求。 |
| `cairn-setup` `platform::tests::staging_root_is_locked_to_administrators` | 需要管理员权限对安装包暂存目录写入 `SYSTEM` 与 `Administrators` 受保护 DACL。 | 提权后执行 `cargo test -p cairn-setup --features gui staging_root_is_locked_to_administrators -- --ignored`。 |
| `xtask` `package::tests::real_package_builds_msi_and_setup` | 需要 WiX 7、`mt.exe` 与 `target/release` 下的发布二进制。 | 本地构建 release 资产后执行 `cargo test -p xtask --features package real_package_builds_msi_and_setup -- --ignored`。 |
| `xtask` `package::tests::real_signed_package_builds_signed_msi_and_setup` | 本地测试使用一次性自签证书，需要 WiX 7、Windows SDK（`mt.exe`、`signtool.exe`）、PowerShell 7 和可用的 RFC3161 时间戳服务。 | 准备好 `target/release` 下的发布二进制后，执行 `cargo test -p xtask --features package real_signed_package_builds_signed_msi_and_setup -- --ignored`。测试在当前用户证书存储中创建并清理临时证书。 |

# 测试、门禁与验证

本文件是 Cairn 仓库门禁、测试分层、人工验证与 `#[ignore]` 台账的唯一规范来源。

## 本地验证与静态门禁

| 命令 | 用途与规则来源 |
| --- | --- |
| `cargo fmt --all --check` | 根目录 [rustfmt.toml](../../rustfmt.toml) 格式规则。 |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 继承根 [Cargo.toml](../../Cargo.toml) 的 `[workspace.lints]` 与 [clippy.toml](../../clippy.toml)（统一禁止裸 GPUI 颜色构造器，主题色走 `cairn_ui::theme`）。 |
| `cargo doc --workspace --all-features --no-deps` | `RUSTDOCFLAGS=-D warnings` 零警告。 |
| `cargo deny check` | 仅针对 `x86_64-pc-windows-msvc` 校验许可证、漏洞与 yanked 依赖；例外理由见 [deny.toml](../../deny.toml)。 |
| `cargo run --release -p xtask --features bench -- bench-query --check` | release 编译后运行内存与查询延迟回归门禁（阈值见 [performance.md](performance.md)）。 |
| `cargo xtask check` | 运行全部轻量仓库门禁；默认全部执行并汇总，`--fail-fast` 遇首个失败停止。 |
| `cargo xtask check --docs-only` | 仅运行文档、卫生、版本与变更日志等仅文档门禁。 |
| `cargo xtask verify` | 本地提交前一站式入口（依次运行 `fmt`、`repository-gates`、`clippy` 与 `test`；检测到 `cargo-nextest` 时优先使用 [.config/nextest.toml](../../.config/nextest.toml) 运行 `nextest`，未安装时回退 `cargo test`；支持 `-p <crate>`、`--skip-tests`、`--keep-going`、`--fail-fast`）。 |

`cargo xtask` 是 [.cargo/config.toml](../../.cargo/config.toml) 中的轻量别名，不启用 `bench` / `package` 特性；`bench-query` 与 `package` 仍使用 `cargo run -p xtask --features bench -- bench-query ...` 与 `cargo run -p xtask --features package -- package`。`verify <path>` 会把子进程工作目录设置为给定路径。

### `xtask check` 子检查

由 [xtask/src/](../../xtask/src/) 实现，各规则详情与存量基线以源码为准：

| 顺序 | 子检查 | 职责边界 |
| --- | --- | --- |
| 1 | `check-i18n` | 排除测试代码后的中英 `.ftl` 文案键值对齐与插值变量一致性。 |
| 2 | `check-size` | 单文件总行数与纯生产行数上限，并对存量文件实施双向棘轮。 |
| 3 | `check-tests` | 拦截静默跳过、裸 `is_err()` 断言、非虚拟时钟 `sleep`、无兜底条件断言、原始 GPUI 颜色字面量，以及 `doctest = false` 库中的可运行 docstring 代码块与多集成测试入口。 |
| 4 | `check-comments` | 强制许可证头与注释豁免分类（实现见 [comment_check.rs](../../xtask/src/comment_check.rs)）。 |
| 5 | `check-docs` | 校验必需文档页面存在与工作区相对链接可解析。 |
| 6 | `check-hygiene` | 校验 `[workspace.lints]` 继承、纯安全入口 `#![forbid(unsafe_code)]`、`cairn-service` / `cairn-content` 解析依赖隔离、反抑制 lint、`#[ignore]` 台账同步与文案符号规范。 |
| 7 | `version` | 校验产品版本字面量仅存在于 `Cargo.toml`、`Cargo.lock` 与 `CHANGELOG.md`，成员继承 `version.workspace = true`，数字格式满足 MSI 上限，且 [release.md](release.md) §6.1 来源路径有效。 |
| 8 | `check-changelog` | 校验根目录 `CHANGELOG.md` 存在且含 `## Unreleased`、合法 `###` 分类顺序、无 `#<number>` 引用，以及已发布节符合 MSI 版本与有效日期。 |

Rust 注释只保留许可证头、crate/module 文档、公开模块链或重导出可达项的 rustdoc、Clap/工具文档、邻接 `unsafe` 的 `SAFETY:` 契约与经验证决策链接（`bin-only`、`pub(crate)` 与 `#[cfg(test)]` 不属于公开契约），禁用临时标记、编号流水账与阶段标识。

### CI 路径分流

CI（[.github/workflows/ci.yml](../../.github/workflows/ci.yml)）覆盖 `pull_request`、`merge_group`、手动 `workflow_dispatch`，以及 `main` 上锁定文件/工具链/Cargo 配置变更时的自动预热推送，按改动路径分流并维持必需检查 fail-closed：桌面端与纯打包改动跳过引擎测试与查询基准，非 CI 工作流及策略配置改动仅执行仓库门禁、静态检查、依赖策略与轻量 `xtask` 测试，纯 `xtask` 门禁改动仅运行不启用 bench/package 特性的 `xtask` 测试，所有测试作业启用 `NEXTEST_PROFILE=ci`。PR 打包前置作业（`release_engine`、`release_app`、`release_setup`）使用 `lto=off` 与 `opt-level=1`（配 `CAIRN_MSI_COMPRESSION=none` 预检）以缩短反馈；`Benchmark / Query` 保持 `opt-level=3`（PR 下 `lto=off`）保证延迟基准有效；`merge_group`、`workflow_dispatch` 与 [.github/workflows/release.yml](../../.github/workflows/release.yml) 正式发版保持 ThinLTO 与 `opt-level=3`。Windows 作业通过 [.github/actions/cargo-cache](../../.github/actions/cargo-cache/action.yml) 与 [.github/actions/r2-cache](../../.github/actions/r2-cache/action.yml) 接入 Cloudflare R2 固定槽位流式 Zstd 缓存，并行恢复 Rust 工具链、预解压 Cargo 依赖源码与 `target/` 产物，支持同构兄弟槽位冷启动回退，并通过工作区文件 SHA-256 清单恢复未改动源文件的 `mtime` 以跳过未变更工作区 crate 重编：`main` 槽位仅由主线非 PR 作业写入，`pull_request` 只读回退 `main` 并仅写入隔离的 `pr` 槽位（不污染主线与发布），固定槽位原地覆写以严格控制 R2 免费存储与操作额度；R2 凭据缺失时自动回退至 `Swatinem/rust-cache`（`repo-gates` 轻量 Ubuntu 作业同样走该回退路径，`release.yml` 保持只读 `save-cache: false`）。`Release / Package Test` 与发布二进制前置作业并行独立构建安装包测试二进制（`release-fast` profile）并上传，供 `package` 作业执行真实打包测试。R2 凭据齐全时同时启用以 R2 为后端的 `sccache` 编译缓存（探活失败自动降级直连编译），跨锁文件共享 crate 级编译结果。`main` 的发版 PR 维护与 Tag 触发由 [.github/workflows/release-coordinator.yml](../../.github/workflows/release-coordinator.yml) 负责，Tag 打包发布由 [.github/workflows/release.yml](../../.github/workflows/release.yml) 承担，旧 PR 缓存回收与 R2 活跃主线槽位保活由 [.github/workflows/cache-gc.yml](../../.github/workflows/cache-gc.yml) 定期执行。

## 构建产物与本机环境

根 `[profile.dev]` 使用 `debug = "line-tables-only"` 保留堆栈文件名与行号并减小调试体积；查看局部变量时临时设 `CARGO_PROFILE_DEV_DEBUG=true`。`dev-ui` 继承同一配置；本地快速验证发布产物可使用 `[profile.release-fast]`（`opt-level = 1`、`lto = "off"`）配 `CAIRN_MSI_COMPRESSION=none`。

[.cargo/config.toml](../../.cargo/config.toml) 在 `x86_64-pc-windows-msvc` 默认启用工具链内置 `rust-lld` 链接器与并行前端（`--jobs-frontend=2`），[rust-toolchain.toml](../../rust-toolchain.toml) 锁定固定的 nightly 日期以稳定缓存。各构建脚本默认仅在 `release` 或设置非零 `CAIRN_EMBED_WINRES` 时执行 Windows 资源编译与嵌入，减少 `dev` / `test` 增量链接开销。

建议将仓库目录（优先使用 ReFS Dev Drive）、`$env:CARGO_HOME`（回退 `%USERPROFILE%\.cargo`）与 `$env:RUSTUP_HOME`（回退 `%USERPROFILE%\.rustup`）纳入 Windows Defender 排除列表，避免新链接的测试可执行文件与工具链触发实时扫描锁（`os error 32`）；排除项只在管理员会话中可靠读取与写入（先用 `WindowsPrincipal` 判权再检查 `(Get-MpPreference).ExclusionPath`，确认目录后再提权执行 `Add-MpPreference`）。

## 分层测试与强制规则

| 层 | 适用对象 | 位置 | 例子 |
| --- | --- | --- | --- |
| 纯逻辑 | 无系统调用，值到值计算 | `src` 内 `#[cfg(test)]` | 语法 AST、预算计算、排序比较、过滤解析、错误码映射。 |
| 公开入口与协议 | crate 公开函数、协调接口（内存/伪造端口）及命名管道真实往返 | `src` 内或 `crates/*/tests/` | `DirectorySizeIndex::build`、`StartupCoordinator`、`SearchCoordinator`、`RowPresentationCache`、`FrnLookup`、协议帧往返与权限 SDDL。 |
| 属性与差分测试 | 查询解析、通配/正则 DFA/NFA 与目录遍历 | `crates/*/tests/` | 无 panic、以不共享生产词法/AST 的参考实现覆盖 QRY-02 逻辑并与全库精确命中对比、`NamePool` 不变量。 |
| UI 与无障碍 | 无头契约回归（不创建真实窗口） | `cairn-app` 测试 | `StartupCoordinator`、`SearchCoordinator`、AccessKit 角色与键位注册表、列表几何夹具（`SourceRowsHarness` 等）。 |
| 性能与内存门禁 | 10 万条合成语料与 4M 发布前实测 | `xtask bench-query --check` | 指标口径见 [performance.md](performance.md)。 |
| 权限与真机 | 裸盘读取、SCM、UAC、MSI 与 IME | 手工或 `--ignored` | 实机 USN、服务生命周期、输入法实测。 |

一个行为只在一层测一次，放在最接近用户的那一层。

### 价值判定与强制规则

- **外部可观察契约**：断言返回值、协议帧、退出码、错误码与磁盘状态，覆盖临界边界与空态；禁止在生产模块保留服务于单测的可写状态后门或绕行分支，跨模块只读观测使用 `#[cfg(test)]` 无副作用访问器。
- **缺陷回归与三件套**：修复缺陷先复现失败用例；无法自动构造时在 PR 记录一次人工验证并说明原因。重复出现的同类缺陷须同时交付调用现场修复、调用链溯源与重现即变红的回归测试。
- **接口与环境隔离**：新增公开接口同步补测，删除旧实现时同步清理旧测试；测试不依赖执行顺序、真实用户目录与网络，临时目录用 `tempfile`。
- **异步超时**：异步测试须设 30s 超时（`with_test_timeout` 或 `tokio::time::timeout`），禁止无限期 `block_on`（`start_paused = true` 虚拟时钟除外）。
- **属性配额**：`PROPTEST_CASES` 默认 256；发布前深扫本地可调高（如 `PROPTEST_CASES=1024`）。
- **变异测试（不阻塞合入）**：

```powershell
New-Item -ItemType Directory -Force scratch | Out-Null
git diff origin/main --output=scratch/changes.diff
cargo mutants -p cairn-core -p cairn-ntfs --exclude crates/cairn-ntfs/src/volume.rs --exclude crates/cairn-ntfs/src/file_id.rs --exclude crates/cairn-ntfs/src/volume_identity.rs --in-diff scratch/changes.diff
```

完整扫描经 [.github/workflows/mutants.yml](../../.github/workflows/mutants.yml) 手动触发（`workflow_dispatch`，报告保留 7 天）；上述排除文件位于裸卷句柄边界，无管理员条件无法自动构造。

## 二进制夹具偏移

测试夹具按以下外部格式偏移构造；生产解析器与这些偏移共同受对应测试约束。

| 结构 | 偏移 |
| --- | --- |
| NTFS FILE 记录 | 签名 `0`、USA 偏移 `4`、USA 数 `6`、序列 `0x10`、首属性 `0x14`、标志 `0x16`、已用长度 `0x1C`、记录号 `0x2C`、USA 数组 `48`、扇区尾 `510` / `1022` |
| MFT 属性头 | 类型 `0`、长度 `4`、非驻留标志 `8`、值长度 `16`、值偏移 `20`、驻留值 `24`；非驻留 Runlist 偏移 `32`、分配大小 `40`、实际大小 `48`、Runlist `64` |
| 文件名属性 | 父 FRN `0`、创建时间 `8`、修改时间 `16`、标志 `56`、名称长度 `64`、命名空间 `65`、名称 `66` |
| NTFS 引导扇区 | OEM `3`、每扇区字节 `0x0B`、每簇扇区 `0x0D`、MFT LCN `0x30`、每 MFT 记录簇数 `0x40` |
| USN 记录 | 长度 `0`、主版本 `4`、FRN `8`、父 FRN `16`、时间戳 `32`、原因 `40`、属性 `52`、名称长度 `56`、名称偏移 `58`、名称 `60` |
| 媒体容器夹具 | MP4：`mvhd` timescale `12`、duration `16`，`tkhd` width `76`、height `80`，`mdhd` timescale `12`、duration `16`，`stts` count `4` / `8` / `12`，`hdlr` type `8`，`data` type `3`；BMP：header `14`、width `18`、height `22`；FLAC：sample rate `10–12`、total samples `14–17`；JPEG 使用 SOI / APP 标记，PDF 使用 `lopdf` 对象构造 |

## 需要权限的验证与 IME 清单

只有真机才出现的差异（权限、SCM、UAC、DPI、真实输入法）走人工验证。管理员脚本通过一次 `Start-Process -Verb RunAs` 集中执行并写入日志，完成后恢复服务运行并清理临时文件；`CairnService.exe --console` 调试前需先停已安装服务并在结束时恢复。

- **全局热键与托盘**：确认 `Ctrl+Alt+Space` 隐藏/恢复并聚焦；热键被占用时启动提示一次且托盘可用；关闭到托盘后工作集回落，退出时 GUI 与服务均结束。
- **开机自启**：开启后 Run 注册表带 `--autostart`；以 `Cairn.exe --autostart` 启动时隐藏创窗驻留托盘，恢复后查询可用。
- **属性增量重抽（USN）**：开启属性索引后对探针图片增改删，用 `CairnCli "probe dimensions:<宽>x<高>"` 验证结果与 `indexed_records` 同步回落。
- **服务配置安全写入**：`ServiceConfig::save_atomic_secure` 需 `SeRestorePrivilege`（非提权 `apply_config_toml` 返回 `could not persist`；提权运行 `cargo test -p cairn-service admin_only_query` 验证 `service.toml` 所有者与 DACL）。
- **安装、卸载与 UAC**：裸盘 MFT / USN 实机增量、服务安装/卸载与 MSI 升级的真实事务验收。
- **中文输入法（IME）专项清单**（对微软拼音、搜狗拼音与微信输入法，覆盖 `1.0×` / `1.25×` / `1.5×` / `1.75×` 与多显示器缩放）：
  1. 连续输入长拼音并选词上屏，无多余字符、重复字符与丢字；
  2. 组合期间 Backspace、方向键与数字键选词稳定；
  3. 候选窗紧随光标右下，窗口贴底边时安全上翻不遮挡输入行；
  4. 搜索框内反复切换 Shift / CapsLock 中英文模式无乱码；
  5. 已有中文前缀（如 `content:架构 `）时续输拼音，光标与选区精确。

## 被忽略的测试

`#[ignore]` 只用于无法在默认 `cargo test` 中构造前置条件的测试；理由与执行入口随测试登记，新增或删除时同步更新本表。

| 测试 | 忽略理由 | 运行方式与前条件 |
| --- | --- | --- |
| `cairn-service` `sync_engine::content_pipeline::tests::backfill::a_full_backfill_reaches_ready_and_indexes_existing_files` | 测试 spawn 真实 `CairnWorker`，需要先构建 Worker；测试通过 `FixedWorkerProvider` 注入工作区构建的二进制，生产通过 `AdjacentWorkerProvider` 在服务可执行文件旁查找。 | 本地先 `cargo build -p cairn-worker` 再运行 `cargo test -p cairn-service a_full_backfill_reaches_ready_and_indexes_existing_files -- --ignored`。 |
| `cairn-service` `tests::platform_seam::property_index_extracts_through_real_worker_and_recovers_from_corrupt_files` | 测试 spawn 真实 `CairnWorker` 进行扩展属性抽取与损坏文件隔离，需要先构建 Worker。 | 本地先 `cargo build -p cairn-worker` 再运行 `cargo test -p cairn-service --test platform_seam property_index_extracts_through_real_worker_and_recovers_from_corrupt_files -- --ignored`。 |
| `cairn-service` `sync_engine::journal_reconciliation::tests::test_live_scan_reconciles_with_the_real_change_journal` | 需要启用 USN 日志的真实 NTFS 卷，并以管理员身份读取裸卷。 | 提权后执行 `cargo test -p cairn-service test_live_scan_reconciles_with_the_real_change_journal -- --ignored`；`C:` 必须已启用 USN 日志。 |
| `cairn-app` `shell::os::tests::a_deleted_file_lists_and_restores_through_the_shell` | 手工验证：经 Shell 在真实回收站创建并恢复探针文件。 | 仅在改动 Shell 管道时执行 `cargo test -p cairn-app a_deleted_file_lists_and_restores_through_the_shell -- --ignored`；探针限定为临时目录中的 `cairn-bin-round-trip.txt`，不得操作其他回收站项。 |
| `cairn-app` `shell::update::tests::the_update_check_reaches_the_release_api` | 需要访问 GitHub releases API 的真实网络；自动测试环境不保证出网。 | 在网络可用时执行 `cargo test -p cairn-app the_update_check_reaches_the_release_api -- --ignored`；WinHTTP 传输、TLS 策略或代理选型变更后用它确认请求能穿过 TLS 后端与系统代理。 |
| `cairn-setup` `platform::tests::staging_root_is_locked_to_administrators` | 需要管理员权限对安装包暂存目录写入 `SYSTEM` 与 `Administrators` 受保护 DACL。 | 提权后执行 `cargo test -p cairn-setup --features gui staging_root_is_locked_to_administrators -- --ignored`。 |
| `xtask` `package::tests::real_package_builds_msi_and_setup` | 需要 WiX 5、`mt.exe` 与 `target/release` 下的发布二进制。 | 本地构建 release 资产后执行 `cargo test -p xtask --features package real_package_builds_msi_and_setup -- --ignored`。 |
| `xtask` `package::tests::real_signed_package_builds_signed_msi_and_setup` | 需要 WiX 5、`mt.exe`、`signtool.exe`、`pwsh`、可达的 RFC3161 时间戳服务，以及 `target/release` 下已构建的发布二进制（WiX 5 与 Windows SDK 含 `mt.exe` / `signtool.exe`，须以管理员身份安装）；测试创建并删除当前用户存储中的一次性自签测试证书，私钥不写入仓库。 | 先构建 `cairn-service`、`cairn-cli`、`cairn-worker`、`cairn-app`、`cairn-setup-bin` 与 `cairn-install-guard` 的 release 二进制，再执行 `cargo test -p xtask --features package real_signed_package_builds_signed_msi_and_setup -- --ignored`；测试以 test 模式打包，断言 MSI、`CairnSetup.exe` 与从 MSI 解出的 `Cairn.exe` 由同一测试证书签名且未发生 HashMismatch（自签链状态可为 UnknownError）、setup 载荷往返字节一致，并断言篡改外壳一字节后状态为 HashMismatch。本测试不在 CI 精确运行名单内：CI 的安装包预检以未签名模式运行既有打包测试，追加整轮真实打包会重复 WiX 与 release 构建。 |
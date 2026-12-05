# 测试与验证

本文件规定 Cairn 的测试分层、价值判定与验证记录方式。新增或修改行为时，先确定所属层级，再决定测试落点。

## 本地验证入口

| 命令 | 用途 |
| --- | --- |
| `cargo xtask check` | 运行八项轻量仓库门禁；默认全部执行并输出汇总，`--fail-fast` 遇首个失败停止。 |
| `cargo xtask check --docs-only` | 仅运行文档、卫生、版本与变更日志四项门禁。 |
| `cargo xtask verify` | 依次运行 fmt、仓库门禁、clippy 与 workspace test；默认 fail-fast。 |
| `cargo xtask verify -p cairn-app` | 局部快检；clippy 与 test 只针对指定 crate，可重复 `-p`。 |
| `cargo xtask verify --skip-tests` | 跳过 test，保留 fmt、仓库门禁与 clippy。 |
| `cargo xtask verify --keep-going` | 顶层命令失败后继续执行后续阶段。 |

`cargo xtask` 是仓库 `.cargo/config.toml` 中的轻量别名，不启用 `bench` / `package` 特性。`bench-query` 与 `package` 仍使用 `cargo run -p xtask -- ...`。`verify <path>` 会显式把 Cargo 子进程工作目录设置为给定路径。

## 构建产物与本机环境

根 `[profile.dev]` 使用 `debug = "line-tables-only"`，保留 panic 文件与行号堆栈并减少调试信息体积。需要局部变量时临时设置 `CARGO_PROFILE_DEV_DEBUG=true`。`dev-ui` 继承同一 profile。

优先使用系统或包管理器维护的独立 `lld-link.exe`。复用工具链 `rust-lld.exe` 时，可只在当前开发会话注入链接器：

```powershell
$lldDir = Join-Path $env:TEMP 'cairn-lld'
New-Item -ItemType Directory -Force -Path $lldDir | Out-Null
Copy-Item -LiteralPath (Join-Path (rustc --print sysroot) 'lib\rustlib\x86_64-pc-windows-msvc\bin\rust-lld.exe') -Destination (Join-Path $lldDir 'lld-link.exe') -Force
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = Join-Path $lldDir 'lld-link.exe'
```

写入用户级 `%USERPROFILE%\.cargo\config.toml` 会作用于本机全部 Rust 项目，且 `rustup` 升级后需刷新静态副本；不希望影响其他项目时使用上面的会话级变量。

Windows Defender 策略只在管理员会话中可靠读取。先通过 `WindowsPrincipal` 判定管理员身份，再读取 `(Get-MpPreference).ExclusionPath`；
非管理员会话不得把读取失败解释为“未排除”。检查路径时优先使用 `$env:CARGO_HOME`，回退 `%USERPROFILE%\.cargo`。
需要新增排除项时，先确认仓库与 Cargo 目录路径，再由用户按需执行提权后的 `Add-MpPreference`。

## 分层与落点

| 层 | 适用对象 | 位置 | 例子 |
| --- | --- | --- | --- |
| 纯逻辑 | 无系统调用，输入输出都是值 | `src` 内 `#[cfg(test)] mod tests` | 预算计算、排序比较、过滤器解析、错误码映射。 |
| 公开入口 | crate 公开函数与协调器 Seam，使用内存或伪造端口夹具 | `src` 内或 `crates/*/tests/` | `DirectorySizeIndex::build`、`StartupCoordinator`、`SearchCoordinator`、`RowPresentationCache`、`FrnLookup`。 |
| 协议与管道往返 | 真实帧编解码与命名管道请求/响应 | `crates/*/tests/` | 完整往返、版本拒绝、超长帧、超时与取消。 |
| 性能与内存门禁 | 10 万条合成语料的索引字节预算与查询延迟回归 | `xtask bench-query --check` | `IndexMemoryFootprint` 空闲与单列排序态 ≤125 B/record、查询 P95 回归上限 250ms；SM-1 的 400 万条目标由发布前 release 实测。 |
| 权限与真机 | 裸盘读取、服务安装、UAC、MSI | 仅受控手工或 `--ignored` 层 | 实机索引、服务生命周期、同意对话框。 |

一个行为只在一层测一次，放在最接近用户的那一层；下层不重复上层已断言的结果。

### 查询差分

- 以原始查询字符串为输入的朴素参考实现对照生产 `parse_query -> execute_query`，参考实现不共享生产 lexer / AST。
- 随机查询同时断言命中与非命中，避免两侧共享同一缺陷时结果相互抵消。
- 差分测试只建模 QRY-02 的文本文法（AND / OR / 否定 / 分组 / 引号）；QRY-03 的函数、修饰符、通配符与正则值语义由精确命中用例覆盖。
- 端到端查询回归断言精确命中集合，防止查询静默退化为全库。

### `cairn-app` 公开入口

- `CairnApp` 上下文通过 `StartupCoordinator` 与 `TestBootstrapPorts` / `AppRuntimePorts` 注入免副作用端口。
- 覆盖就地重命名的打开、替换与取消（`rename_selected` / `cancel_rename`），查询历史后退（`go_back`），停止查询后的状态与 id（`cancel_in_flight_query`），以及取消后的状态刷新不发起查询（`refresh_results`）。
- 启动去重、搜索防抖取消与每帧渲染缓存通过 `StartupCoordinator`、`SearchCoordinator`、`RowPresentationCache` 以无 OS 真弹窗方式验证。
- 列表几何通过 `#[cfg(test)]` 渲染夹具（`SourceRowsHarness`、`JournalHeaderHarness`、`JournalRowsHarness`）测量真实排布边界，不引入生产后门。

## 价值判定

测试断言聚焦外部可观察结果与关键边界：

- 验证返回值、协议帧、退出码、错误码及磁盘状态。
- 构造有效红绿周期：缺陷修复前先复现失败用例，修复后转绿。
- 覆盖阈值临界点：精确断言预算边界、溢出临界值与空输入状态。
- 保持高信息密度：断言体现业务契约与系统状态，避免针对内部中间状态、常量字面值或源码文本扫描做机械镜像。
- 禁止在生产模块内保留服务于单测的状态后门或行为绕行（可写状态、伪造分支、绕过生产路径）。跨模块测试确需只读观测时，暴露 `#[cfg(test)]` 无副作用访问器或真实只读诊断接口，不改变生产行为。

## 强制规则

| 规则 | 内容 |
| --- | --- |
| 公开入口覆盖 | 行为改动必须在公开入口或显式 Seam 上有测试；私有 helper 测试无法暴露预算、构建与调用方之间的偏差。 |
| 缺陷回归 | 修复缺陷先写能红的测试；该层无法自动构造时，在 PR 记录一次人工验证并说明无法自动化的原因。 |
| 接口同步 | 新增公开接口同步新增测试；删除或收敛实现时同步清理只服务于旧实现的测试与临时钩子。 |
| 环境独立 | 测试不依赖执行顺序、真实用户目录与网络；临时目录统一使用 `tempfile`。 |
| 测试区约束 | 受 `xtask check` 的 `tests_gate` 约束：禁止静默跳过（CI 判定为真时必须 `panic!`）、裸 `assert!(...is_err())`、非虚拟时钟 `thread::sleep` / `tokio::time::sleep`、无 `else` 兜底条件断言与 `cairn_ui::theme` 之外的原始 GPUI 颜色字面量。历史存量按内置双向棘轮登记；新增代码不得抬高基线，清理存量后须同步收缩基线。 |
| 异步超时 | 异步测试必须设置 30s 超时（`with_test_timeout` 或 `tokio::time::timeout`），禁止无限期阻塞的 `block_on`；`start_paused = true` 的虚拟时钟测试除外。 |
| 属性配额 | `PROPTEST_CASES` 分层控制：PR 与日常使用默认 256；发布前深扫在本地提高，例如 `PROPTEST_CASES=1024`。 |
| 变异测试 | 本地先 `New-Item -ItemType Directory -Force scratch \| Out-Null`，再 `git diff origin/main --output=scratch/changes.diff`，随后运行 `cargo mutants -p cairn-core -p cairn-ntfs --exclude crates/cairn-ntfs/src/volume.rs --exclude crates/cairn-ntfs/src/file_id.rs --exclude crates/cairn-ntfs/src/volume_identity.rs --in-diff scratch/changes.diff`。完整扫描经 `.github/workflows/mutants.yml` 手动触发（`workflow_dispatch`，不阻塞 PR，`mutants-report` 保留 7 天），排除项与本地命令一致：这三个文件的变异体落在裸卷句柄与实时卷枚举边界，自动测试无法在无管理员环境构造前置条件。 |

## 二进制夹具偏移

测试中的二进制夹具按以下外部格式偏移构造；生产解析器与这些偏移共同受对应测试约束。

| 结构 | 偏移 |
| --- | --- |
| NTFS FILE 记录 | 签名 `0`、USA 偏移 `4`、USA 数 `6`、序列 `0x10`、首属性 `0x14`、标志 `0x16`、已用长度 `0x1C`、记录号 `0x2C`、USA 数组 `48`、扇区尾 `510` / `1022` |
| MFT 属性头 | 类型 `0`、长度 `4`、非驻留标志 `8`、值长度 `16`、值偏移 `20`、驻留值 `24`；非驻留 Runlist 偏移 `32`、分配大小 `40`、实际大小 `48`、Runlist `64` |
| 文件名属性 | 父 FRN `0`、创建时间 `8`、修改时间 `16`、标志 `56`、名称长度 `64`、命名空间 `65`、名称 `66` |
| NTFS 引导扇区 | OEM `3`、每扇区字节 `0x0B`、每簇扇区 `0x0D`、MFT LCN `0x30`、每 MFT 记录簇数 `0x40` |
| USN 记录 | 长度 `0`、主版本 `4`、FRN `8`、父 FRN `16`、时间戳 `32`、原因 `40`、属性 `52`、名称长度 `56`、名称偏移 `58`、名称 `60` |
| 媒体容器夹具 | MP4：`mvhd` timescale `12`、duration `16`，`tkhd` width `76`、height `80`，`mdhd` timescale `12`、duration `16`，`stts` count `4` / `8` / `12`，`hdlr` type `8`，`data` type `3`；BMP：header `14`、width `18`、height `22`；FLAC：sample rate `10–12`、total samples `14–17`；JPEG 使用 SOI / APP 标记，PDF 使用 `lopdf` 对象构造 |

## 需要权限的验证

只有真机才出现的差异（权限、SCM、UAC、DPI）走人工验证：

1. 把步骤写成脚本，经 `Start-Process -Verb RunAs` 以管理员执行，每一步写入日志文件。
2. 在 PR 的 Evidence 中给出日志关键行与结论。
3. 恢复机器状态：停止的服务重新启动，临时进程退出，临时文件清理。

需要管理员运行的开发入口：`CairnService.exe --console`。先停止已安装的 `CairnService`，验证结束后重新启动。

- **全局热键与托盘**：启动应用后按 `Ctrl+Alt+Space`，前台窗口应隐藏；再次按下应从托盘恢复并聚焦。先用其他程序占用该组合后启动，应用应提示一次，托盘仍可打开窗口。关闭到托盘后，GUI 与服务的内存占用应较查询后下降；退出后 GUI、服务进程与安装服务均应结束。
- **开机自启**：打开“开机自启”后，注册表 Run 值应带 `--autostart`；以 `Cairn.exe --autostart` 启动时窗口不显示、进程驻留托盘，从托盘或热键恢复后查询可用。
- **属性增量重抽（USN）**：安装版服务运行、属性索引开启时，创建、修改并删除一个探针图片，用 `CairnCli "probe dimensions:<宽>x<高>"` 查询。
- **预期结果**：查询结果随文件更新；删除后结果与 `indexed_records` 回落。该路径读取真实 USN 日志，无卷访问的自动测试无法构造。
- **服务配置安全写入**：`ServiceConfig::save_atomic_secure` 的受限 ACL 需要 `SeRestorePrivilege`。
- **非提权路径**：`apply_config_toml` 只可能返回 `could not persist` 拒绝，测试接受该路径。
- **提权路径**：在提权 PowerShell 中执行 `cargo test -p cairn-service admin_only_query` 并确认通过，同时确认 `service.toml` 的所有者与 DACL 已受限。

当前清单：裸盘 MFT / USN 实机索引与增量、服务安装/启动/卸载、UAC 同意对话框的名称与图标、MSI 升级与卸载。

## 被忽略的测试

`#[ignore]` 只用于无法在默认 `cargo test` 中构造前置条件的测试；理由与执行入口随测试登记，新增或删除时同步更新本表。

| 测试 | 忽略理由 | 运行方式与前条件 |
| --- | --- | --- |
| `cairn-service` `sync_engine::content_pipeline::tests::backfill::a_full_backfill_reaches_ready_and_indexes_existing_files` | 测试 spawn 真实 `CairnWorker`，需要先构建 Worker；测试通过 `FixedWorkerProvider` 注入工作区构建的二进制，生产通过 `AdjacentWorkerProvider` 在服务可执行文件旁查找。 | 本地先 `cargo build -p cairn-worker` 再运行 `cargo test -p cairn-service a_full_backfill_reaches_ready_and_indexes_existing_files -- --ignored`。 |
| `cairn-service` `tests::platform_seam::property_index_extracts_through_real_worker_and_recovers_from_corrupt_files` | 测试 spawn 真实 `CairnWorker` 进行扩展属性抽取与损坏文件隔离，需要先构建 Worker。 | 本地先 `cargo build -p cairn-worker` 再运行 `cargo test -p cairn-service --test platform_seam property_index_extracts_through_real_worker_and_recovers_from_corrupt_files -- --ignored`。 |
| `cairn-service` `sync_engine::journal_reconciliation::tests::test_live_scan_reconciles_with_the_real_change_journal` | 需要启用 USN 日志的真实 NTFS 卷，并以管理员身份读取裸卷。 | 提权后执行 `cargo test -p cairn-service test_live_scan_reconciles_with_the_real_change_journal -- --ignored`；`C:` 必须已启用 USN 日志。 |
| `cairn-app` `shell::os::tests::a_deleted_file_lists_and_restores_through_the_shell` | 手工验证：经 Shell 在真实回收站创建并恢复探针文件。 | 仅在改动 Shell 管道时执行 `cargo test -p cairn-app a_deleted_file_lists_and_restores_through_the_shell -- --ignored`；探针限定为临时目录中的 `cairn-bin-round-trip.txt`，不得操作其他回收站项。 |
| `cairn-app` `shell::update::tests::the_update_check_reaches_the_release_api` | 需要访问 GitHub releases API 的真实网络；自动测试环境不保证出网。 | 在网络可用时执行 `cargo test -p cairn-app the_update_check_reaches_the_release_api -- --ignored`；HTTP / TLS 依赖升级后用它确认请求能穿过 TLS 后端与系统代理。 |
| `cairn-setup` `platform::tests::staging_root_is_locked_to_administrators` | 需要管理员权限对安装包暂存目录写入 `SYSTEM` 与 `Administrators` 受保护 DACL。 | 提权后执行 `cargo test -p cairn-setup staging_root_is_locked_to_administrators -- --ignored`。 |
| `xtask` `package::tests::real_package_builds_msi_and_setup` | 需要 WiX 5、`mt.exe` 与 `target/release` 下的发布二进制。 | 本地构建 release 资产后执行 `cargo test -p xtask real_package_builds_msi_and_setup -- --ignored`。 |

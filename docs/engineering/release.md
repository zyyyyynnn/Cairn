# Windows 打包与分发

## 1. 产物与构建

| 产物 | 说明 |
| --- | --- |
| `cairn.msi` | WiX v7 构建（v4 schema），安装 `Cairn.exe`、`CairnService.exe`、`CairnCli.exe`、`CairnWorker.exe`、`CairnUninstall.exe`，内嵌 `CairnInstallGuard.exe`（拒绝 Program Files 外路径）与 `cairn.ico`。 |
| `CairnSetup.exe` | NSH 单文件安装器，尾部追加 `cairn.msi` 载荷，负责路径、进度与提权启动。 |
| `SHA256SUMS.txt` | `dist/` 校验清单。 |
| `latest.json` / `latest.json.sig` | NSH 签名更新清单，包含平台完整包与 OTA 包条目。 |
| `io.github.zyyyyynnn.cairn-<build>.nshpkg` | 与完整包同次发布的签名 OTA 包（纯 TSX 层）。 |
| `Cairn-<version>-windows-x86_64.zip` | 清单中的 Windows 完整包资产，内容为 `CairnSetup.exe`。 |

GitHub Release 上传以上全部产物（`dist/` 另含 `cairn.ico`、`cairn-64.png` 与生成的 WiX 源码 `cairn.wxs`）。

```powershell
./scripts/xtask.ps1 ci-release --smoke
```

- 需将匹配版本的 `nsh.exe` 加入 `PATH`（见 [frontend.md](frontend.md)）；默认输出 `dist/`，`CAIRN_MSI_COMPRESSION`（`none`/`low`/`medium`/`high`/`mszip`）可覆盖压缩级别。
- 流程：`xtask package` 生成 `cairn.wxs` → `mt.exe` 注入 `installer.manifest` → WiX v7 构建 MSI → 追加载荷至 `CairnSetup.exe` → 写出 `SHA256SUMS.txt`；`release.yml` 再执行 `nsh publish` 签 OTA 包、`nsh update-manifest` 写出 `latest.json` 与签名并上传。打包任一步失败保留上次成功产物。

## 2. 安装模式与更新

- **每机器安装**：`CairnSetup.exe` 声明 `requireAdministrator`，MSI 注册 `CairnService`（LocalSystem），`%ProgramData%\Cairn` 与暂存目录 `%ProgramData%\CairnSetup` 均施加仅 SYSTEM / Administrators 的受保护 DACL（无法加固时 release 拒绝继续）。
- **清理规则**：卸载移除服务、IPC、程序目录、机器数据与全部本地用户数据（占用中目录由退出后延迟清理）；升级安装清理旧 `%APPDATA%\Cairn\settings.toml` 与 `%LOCALAPPDATA%\Cairn\logs\`，保留 `%LOCALAPPDATA%\Cairn\updates\`。
- **应用内更新**：以签名清单 `latest.json` 为唯一分发源；`nsh/updater` 先查 OTA 包，再查完整 app。完整包校验清单 SHA-256/大小后交 `CairnSetup.exe` 提权静默安装（`/expected-sha256` 复核），保留 service 停启、MSI 升级、注册表清理与安装守卫。原生安装执行器固定为 `CairnSetup.exe`（perMachine MSI）；NSH archive 替换仅适用于可写安装布局。OTA 包由 `cairn-host` 启动时试运行，首启失败自动回滚，下发受 `minRuntime` 与 nshm `requires` 约束。

### 密钥与 OTA 发布

- `root.secret` 离线保管，永不入库、永不进 CI；`NSH_RELEASE_KEY`、`NSH_RELEASE_CERT`、`NSH_UPDATE_KEY` 仅存 CI secret。当前 release 证书到期日：2027-12-19。
- OTA 发布走 `ota.yml`：build 须高于 shipped build 与已发布 package build，`requires` 中每个扩展版本须与目标 tag 的 `desktop/nsh.lock` 一致，`minRuntime` 不高于目标 tag 的 `nsh-core` 版本；`crates/` 与 `desktop/ext/` 相对目标 tag 有差异时拒绝。发布后须将 build 提交回默认分支 `desktop/nsh.json`，发版协调器递增 `max(nsh.json build, 已发布 package build) + 1`。

## 3. 发布门禁与自动化工作流

发布前须全部通过 `./scripts/xtask.ps1 verify`、`./scripts/xtask.ps1 ci-verify quality`、`cargo deny check` 与 `bench-query --check`（见 [testing.md](testing.md)）。

| 工作流 | 触发事件 | 职责 |
| --- | --- | --- |
| [ci.yml](../../.github/workflows/ci.yml) | `pull_request`、`merge_group`、`workflow_dispatch`、主线锁文件/工具链 `push` | 门禁、静态检查、测试、基准与安装包预检。 |
| [release-coordinator.yml](../../.github/workflows/release-coordinator.yml) | 主线触及 `CHANGELOG.md` / `Cargo.toml`、`workflow_dispatch` | 维护发版 PR（分支 `release/prepare`）与注解 Tag 推送。 |
| [release.yml](../../.github/workflows/release.yml) | `v*.*.*` Tag `push`、`workflow_dispatch` | 校验 Tag 一致性、发布构建并上传 Release 产物（含签名清单与 OTA 包）。 |
| [ota.yml](../../.github/workflows/ota.yml) | `workflow_dispatch` | 对既有 stable Release 发布 OTA 包与签名清单（门禁见 §2）。 |
| [cache-gc.yml](../../.github/workflows/cache-gc.yml) | 每日定时、`workflow_dispatch` | 按全桶预算回收 Forge 缓存并清理已关闭 PR 缓存。 |
| [mutants.yml](../../.github/workflows/mutants.yml) | `workflow_dispatch` | 按需变异测试。 |
| [forge.yml](../../.github/workflows/forge.yml) | 由 PR 工作流调用 | 验证开发命令及[测试清单一致性](testing.md)。 |

[CI](../../.github/workflows/ci.yml) 和标签发布共享[二进制构建](../../.github/workflows/binaries.yml)。引擎、桌面程序和界面字节码并行生成。桌面编译与静态检查只消费同次运行发布的字节码，绑定检查复用生成字节码的工作目录。引擎构建同时产出查询基准和打包工具。安装包作业使用同次运行的工具与程序，验证 WiX 数据库、安装载荷和权限。本地 `ci-release --smoke` 可一次构建和验证 7 个程序，检查版本资源、CLI、Worker 提取和 MSI 内容。

本地、CI 和预热共用 `./scripts/xtask.ps1`。Forge 将编译器绝对路径计入缓存键。预装 stable 与 `rust-toolchain.toml` 锁定版本一致时统一使用 stable 目录，其余情况使用锁定版本目录。

构建和测试的 xtask 引导使用独立目标目录并与业务编译共享 Forge store，按需裁剪 `xtask` 特性以保持业务目标目录冷启动复用；正式与 CI 发布构建统一使用 `lto = false` 与 `FORGE_LTO=local` 的单图谱，并启用 `FORGE_TURBO=1`、`FORGE_LINKER=lld`、有界便携增量包（`FORGE_STORE_INCREMENTAL=1`）与确定性 C/PE 链接参数。CI 在 R2 L2（`FORGE_STORE_S3_*`）之前分层叠加由 `main` 经 `forge store gc` 限容写回的 L1 Actions Cache（含 `FORGE_STORE` 与 Cargo registry）；PR 严格只读两层缓存，main 和发布标签使用受保护环境的读写凭据。手动预热由 main 执行 `cache warm` 并刷新对应 L1 谱系，按引导完成后的远端命中与写入增量验收。用 `cache configure` 检查远端访问，`cache status` 查看用量。

每日维护任务负责删除。全桶达到 8 GB 时，按最后修改时间从早到晚回收 `forge/` 对象，目标为 7.5 GB；同时清理已关闭 PR 缓存，并将 `main` 各 L1 谱系收敛保留最近两代。用 `cache gc --remote --dry-run` 预览回收范围。

### 发布协调状态机

`release-coordinator.yml` 先以只读权限评估状态，仅写操作时 fail-closed 校验 `RELEASE_APP_CLIENT_ID` 与 `RELEASE_APP_PRIVATE_KEY`（私有单仓 GitHub App，最小权限 `Contents` + `Pull requests` 读写，短效令牌作业结束自动撤销）：

| 条件 | 动作 |
| --- | --- |
| `## Unreleased` 非空 | 递增根 `Cargo.toml` 补丁位、更新 `Cargo.lock`、同步 `desktop/nsh.json` 的版本与 build、切分当日发布节并在 `release/prepare` 分支维护发版 PR。 |
| `## Unreleased` 为空且 Tag 不存在 | 校验 `CHANGELOG.md` 存在对应发布节后创建并推送注解 Tag，触发 `release.yml`。 |
| `## Unreleased` 为空且 Tag 已存在 | 空操作成功退出。 |

## 4. 版本与兼容性

- 产品版本单调递增；Tag 固定 `vMAJOR.MINOR.PATCH` 且须与根 `Cargo.toml` 一致（`GITHUB_REF_TYPE=tag` 时 `xtask package` 强校验）。
- MSI `ProductVersion` 仅接受数字三段式（无前导零且符合 `xtask::versioning` 上限）；升级码固定、产品码每构建生成。

### 4.1 版本登记

本表仅登记单一来源与递增规则，数值以源码常量为准。

| 标识 | 单一来源 | 递增规则与消费方 |
| --- | --- | --- |
| 产品版本 | 根 `Cargo.toml` 的 `[workspace.package].version`（成员 `version.workspace = true`） | 发版递增；须与 `vMAJOR.MINOR.PATCH` Tag 及 MSI 规则一致，二进制经 `CARGO_PKG_VERSION` 读取。`desktop/nsh.json` 的 `version` 由发版协调器同步且受 `xtask check` 校验。 |
| NSH build 计数器 | `desktop/nsh.json` 的 `build` | 完整包与 OTA 包共用、只增；发版协调器取 `max(当前值, 已发布 package build) + 1`，OTA 发布后提交回默认值。 |
| 更新签名公钥与包 roots | `crates/cairn-shared/identity.rs` | 与 `desktop/nsh.json` 的 `updater` 块一致（`xtask check` parity 门禁）。 |
| `PROTOCOL_VERSION` | `crates/cairn-protocol/src/message.rs` | wire 布局或消息语义变化时递增；帧头与 `Hello` 校验，`codec::wire_layout` 锁字节。递增须走完整发布。 |
| `INDEX_MAGIC` / `INDEX_VERSION` | `crates/cairn-core/src/index_file.rs` | 索引快照格式变更时递增，旧快照视作不兼容。 |
| `CONTENT_BACKFILL_SCHEMA` | `crates/cairn-service/src/sync_engine/content_pipeline/mod.rs` | 回填标记结构变更时递增，旧标记丢弃重建。 |
| 文件夹文档种子 | `crates/cairn-service/src/sync_engine/content_pipeline/mod.rs`（魔数与 schema） | 结构变更递增 schema；启动由 `crates/cairn-service/src/sync_engine/content_pipeline/status.rs` 校验，不匹配即重建。 |
| installer payload | `crates/cairn-setup/src/payload.rs` | 无版本，与同次构建配套。 |
| MSI 升级码 | `crates/cairn-setup/src/lib.rs` | 固定不变，用于升级识别。 |
| MSI 产品码 | WiX 每构建生成 | 无常量，区分同版本不同构建。 |
| WiX Toolset | `.github/actions/setup-wix/action.yml` 的 `wix-version` 输入默认 | CI 精确锁定该版本；`xtask check_wix` 以源码字面量 `Version::new(7, 0, 1)` 校验非预发行 7.x 下限（不从该默认派生），改版须同步该字面量、错误提示与 `CONTRIBUTING.md` 中的数值。 |
| 服务端配置与客户端偏好 | 无版本；`crates/cairn-service/src/config.rs` 与 `desktop/src/preferences.ts` | 仅做向后兼容字段增补。 |
| `skills-lock.json` `version` | 外部技能锁工具生成 | 不参与运行时版本。 |
| Common Controls assembly version | `crates/cairn-setup-bin/installer.manifest` | Windows 程序集版本，不参与项目版本。 |

技术选型与供应链约束见 [architecture.md](architecture.md)。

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

[发布工作流](../../.github/workflows/release.yml) 签署更新清单与 OTA 包，并将表中产物上传到 GitHub Release。

```powershell
./scripts/xtask.ps1 ci-release --smoke
```

将匹配的 [NSH CLI](frontend.md) 加入 `PATH`。[打包入口](../../xtask/src/package.rs) 默认输出到 `dist/`，失败时保留上次成功的产物。`CAIRN_MSI_COMPRESSION` 可指定压缩级别。

## 2. 安装模式与更新

- **每机器安装**：`CairnSetup.exe` 声明 `requireAdministrator`，MSI 注册 `CairnService`（LocalSystem），`%ProgramData%\Cairn` 与暂存目录 `%ProgramData%\CairnSetup` 均施加仅 SYSTEM / Administrators 的受保护 DACL（无法加固时 release 拒绝继续）。
- **清理规则**：卸载移除服务、IPC、程序目录、机器数据与全部本地用户数据（占用中目录由退出后延迟清理）；升级安装清理旧 `%APPDATA%\Cairn\settings.toml` 与 `%LOCALAPPDATA%\Cairn\logs\`，保留 `%LOCALAPPDATA%\Cairn\updates\`。
- **应用内更新**：以签名清单 `latest.json` 为唯一分发源；`nsh/updater` 先查 OTA 包，再查完整 app。完整包校验清单 SHA-256/大小后交 `CairnSetup.exe` 提权静默安装（`/expected-sha256` 复核），保留 service 停启、MSI 升级、注册表清理与安装守卫。原生安装执行器固定为 `CairnSetup.exe`（perMachine MSI）；NSH archive 替换仅适用于可写安装布局。OTA 包由 `cairn-host` 启动时试运行，首启失败自动回滚，下发受 `minRuntime` 与 nshm `requires` 约束。

### 密钥与 OTA 发布

- `root.secret` 离线保管，永不入库、永不进 CI；`NSH_RELEASE_KEY`、`NSH_RELEASE_CERT`、`NSH_UPDATE_KEY` 仅存 CI secret。当前 release 证书到期日：2027-12-19。
- OTA 发布走 `ota.yml`：build 须高于 shipped build 与已发布 package build，`requires` 中每个扩展版本须与目标 tag 的 `desktop/nsh.lock` 一致，`minRuntime` 不高于目标 tag 的 `nsh-core` 版本；`crates/` 与 `desktop/ext/` 相对目标 tag 有差异时拒绝。发布后须将 build 提交回默认分支的 `desktop/nsh.json`。

## 3. 发布门禁与自动化工作流

发布前须全部通过 `./scripts/xtask.ps1 verify`、`./scripts/xtask.ps1 ci-verify quality`、`cargo deny check` 与 `bench-query --check`（见 [testing.md](testing.md)）。

| 工作流 | 职责 |
| --- | --- |
| [ci.yml](../../.github/workflows/ci.yml) | 门禁、静态检查、测试、基准与安装包预检。 |
| [release-coordinator.yml](../../.github/workflows/release-coordinator.yml) | 维护发版分支 `release/prepare` 和注解标签。 |
| [release.yml](../../.github/workflows/release.yml) | 校验标签并发布安装程序、签名清单和 OTA 包。 |
| [ota.yml](../../.github/workflows/ota.yml) | 为已有稳定版本发布 OTA 包与签名清单。 |
| [cache-gc.yml](../../.github/workflows/cache-gc.yml) | 按全桶预算回收 Forge 缓存，清理已关闭 PR 的缓存。 |
| [mutants.yml](../../.github/workflows/mutants.yml) | 运行变异测试。 |
| [forge.yml](../../.github/workflows/forge.yml) | 验证开发命令和[测试清单一致性](testing.md)。 |

### 构建与缓存

MSVC 发布程序保留行号和同名 PDB 引用。依赖与构建工具共用无 PDB 的链接配置，避免将链接器的绝对输入路径写进跨目录复用的产物。

[CI](../../.github/workflows/ci.yml) 和标签发布共用[二进制构建](../../.github/workflows/binaries.yml)。引擎、桌面程序与字节码并行构建。引擎程序上传后，查询基准和安装包验证可并行运行，两项检查均须通过。打包仅使用同次运行的程序与工具。安装工具和引擎程序在运行器临时目录准备。Forge 会把编译目录中的外部写入视为过程宏副作用。桌面编译和静态检查共享字节码，绑定检查复用对应工作目录。本地冒烟检查覆盖七个程序的版本资源、CLI 启动、Worker 提取与 MSI 内容。

[统一入口](../../scripts/xtask.ps1) 用本地 Forge store 引导 xtask。业务构建复用该 store，在启用 R2 时为同步传输预留并发容量，显式并发设置优先。Forge 缓存键包含编译器绝对路径，预装 stable 与锁定版本一致时，构建和预热均使用 stable 目录。

PR 只读访问 Actions 缓存（L1）和 R2（L2）。主分支限容后发布 L1 编译单元和依赖源。主分支和发布标签通过受保护环境写入 R2。

- `cache warm <workload> --target snapshot` 刷新 L1，以引导后复用或新增的编译单元验收，R2 保持只读。
- `--target remote` 使用干净的运行器直接验证 R2，必须有远端命中或上传。用 `cache configure` 检查访问权限，`cache status` 查看用量。

每日维护任务负责删除。全桶达到 8 GB 时，按最后修改时间从早到晚回收 `forge/` 对象，目标为 7.5 GB；同时清理已关闭 PR 缓存，并将 `main` 各 L1 谱系收敛保留最近两代。用 `cache gc --remote --dry-run` 预览回收范围。

### 发布协调状态机

`release-coordinator.yml` 先以只读权限评估状态，仅写操作时 fail-closed 校验 `RELEASE_APP_CLIENT_ID` 与 `RELEASE_APP_PRIVATE_KEY`（私有单仓 GitHub App，最小权限 `Contents` + `Pull requests` 读写，短效令牌作业结束自动撤销）：

| 条件 | 动作 |
| --- | --- |
| `## Unreleased` 非空 | 协调器递增 `desktop/nsh.json` 的补丁版本与 build，切分发布节，在 `release/prepare` 分支维护发版 PR。 |
| `## Unreleased` 为空且 Tag 不存在 | 校验 `CHANGELOG.md` 存在对应发布节后创建并推送注解 Tag，触发 `release.yml`。 |
| `## Unreleased` 为空且 Tag 已存在 | 空操作成功退出。 |

## 4. 版本与兼容性

- 产品版本单调递增。发布标签采用 `vMAJOR.MINOR.PATCH`，打包前校验标签与产品版本一致。
- MSI `ProductVersion` 仅接受数字三段式（无前导零且符合 `xtask::versioning` 上限）。

### 4.1 版本登记

| 标识 | 单一来源 | 递增规则与消费方 |
| --- | --- | --- |
| 产品版本 | `desktop/nsh.json` 的 `version` | Windows 资源、安装包、更新器与发布标签使用同一产品版本。发布程序在构建时嵌入版本，NSH 开发宿主从当前工作区读取。私有包的 Cargo 身份独立于产品版本。 |
| NSH build 计数器 | `desktop/nsh.json` 的 `build` | 完整包与 OTA 包共享递增计数器。发版协调器取 `max(当前值, 已发布 package build) + 1`。 |
| 更新签名公钥与包 roots | `crates/cairn-shared/identity.rs` | 与 `desktop/nsh.json` 的 `updater` 块一致（`xtask check` parity 门禁）。 |
| `PROTOCOL_VERSION` | `crates/cairn-protocol/src/message.rs` | wire 布局或消息语义变化时递增；帧头与 `Hello` 校验，`codec::wire_layout` 锁字节。递增须走完整发布。 |
| `INDEX_MAGIC` / `INDEX_VERSION` | `crates/cairn-core/src/index_file.rs` | 索引快照格式变更时递增，旧快照视作不兼容。 |
| `CONTENT_BACKFILL_SCHEMA` | `crates/cairn-service/src/sync_engine/content_pipeline/mod.rs` | 回填标记结构变更时递增，旧标记丢弃重建。 |
| 文件夹文档种子 | `crates/cairn-service/src/sync_engine/content_pipeline/mod.rs`（魔数与 schema） | 结构变更递增 schema；启动由 `crates/cairn-service/src/sync_engine/content_pipeline/status.rs` 校验，不匹配即重建。 |
| installer payload | `crates/cairn-setup/src/payload.rs` | 无版本，与同次构建配套。 |
| MSI 升级码 | `crates/cairn-setup/src/lib.rs` | 固定不变，用于升级识别。 |
| MSI 产品码 | WiX 每构建生成 | 无常量，区分同版本不同构建。 |
| WiX Toolset | `scripts/install-wix.ps1` | CI 固定 WiX 和 Util 的相同版本。`xtask check_wix` 校验稳定版 7.x 的最低版本和匹配的扩展。 |
| 服务端配置与客户端偏好 | 无版本；`crates/cairn-service/src/config.rs` 与 `desktop/src/preferences.ts` | 仅做向后兼容字段增补。 |
| `skills-lock.json` `version` | 外部技能锁工具生成 | 不参与运行时版本。 |
| Common Controls assembly version | `crates/cairn-setup-bin/installer.manifest` | Windows 程序集版本，不参与项目版本。 |

技术选型与供应链约束见 [architecture.md](architecture.md)。

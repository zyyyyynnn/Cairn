# Windows 打包与分发

## 1. 产物与构建

| 产物 | 说明 |
| --- | --- |
| `cairn.msi` | WiX v7 构建（v4 schema），安装 `Cairn.exe`、`CairnService.exe`、`CairnCli.exe`、`CairnWorker.exe`、`CairnUninstall.exe`，内嵌 `CairnInstallGuard.exe`（拒绝 Program Files 外路径）与 `cairn.ico`。 |
| `CairnSetup.exe` | NSH 单文件安装器，尾部追加 `cairn.msi` 载荷，负责路径、进度与提权启动。 |
| `SHA256SUMS.txt` | `dist/` 校验清单；GitHub Release 上传 `CairnSetup.exe`、`cairn.msi` 与校验清单（`dist/` 另含 `cairn.ico`、`cairn-64.png` 与生成的 WiX 源码 `cairn.wxs`）。 |

```powershell
cargo run -p xtask --features package -- package
```

- 需将匹配版本的 `nsh.exe` 加入 `PATH`（见 [frontend.md](frontend.md)）；默认输出 `dist/`，`CAIRN_MSI_COMPRESSION`（`none`/`low`/`medium`/`high`/`mszip`）可覆盖压缩级别（PR 预检用 `none`）。
- 流程：生成 `cairn.wxs` → `mt.exe` 注入 `installer.manifest` → WiX v7 构建 MSI → 追加载荷至 `CairnSetup.exe`（配证书时签名）→ 写出 `SHA256SUMS.txt`；任一步失败保留上次成功产物。

## 2. 安装模式与更新

- **每机器安装**：`CairnSetup.exe` 声明 `requireAdministrator`，MSI 注册 `CairnService`（LocalSystem），`%ProgramData%\Cairn` 与暂存目录 `%ProgramData%\CairnSetup` 均施加仅 SYSTEM / Administrators 的受保护 DACL（无法加固时 release 拒绝继续）。
- **清理规则**：卸载移除服务、IPC、程序目录、机器数据与全部本地用户数据（占用中目录由退出后延迟清理）；升级安装清理旧 `%APPDATA%\Cairn\settings.toml` 与 `%LOCALAPPDATA%\Cairn\logs\`，保留 `%LOCALAPPDATA%\Cairn\updates\`。
- **应用内更新**：从 GitHub Releases 下载 `CairnSetup.exe` 与 `SHA256SUMS.txt` 并校验 SHA-256，以拒绝写删句柄锁定后提权执行 `CairnSetup.exe /quiet /restart-app /expected-sha256 <hex>`（子进程重验自身哈希并从同一句柄读取 MSI）；LocalAppData 目标版本标记用于在下次启动报告成功或中断。

## 3. 发布门禁与自动化工作流

发布前须全部通过 `cargo xtask verify`、`cargo doc`、`cargo deny check` 与 `bench-query --check`（见 [testing.md](testing.md)）。

| 工作流 | 触发事件 | 职责 |
| --- | --- | --- |
| [ci.yml](../../.github/workflows/ci.yml) | `pull_request`、`merge_group`、`workflow_dispatch`、主线锁文件/工具链 `push` | 门禁、静态检查、测试、基准与安装包预检。 |
| [release-coordinator.yml](../../.github/workflows/release-coordinator.yml) | 主线触及 `CHANGELOG.md` / `Cargo.toml`、`workflow_dispatch` | 维护发版 PR（分支 `release/prepare`）与注解 Tag 推送。 |
| [release.yml](../../.github/workflows/release.yml) | `v*.*.*` Tag `push`、`workflow_dispatch` | 校验 Tag 一致性、发布构建并上传 Release 产物。 |
| [cache-gc.yml](../../.github/workflows/cache-gc.yml) | 每日定时、`workflow_dispatch` | 保活 R2 槽位、按最后修改时间回收 `sccache` 并清理已关闭 PR 缓存。 |
| [mutants.yml](../../.github/workflows/mutants.yml) | `workflow_dispatch` | 按需变异测试。 |
| [forge.yml](../../.github/workflows/forge.yml) | 影响 Rust/Forge 构建或测试清单的 `pull_request`、`workflow_dispatch` | 验证开发命令、完整发布构建及[测试清单一致性](testing.md)。 |

CI 在同一作业中[构建安装器、Guard 和卸载器](../../.github/actions/build-release-binaries/action.yml)。PR 预检关闭 LTO 并降低发布构建的优化等级，手动运行保留完整优化。Forge 共享存储仅在作业内复用。

桌面 UI 测试和绑定检查各自从 R2 恢复 NSH 宿主，由 NSH 校验指纹。对应的原生构建输入变化或宿主归档缺失时，再从 GitHub Actions 恢复对应构建配置的第三方依赖。嵌入界面的构建作业只读复用绑定检查的依赖，两个桌面作业仍独立执行。

Windows 作业用[预编译工具](../../tools/xtask/README.md)并行恢复 Cargo 元数据和 crate 分片。只有全部分片匹配锁文件且覆盖 Windows 全特性依赖时，根工作区才自动启用离线模式。NSH 独立解析生成的工作区。缓存仅在构建成功后写入，非主线分支手动运行 CI 时只读访问 R2。

GC 仅续期登记的目标缓存。对同名且依赖锁、编译配置和目标目录匹配的两份缓存，优先续期 main 副本，PR 副本保留至生命周期到期。

sccache 启动前按全桶用量决定是否允许写入。达到 8 GB 或清单读取失败时只读，已启动的并发作业仍可继续写入。每日 GC 先清理超过 14 天的编译缓存，再从最早修改的对象开始回收到全桶 7.5 GB。`ci-cache/` 与其他对象占用预算，仅 `sccache/` 参与容量淘汰。

### 发布协调状态机

`release-coordinator.yml` 先以只读权限评估状态，仅写操作时 fail-closed 校验 `RELEASE_APP_CLIENT_ID` 与 `RELEASE_APP_PRIVATE_KEY`（私有单仓 GitHub App，最小权限 `Contents` + `Pull requests` 读写，短效令牌作业结束自动撤销）：

| 条件 | 动作 |
| --- | --- |
| `## Unreleased` 非空 | 递增根 `Cargo.toml` 补丁位、更新 `Cargo.lock`、切分当日发布节并在 `release/prepare` 分支维护发版 PR。 |
| `## Unreleased` 为空且 Tag 不存在 | 校验 `CHANGELOG.md` 存在对应发布节后创建并推送注解 Tag，触发 `release.yml`。 |
| `## Unreleased` 为空且 Tag 已存在 | 空操作成功退出。 |

## 4. 版本与兼容性

- 产品版本单调递增；Tag 固定 `vMAJOR.MINOR.PATCH` 且须与根 `Cargo.toml` 一致（`GITHUB_REF_TYPE=tag` 时 `xtask package` 强校验）。
- MSI `ProductVersion` 仅接受数字三段式（无前导零且符合 `xtask::versioning` 上限）；升级码固定、产品码每构建生成。

### 4.1 版本登记

本表仅登记单一来源与递增规则，数值以源码常量为准。

| 标识 | 单一来源 | 递增规则与消费方 |
| --- | --- | --- |
| 产品版本 | 根 `Cargo.toml` 的 `[workspace.package].version`（成员 `version.workspace = true`） | 发版递增；须与 `vMAJOR.MINOR.PATCH` Tag 及 MSI 规则一致，二进制经 `CARGO_PKG_VERSION` 读取。 |
| `PROTOCOL_VERSION` | `crates/cairn-protocol/src/message.rs` | wire 布局或消息语义变化时递增；帧头与 `Hello` 校验，`codec::wire_layout` 锁字节。 |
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

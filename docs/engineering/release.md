# Windows 打包与分发

## 1. 产物

| 产物 | 说明 |
| --- | --- |
| `cairn.msi` | WiX v5 构建的 MSI（源码使用 WiX v4 schema）。 |
| `CairnSetup.exe` | GPUI 安装程序，内嵌 MSI 载荷；负责安装路径、进度与提权启动。 |
| `Cairn.exe` | GPUI 桌面端。 |
| `CairnService.exe` | Windows 后台索引服务（LocalSystem）。 |
| `CairnCli.exe` | 命令行检索工具。 |
| `CairnWorker.exe` | 隔离式文档文本与扩展属性解析子进程。 |
| `CairnUninstall.exe` | 卸载前端。 |
| `CairnInstallGuard.exe` | MSI 自定义动作，拒绝 Program Files 之外的安装目录。 |
| `cairn.ico` | 安装包与应用图标。 |
| `SHA256SUMS.txt` | 发布产物校验和。 |

## 2. 构建

```powershell
cargo run -p xtask --features package -- package
```

- 默认输出目录为 `dist/`；设置 `CAIRN_MSI_COMPRESSION`（`none` / `low` / `medium` / `high` / `mszip`）可覆盖 WiX MSI 压缩级别，PR 预检使用 `none` 以加快打包验证。
- `xtask` 生成 `cairn.wxs`，调用 WiX v5 构建 MSI，把 MSI 追加到 GPUI `CairnSetup.exe`，并写出 `SHA256SUMS.txt`；任一步失败必须保留上一次成功产物。
- 真实 WiX 构建测试需要 WiX 5、`mt.exe` 与 release 二进制，默认标记为 ignored；其余打包测试覆盖旧产物保留、校验和与失败路径。
- 安装包必须封装 `Cairn.exe`、`CairnService.exe`、`CairnCli.exe`、`CairnWorker.exe`、`CairnSetup.exe`、`CairnUninstall.exe`、`CairnInstallGuard.exe` 与 `cairn.ico`。

### 2.1 代码签名模式与环境变量

`xtask package` 的签名模式由 `CAIRN_SIGNING` 控制，未设置或为空时为 `off`，与签名接缝引入前的未签名发布行为一致；Tag 发布不因本节改变默认模式。签名只作用于 staging 副本：`mt.exe` 清单注入后先签入 MSI 的六个 PE 文件（`Cairn.exe`、`CairnService.exe`、`CairnCli.exe`、`CairnWorker.exe`、`CairnUninstall.exe`、`CairnInstallGuard.exe`），再构建并签 MSI、把已签 MSI 追加进 `CairnSetup.exe`、签外壳，最后写 `SHA256SUMS.txt`。签名启用时签名单内文件从 `bin_dir` 真实拷贝而非硬链接；任一签名或自检失败在发布前终止并保留上一次成功产物。`CairnSetup.exe` 的载荷读取以 PE 证书表为界并回扫签名前插入的对齐填充定位页脚，未签名文件的逻辑 EOF 仍为文件长度，页脚格式不变。

| 模式 | 行为 |
| --- | --- |
| `off`（默认） | 不签名；`signtool.exe` 定位失败不阻断（不校验其存在性），发布现行未签名产物。 |
| `test` | 仅本机或 CI 临时环境：用 PowerShell 7 的 `New-SelfSignedCertificate` 在当前用户存储创建一次性代码签名测试证书，签名完成后删除该证书。Tag 语境（`GITHUB_REF_TYPE=tag`）下显式 `test` 会在打包前被拒绝。测试证书无公共信任，Windows 默认不信任，SmartScreen 可能拦截，不代表正式分发信任。 |
| `required` | 使用机器存储中已存在的证书直签：按 `CAIRN_SIGN_THUMBPRINT` 以 thumbprint 选择证书，证书须在此前经独立步骤导入本机存储（口令不得经本工具，签名口令不走命令行）。凭据缺失或工具缺失时在 WiX 构建前失败。持续集成通过仓库变量与机密以同名环境变量透传；PR 预检作业不注入签名机密且保持关闭。 |

| 环境变量 | 说明 |
| --- | --- |
| `CAIRN_SIGNING` | `off`、`test` 或 `required`；未设置或为空按 `off`。 |
| `CAIRN_SIGNTOOL` | `signtool.exe` 路径；未设置时依次查询 PATH 与 Windows Kits 10 中最新版本的 `x64\signtool.exe`，启用签名模式时找不到即失败。 |
| `CAIRN_SIGN_TIMESTAMP_URL` | RFC3161 时间戳服务 URL，签名时以 `/tr <url> /td SHA256` 使用；默认 http://timestamp.digicert.com（Microsoft signtool 文档示例使用的 RFC3161 时间戳服务）。 |
| `CAIRN_SIGN_THUMBPRINT` | 已安装证书的 thumbprint（可含空格或连字符，内部规范化为 40 位十六进制）；`test` 模式不得设置该变量，该模式只使用本次运行创建的一次性证书。 |
| `CAIRN_SIGN_SUBJECT_CONTAINS` | 发布工作流在 `required` 模式打包后复核签名者 Subject 须包含的值，由仓库变量注入；未设置时不做该项复核，`xtask` 本身不读取该变量。 |

每个文件签名后立即自检：`/fd SHA256` 仅用于 `signtool sign` 一步。`required` 模式以 `signtool verify /pa /v` 校验信任链（不带 `/fd`）；`test` 模式的自签链不被公共信任，改以 `Get-AuthenticodeSignature` 自检，状态须在白名单 `Valid` / `UnknownError` 内且签名者 thumbprint 与本次测试证书一致（不区分大小写）。打包配置输出只显示模式、工具路径、时间戳 URL 与凭据种类，不显示 thumbprint 值。正式公共信任的后续路径仅包括免费开源签名通道（资格待核实）与本地测试证书（零成本、无公共信任）；本仓库不采购付费签名服务或证书。
## 3. 安装模式与服务

- 采用每机器（Per-Machine）安装模式；`CairnSetup.exe` 声明 `requireAdministrator`。
- MSI 将 `CairnService`（LocalSystem）注册为服务；数据目录 `%ProgramData%\Cairn` 只允许 SYSTEM / Administrators。
- 暂存目录 `%ProgramData%\CairnSetup` 使用受保护 DACL（SYSTEM / Administrators，所有者 Administrators）。已存在目录会按句柄重新加固；无法加固时 release 拒绝继续。
- 卸载必须停止并移除服务注册、关闭 IPC 监听、删除程序目录与产品数据；机器级数据覆盖所有本地 profile。
- `CairnService --console` 仅供开发验证；生产环境不得以 console 进程替代服务。

## 4. 更新

- 应用从 GitHub Releases 读取最新稳定版，下载 `CairnSetup.exe` 与 `SHA256SUMS.txt`，校验 SHA-256。
- 启动前以拒绝写入/删除的句柄锁住已校验安装器。`CairnSetup.exe /quiet /restart-app /expected-sha256 <hex>` 在提权启动后重新校验自身哈希，并从同一拒绝替换的句柄读取 MSI 载荷。
- 目标版本写入 LocalAppData 标记；安装未完成时下次启动报告中断，成功时报告新版本。

## 5. 发布状态

- 代码签名接缝已接入 `xtask package`（模式与环境变量见 §2.1）；默认 `off` 仍生成未签名 MSI、`CairnSetup.exe` 与 `SHA256SUMS.txt`，正式公共信任不在当前默认发布内。
- 产品版本取自根 `Cargo.toml`；升级码由 `cairn-setup` 持有并由 `xtask` 注入打包产物。
- 发布门禁要求全量测试、`cargo fmt --all --check`、`clippy -D warnings`、`cargo doc`、`cargo xtask check`（见 [testing.md](testing.md)）、`xtask bench-query --check` 与 `cargo deny check` 全部通过。

### 5.1 自动化工作流

| 工作流 | 触发事件 | 职责 |
| --- | --- | --- |
| [ci.yml](../../.github/workflows/ci.yml) | `pull_request`、`merge_group`、`workflow_dispatch`、`push`（`main` 触及 `Cargo.lock`、`rust-toolchain.toml` 或 `.cargo/config.toml`） | 仓库门禁、静态检查、全套测试、回归基准与安装包预检。 |
| [release-coordinator.yml](../../.github/workflows/release-coordinator.yml) | `push`（`main` 触及 `CHANGELOG.md` 或 `Cargo.toml`）、`workflow_dispatch` | 基于私有 GitHub App 短效令牌协调发版 PR 维护与版本 Tag 推送。 |
| [release.yml](../../.github/workflows/release.yml) | `push`（`v*.*.*` Tag）、`workflow_dispatch`（指定已有 Tag） | 校验 Tag 一致性、构建发布二进制并上传 GitHub Release 产物。 |
| [cache-gc.yml](../../.github/workflows/cache-gc.yml) | 每四天定时 `schedule`、`workflow_dispatch` | 运行 `maintain.mjs` 保活活跃 R2 槽位并清理过期对象、按 LRU 收敛 `sccache` 前缀，再清理已关闭/合并 PR 的 Actions 缓存并保留开放 PR 缓存。 |
| [mutants.yml](../../.github/workflows/mutants.yml) | `workflow_dispatch` | 按需执行 `cargo mutants` 变异测试。 |

### 5.2 发布协调状态机与令牌

`release-coordinator.yml` 先使用只读权限（`contents: read`）按单一状态机评估发布动作；仅在需要写操作（维护发版 PR 或推送 Tag）时 fail-closed 校验仓库 Secret `RELEASE_APP_CLIENT_ID` 与 `RELEASE_APP_PRIVATE_KEY` 非空（不回退 `GITHUB_TOKEN`），并通过 `actions/create-github-app-token` 签发作业结束后自动撤销的短效安装令牌（仅用于推送与提 PR 认证，发版提交与注解 Tag 的 Git 署名固定为仓库所有者）：

| 条件 | 执行动作 |
| --- | --- |
| `## Unreleased` 含非空条目 | 递增根 `Cargo.toml` 补丁位、更新 `Cargo.lock` 工作区版本、切分当日发布节并恢复空 `## Unreleased`，在发布准备分支维护发版 PR（CI 自动触发）。 |
| `## Unreleased` 为空且当前 Tag 尚不存在 | 校验 `CHANGELOG.md` 存在对应非空发布节后，创建并推送注解 Tag，触发 `release.yml` 打包发布。 |
| `## Unreleased` 为空且当前 Tag 已存在 | 输出日志并直接返回成功，不触发下游作业。 |

- **发布准备分支**：固定维护 `release/prepare`，合入后自动清理。
- **发布 GitHub App 最小权限**：仅限本账号可见的单仓库私有 GitHub App（仅安装于 `zyyyyynnn/Cairn`，关闭 Webhook），授予 `Contents: Read and write` 与 `Pull requests: Read and write`（`Metadata: Read-only` 自动附带）；仓库 Secrets 存放 `RELEASE_APP_CLIENT_ID` 与 `RELEASE_APP_PRIVATE_KEY`，运行时按需签发短效安装令牌并在作业结束后自动撤销，无需人工续期，同时避开 `GITHUB_TOKEN` 防递归限制。

## 6. 版本与兼容性

- 产品版本不得回退；发布有缺陷时以新的补丁版本继续前进。
- 发布 tag 必须为 `vMAJOR.MINOR.PATCH`，并与工作区 `Cargo.toml` 版本一致。应用更新器按 semver 解析 tag，非 semver tag 不会被提供。构建环境声明 `GITHUB_REF_TYPE=tag` 时，`xtask package` 校验 tag 与 workspace 版本一致。
- 各存储格式独立演进，由读取方校验。版本标记的单一来源与递增规则见 §6.1。
- MSI `ProductVersion` 只接受数字三段式。`xtask check` 与 `xtask package` 同时校验数字格式、前导零与字段上限（上限以 `xtask::versioning` 为准）。升级码固定，产品码每构建生成；预发布标签不得直接进入 MSI。

### 6.1 版本登记

本表只登记标识符、单一来源与递增规则，不复制数值；数值在对应常量或 manifest 中维护。

| 标识 | 单一来源 | 递增规则与消费方 |
| --- | --- | --- |
| 产品版本 | 根 `Cargo.toml` 的 `[workspace.package].version`；成员仅 `version.workspace = true` | 发布准备或发布提交提升；tag `vMAJOR.MINOR.PATCH` 必须一致；MSI 数字三段式与字段上限；应用、更新器与安装器通过 `CARGO_PKG_VERSION` 读取。 |
| `PROTOCOL_VERSION` | `crates/cairn-protocol/src/message.rs` | wire 布局或消息语义变化时递增；帧头与 `Hello` 握手校验；`codec::wire_layout` 钉住负载字节。 |
| `INDEX_MAGIC` / `INDEX_VERSION` | `crates/cairn-core/src/index_file.rs` | 索引快照格式变化时递增；旧快照按不兼容处理。 |
| `CONTENT_BACKFILL_SCHEMA` | `crates/cairn-service/src/sync_engine/content_pipeline/mod.rs` | 内容回填标记结构变化时递增；旧标记丢弃并重建。 |
| 文件夹文档种子 | `crates/cairn-service/src/sync_engine/content_pipeline/mod.rs` 的 `FOLDER_DOCUMENT_SEED`、`FOLDER_DOCUMENT_SEED_SCHEMA`、`FOLDER_DOCUMENT_SEED_MAGIC` | 种子结构变化时递增 schema；按 sid 分组、组内与组间排序的源内 frn 集并附校验和；启动恢复时由 `crates/cairn-service/src/sync_engine/content_pipeline/status.rs` 的 `load_folder_document_seed` 解码并核对 sid 集，缺失、损坏或不匹配时丢弃种子并整轮重建。 |
| installer payload | `crates/cairn-setup/src/payload.rs` 的 `MAGIC`（安装器 payload 魔数） | 无版本；xtask 与 setup 使用同一构建产物。 |
| MSI 升级码 | `crates/cairn-setup/src/lib.rs` 的 `MSI_UPGRADE_CODE` | 固定；用于升级识别；不得随构建变化。 |
| MSI 产品码 | WiX 每构建生成 | 不设常量；同版本不同构建靠它区分。 |
| 设置文件 | 无版本；serde 默认值演进 | 只做向后兼容的字段增补。 |
| `skills-lock.json` `version` | 外部技能锁工具生成 | 外部工具 schema，不参与运行时版本。 |
| Common Controls assembly version | `crates/cairn-setup-bin/installer.manifest` | Windows 平台程序集版本，不参与项目版本。 |

外部依赖、`Cargo.lock`、系统工具与技能包的版本不属于项目版本，不在本表控制范围。

## 代码位置

- `xtask/src/package.rs`：WiX MSI、GPUI Setup 封装与 checksum 生成。
- `xtask/src/version_check.rs`：工作区版本唯一来源与字面量扫描门禁。
- `xtask/src/changelog_check.rs`：`CHANGELOG.md` 结构、分类顺序、MSI 版本与引用卫生校验。
- `xtask/src/docs_check.rs`：文档相对链接与必需页面检查。
- `xtask/src/size_check.rs`：Rust 源文件 2000 行上限检查。
- `crates/cairn-app/build.rs`、`assets/icons/`：图标嵌入。

技术选型与供应链约束见 [architecture.md](architecture.md)。

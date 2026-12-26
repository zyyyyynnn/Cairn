# NSH 桌面工程

## 1. 入口与宿主封装

| 程序 | 界面入口 | 原生扩展 |
| --- | --- | --- |
| `Cairn.exe` | `desktop/App.tsx` | `cairn-native`（纯安全桥接，委托 `cairn-desktop` 执行系统操作与服务通信） |
| `CairnSetup.exe` / `CairnUninstall.exe` | `desktop/Setup.tsx` | `cairn-maintenance`（纯安全桥接，按启动模式驱动 `cairn-setup` 事务） |

`cairn-host` 按调用方启用的 Cargo 特性编译和嵌入对应的 NSH 字节码。单独构建主程序或维护程序时只生成相应入口，联合构建时生成两套。各入口只注册自身扩展，静默命令行参数在创建窗口前处理。

## 2. 依赖锁定与源码边界

具体版本号、提交哈希与校验值以各自锁文件为单一事实来源，维护时须遵守以下约束：

- **NSH 四处同步锁定**：Native Shell 版本与校验值须在根 `Cargo.toml`、`crates/cairn-host/Cargo.toml`（`nsh-base`、`nsh-engine`、`nsh-platform-windows` 精确版本）、`crates/cairn-host/build.rs` 与 `.github/actions/setup-windows-rust/action.yml`（含 SHA-256）同步更新；升级 NSH 时须复核 Windows 明暗主题下的[图标着色](https://github.com/longbridge/nsh/pull/5077)与 [Canvas 着色](https://github.com/longbridge/nsh/pull/5078)。
- 应用自行维护 [shadcn-nsh 派生组件](../../desktop/components/NOTICE)，[来源锁](../../desktop/nsh-ui.json)记录上游版本。本地 [nsh-icon](../../desktop/ext/nsh-icon/LICENSE) 与工作区共用 `nsh-core`，按需收录 [Lucide 图标](../../desktop/lib/icons.LICENSE)。
- **主题合并层**：运行时主题按基础层（`desktop/lib/ui/base.ts`）+ WinUI 预设 + 产品覆盖（`desktop/theme.json`）三层合并。

## 3. 窗口生命周期与状态归属

- **单实例与隐藏**：`desktop/nsh.json` 启用单实例，后续参数经 `secondInstance` 转交；关闭到托盘时暂停 `IndexWatch` 并释放行数据与空闲管道连接，保留查询与视口，恢复时重查活动标签。
- **状态分工**：TSX `SearchTab` 持有导航历史、修订号与选区；`cairn-native` 持有服务端会话与分页缓存（128 行/页）；配置与索引状态归 `CairnService`，修改提交须带修订号。
- **弹窗与动效规范**：布局、交互与动效原则维护于 [ui.md](../product/ui.md)；弹窗关闭后焦点返回触发控件，异步提交仅更新发起操作的弹窗。

## 4. 本地命令与验证

将 `nsh.exe` 加入 `PATH`。在 `desktop/` 运行 NSH 命令，在仓库根目录运行 Cargo 命令。

| 命令 | 用途 |
| --- | --- |
| `nsh check` | 校验原生扩展与 TypeScript 类型 |
| `nsh run --target windows` | 启动开发宿主并连接本机 `CairnService` |
| `./scripts/xtask.ps1 test-desktop` | 运行模型测试和无窗口夹具 |
| `./scripts/xtask.ps1 test-desktop --headless` | 运行模型测试、无窗口夹具和模拟服务集成测试 |
| `./scripts/xtask.ps1 test-desktop --integration` | 无窗口运行 `integration/` 用例，通过隔离的命名管道连接模拟服务 |
| `./scripts/xtask.ps1 test-desktop --windows-smoke` | 在真实窗口验证托盘、原生菜单、IME 组字、焦点与选区 |
| `./scripts/xtask.ps1 test-desktop --all` | 模型用例启动宿主后，无窗口与实窗测试并行。实窗用例逐个执行 |

每个集成与实窗测试文件独享模拟服务。仅非 `application` 构建接受 `CAIRN_TEST_PIPE`。连接模拟服务的测试窗口将全局快捷键留给交互式应用。

IME（搜索框、文件夹路径、行内重命名）、150%/200% 多屏缩放与测试分层见 [testing.md](testing.md)。

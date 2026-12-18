# NSH 桌面工程

## 1. 入口与宿主封装

| 程序 | 界面入口 | 原生扩展 |
| --- | --- | --- |
| `Cairn.exe` | `desktop/App.tsx` | `cairn-native`（纯安全桥接，委托 `cairn-desktop` 执行系统操作与服务通信） |
| `CairnSetup.exe` / `CairnUninstall.exe` | `desktop/Setup.tsx` | `cairn-maintenance`（纯安全桥接，按启动模式驱动 `cairn-setup` 事务） |

`cairn-host` 按调用方启用的 Cargo 特性编译和嵌入对应的 NSH 字节码。单独构建主程序或维护程序时只生成相应入口，联合构建时生成两套。各入口只注册自身扩展，静默命令行参数在创建窗口前处理。

## 2. 依赖锁定与源码边界

具体版本号、提交哈希与校验值以各自锁文件为单一事实来源，维护时须遵守以下约束：

- **NSH 三处同步锁定**：Native Shell 版本与校验值须在根 `Cargo.toml`、`crates/cairn-host/build.rs` 与 `.github/actions/setup-windows-rust/action.yml`（含 SHA-256）三处同步更新；升级 NSH 时须复核 Windows 明暗主题下的[图标着色](https://github.com/longbridge/nsh/pull/5077)与 [Canvas 着色](https://github.com/longbridge/nsh/pull/5078)。
- **派生 UI 组件归属**：`desktop/components/ui/` 与 `desktop/lib/ui/` 为随应用维护的派生 `shadcn-nsh` 组件源码（来源锁定于 `desktop/nsh-ui.json`，许可见 `desktop/components/NOTICE`）；`desktop/ext/nsh-icon` 为源自 `nsh-icon` 的本地 nshm，仅保留应用使用的 TSX `<Icon>` 组件（许可见 `desktop/ext/nsh-icon/LICENSE`），继承根工作区精确的 `nsh-core` 版本；Lucide 图标数据位于 `desktop/lib/icons.ts`（源自 `nsh-icon-lucide`，仅保留实际使用的图标，许可见 `desktop/lib/icons.LICENSE`）。
- **主题合并层**：运行时主题按基础层（`desktop/lib/ui/base.ts`）+ WinUI 预设 + 产品覆盖（`desktop/theme.json`）三层合并。
- **测试边界**：`desktop/tests/`（不含子目录）为 headless 夹具测试，`desktop/tests/windows/` 为 `--target windows` 实窗冒烟（覆盖 Win32 托盘、原生菜单、IME 组字与键盘焦点/选区边界）；`desktop/tests/integration/` 经 `CAIRN_TEST_PIPE`（仅非 `application` 构建启用）连接 `xtask` 的 `desktop-tests` 特性内置合成命名管道服务，在本地与 CI 均以 headless 运行。使用合成管道的实窗测试保留系统快捷键给交互式应用。

## 3. 窗口生命周期与状态归属

- **单实例与隐藏**：`desktop/nsh.json` 启用单实例，后续参数经 `secondInstance` 转交；关闭到托盘时暂停 `IndexWatch` 并释放行数据与空闲管道连接，保留查询与视口，恢复时重查活动标签。
- **状态分工**：TSX `SearchTab` 持有导航历史、修订号与选区；`cairn-native` 持有服务端会话与分页缓存（128 行/页）；配置与索引状态归 `CairnService`，修改提交须带修订号。
- **弹窗与动效规范**：布局、交互与动效原则维护于 [ui.md](../product/ui.md)；弹窗关闭后焦点返回触发控件，异步提交仅更新发起操作的弹窗。

## 4. 本地命令与验证

在仓库根目录或 `desktop/` 运行（需将 `nsh.exe` 加入 `PATH`）：

| 命令 | 用途 |
| --- | --- |
| `nsh check`（`desktop/`） | 校验原生扩展与 TypeScript 类型 |
| `nsh run --target windows`（`desktop/`） | 启动开发宿主并连接本机 `CairnService` |
| `cargo xtask-desktop` | 运行 `desktop/tests/` 顶层全部 headless 夹具 |
| `cargo xtask-desktop --integration` | 通过隔离合成管道运行 `desktop/tests/integration/` |
| `cargo xtask-desktop --windows-smoke` | 运行 `desktop/tests/windows/` 下的 Win32 `--target windows` 实窗冒烟 |
| `cargo xtask-desktop --all` | 依次执行 headless 夹具、合成集成与 Win32 冒烟（与 CI 一致） |

IME（搜索框、文件夹路径、行内重命名）、150%/200% 多屏缩放与测试分层见 [testing.md](testing.md)。

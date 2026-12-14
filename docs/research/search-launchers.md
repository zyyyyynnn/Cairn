# 搜索与启动器调研：Listary、Flow Launcher、PowerToys Run

> 外部产品研究档案；Cairn 规范见 [SPEC.md](../SPEC.md)，索引见 [README.md](README.md)。

## 1. 横向对比

| 维度 | Listary | Flow Launcher | PowerToys Run（→ Command Palette） |
| --- | --- | --- | --- |
| 定位 | 即时文件搜索 + 对话框跳转 | MIT 插件启动器 | 微软官方启动器（v2 演进为独立 Command Palette） |
| 最新线（调研期） | 6.3.5.94 稳定 / V7 7.1.0.45 Beta | v2.1.4（.NET 9 + WPF） | v0.102.2933.0（Run 仅维护，v2 用 WinAppSDK/AOT） |
| 文件索引层 | 自建 NTFS 索引（Rust 重写，实时监控 + 非可靠路径定时扫描） | 不自建（默认 Windows Index，可选 Everything3 SDK IPC） | 不自建（OLE DB 查 Windows Search `SystemIndex`） |
| 特色交互 | 双击 `Ctrl`、保存/打开对话框 Quick Switch（`Ctrl+G`） | `Alt+Space`、Dialog Jump（`Alt+G`）、路径 `>` 递归、双拼 | `Alt+Space`、直接激活前缀（`?`/`.`/`>` 等）、快慢插件分级 |
| 性能公开口径 | 宣称毫秒级；V7 较 7.0 内存降 34%（约 50 MB），无绝对基准 | 无公开基准 | 无公开基准；架构规定快查询插件 < 100ms |
| 许可 | 免费个人 / Pro $19.95（含暗色、高级语法、网络盘） | MIT | MIT |

## 2. 单品要点

### Listary
- **索引与新鲜度**：自动索引本地 NTFS 分区（初扫 1–2 分钟），非 NTFS 与网络盘手动配置重扫；提供“Last updated”时间戳验证监控是否生效（[Index Options](https://help.listary.com/options-index)）。
- **语法与集成**：支持全拼/首字母（6.0+）及 V7 轻量语法（`ext:`/`size:`/`date:`）；核心差异化是针对系统文件对话框与第三方文件管理器的 Quick Switch（[Quick Switch](https://help.listary.com/quick-switch)、[Integration](https://help.listary.com/options-integration)）。

### Flow Launcher
- **双引擎委托**：Explorer 插件独立配置名称/目录/内容引擎，默认关闭 Everything 内容搜索（注释说明因其较慢）并在结果区提供一键开启；引擎不可用抛显式错误并可引导安装 Everything（[SearchManager.cs](https://github.com/Flow-Launcher/Flow.Launcher/blob/dev/Plugins/Flow.Launcher.Plugin.Explorer/Search/SearchManager.cs)、[Settings.cs](https://github.com/Flow-Launcher/Flow.Launcher/blob/dev/Plugins/Flow.Launcher.Plugin.Explorer/Settings.cs)）。
- **路径导航**：路径串直接导航，`C:\dir\>` 递归枚举子目录；内置插件市场（C#/Python/F#/Node.js）与 Dialog Jump（[v2.0.0 notes](https://github.com/Flow-Launcher/Flow.Launcher/releases/tag/v2.0.0)）。

### PowerToys Run
- **快慢两段查询**：Windows Search 插件先以 `CONTAINS` 快查上屏，再以 `LIKE` 慢查补全；未开启 Windows 增强索引时在结果区警告并引导设置（[indexer.md](https://github.com/microsoft/PowerToys/blob/main/doc/devdocs/modules/launcher/plugins/indexer.md)、[architecture.md](https://github.com/microsoft/PowerToys/blob/main/doc/devdocs/modules/launcher/architecture.md)）。
- **v2 演进信号**：微软另建 Command Palette（`Win+Alt+Space`，[overview](https://learn.microsoft.com/en-us/windows/powertoys/command-palette/overview)），旧 Run 仅收维护修复。

## 3. 对 Cairn 的可借鉴点

1. **引擎不可用显式化与就地恢复**（Flow / PowerToys）：引擎未就绪或内容索引关闭时，在结果位直接给出状态说明与恢复/开启入口（对应 SVC-04、CNT-01）。
2. **索引新鲜度可观测**（Listary）：对非实时路径显式降级并暴露最新同步状态，与 Cairn 零静默过期原则一致（IDX-07）。
3. **快慢路径分级与可中断**（PowerToys Run）：文件名快路径与内容布尔慢路径分离，输入即取消过期查询（QRY-01/QRY-06/CNT-06）。
4. **窗口形态与 P2 候选**：Cairn 定位为完整高密度表格工作台（UI-01），不转向小窗启动器；对话框路径跳转（Quick Switch / Dialog Jump）与按使用习惯调权保留为 P2 评估项。

## 4. 一手来源

- Listary：[官网](https://www.listary.com/)、[Changelog](https://help.listary.com/changelog)、[V7 Beta](https://help.listary.com/v7/changelog-beta)、[Pro](https://www.listary.com/pro)
- Flow Launcher：[GitHub](https://github.com/Flow-Launcher/Flow.Launcher)、[Releases](https://github.com/Flow-Launcher/Flow.Launcher/releases)
- PowerToys：[Microsoft Learn: Run](https://learn.microsoft.com/en-us/windows/powertoys/run)、[Command Palette](https://learn.microsoft.com/en-us/windows/powertoys/command-palette/overview)、[Releases](https://github.com/microsoft/PowerToys/releases)

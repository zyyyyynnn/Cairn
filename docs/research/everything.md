# Everything 1.5 调研档案

> 研究对象：Everything 1.5（`1.5.0.1424b` Beta，2026-10-15）。Cairn 规范见 [SPEC.md](../SPEC.md)。

## 1. 核心结论

1. Everything 1.5 将 1.x 的文件名索引器扩展为**属性 + 内容 + 文件夹 + 服务器共享**平台，并将 HTTP/ETP/Everything Server 拆为独立插件（[Plugins](https://www.voidtools.com/support/everything/plugins/)）。
2. 数据获取仍以 NTFS MFT 直读 + USN 增量为主，新增 FAT/exFAT、ReFS 与虚拟文件夹索引（[t=9796](https://www.voidtools.com/forum/viewtopic.php?t=9796)、[Indexes](https://www.voidtools.com/support/everything/indexes/)）。
3. 目录大小以**每目录 8 字节**常驻内存并随 USN 实时维护（[Options](https://www.voidtools.com/support/everything/options/)）。
4. 安全模型依赖“Windows 服务 + 代码签名对端校验 + 仅返回文件名”；1.5 新增用户会话内提权索引进程作为免服务备选（[Everything Service](https://www.voidtools.com/support/everything/everything_service/)）。

## 2. 分发矩阵

| 组件 | 版本 | 形态 | 来源 |
| --- | --- | --- | --- |
| Everything 1.5 | 1.5.0.1424b Beta | x64/x86/ARM64/ARM 安装包、MSI、便携 ZIP + SHA256 | [Downloads](https://www.voidtools.com/downloads/) |
| HTTP / ETP / Everything Server 插件 | 1.0.5.6 / 1.0.2.5 / 1.0.4.5 | 独立插件分发（HTTP/ETP 开源） | [Plugins](https://www.voidtools.com/support/everything/plugins/) |
| ES CLI | 1.1.0.38 | 经 IPC 与运行中实例通信（[voidtools/es](https://github.com/voidtools/es)） | [CLI 文档](https://www.voidtools.com/support/everything/command_line_interface/) |

## 3. 索引与数据获取机制

- **MFT 与 USN**（[t=12371](https://www.voidtools.com/forum/viewtopic.php?t=12371)、[t=12779](https://www.voidtools.com/forum/viewtopic.php?t=12779)）：首次全量直读 MFT（不走 USN），增量依赖 USN Journal（由 NTFS/ReFS 驱动管理，建议容量 ≥ 32,768 KB）；日志缺口回退全卷 MFT 重建。1.5 支持每设备独立线程扫描、可中断初扫与每日空闲自动落盘（`%LOCALAPPDATA%\Everything\Everything.db`）。
- **FAT 与文件夹索引**（[Folder Indexing](https://www.voidtools.com/support/everything/folder_indexing/)）：无管理员权限也可索引目录，默认每日重扫 + 尽力变更监控（网络共享缓冲 64 KB，满缓冲重扫）；按路径而非物理卷跟踪，离线保留快照。NTFS/ReFS 均不跟随 junction。
- **目录大小（Folder size）**（[Options](https://www.voidtools.com/support/everything/options/)、[t=15770](https://www.voidtools.com/forum/viewtopic.php?t=15770)）：按索引内后代文件逻辑大小实时累加（每文件/目录/日期各 8 B，fast sort 另需 4–8 B）；排除项不计、junction 报 0，区别于磁盘分析器（如 WizTree）的物理占用与硬链接去重口径。
- **内容索引**（[t=9793](https://www.voidtools.com/forum/viewtopic.php?t=9793)、[t=15938](https://www.voidtools.com/forum/viewtopic.php?t=15938)）：默认关闭，定位为“仅用户文档”；内容**常驻内存**（官方不建议超过 1 GB）。优先内置纯文本 handler，其余回退 Windows IFilter（`1416b` 新增独立 IFilter 进程选项 `content_ifilter_separate_process`）。

## 4. 服务安全与 1.5 平台能力

- **服务三原则**：服务常驻约 1 MB RAM；仅 voidtools 签名进程可连，且仅返回文件名、不读写文件内容。1.5 改用命名管道替代 `WM_COPYDATA`（[t=15770](https://www.voidtools.com/forum/viewtopic.php?t=15770)），`1424b` 继续加固服务连接与 IPC 安全。
- **平台特性**：
  - **属性索引**（[Properties](https://www.voidtools.com/support/everything/properties/)）：多源回退抽取 + Fast Sort。
  - **Index Journal + Undo**（[Index Journal](https://www.voidtools.com/support/everything/index_journal/)）：默认 1 MB 变更记录，兼作全局撤销与 Everything Server 增量同步源。
  - **Result Omissions / Find Duplicates / Sessions / Tabs**：显示层瞬时忽略（`Omit Results.csv`）、按大小预筛再算哈希去重、会话 JSON 落盘与多标签页。
  - **服务器面**：Everything Server（AES 加密，端口 14630，仅共享索引不传文件）取代明文 HTTP / ETP 插件。
- **官方公开性能参考**（[FAQ](https://www.voidtools.com/faq/)）：25 万文件约 5 秒 / 35 MB RAM；100 万文件约 1 分钟 / 100 MB RAM；400 万以上无公开官方数据。

## 5. 对 Cairn 的架构参照

| 维度 | Everything 1.5 做法 | Cairn 取舍 |
| --- | --- | --- |
| 目录大小口径 | 逻辑尺寸累加，排除项不计、junction 为 0，每目录 8 B | 保持一致，不与物理磁盘分析器混用口径（DSV-01） |
| 重建状态可见性 | USN 缺口静默整卷重建 | 强制五态状态机与显式非同步提示，零静默过期（IDX-07） |
| 内容索引与抽取 | 常驻内存（≤ 1 GB 建议）+ 可选独立 IFilter 进程 | Tantivy 落盘存储 + 强制隔离 `CairnWorker.exe` 纯 Rust 解析（CNT-04/07） |
| 服务访问控制 | 签名进程可查全盘文件名，无用户级限制 | 管道 DACL + `PIPE_REJECT_REMOTE_CLIENTS` + `admin_only_query` 策略（SVC-02/05） |
| 变更流复用 | Index Journal 同时服务审计、撤销与同步 | USN 变更流复用至索引、长等待游标与只读日志（IDX-13/SVC-06） |

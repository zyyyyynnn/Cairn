# 系统架构、技术选型与安全

> 实现细节与当前验证见 [ipc-security.md](ipc-security.md)、[indexing.md](indexing.md)、[frontend.md](frontend.md)。

## 1. 系统架构与数据流模型

### 1.1 Cargo Workspace 单向分层
工作区依赖严格遵循从外向内单向指引，内核底层严禁依赖外层或 Windows API：

```mermaid
graph TD
    App[cairn-app 免提权 GUI] --> Client[cairn-client 命名管道客户端]
    App --> UI[cairn-ui 组件与主题]
    App --> Protocol[cairn-protocol 消息与编解码]
    App --> Core[cairn-core 紧凑索引与引擎]
    CLI[cairn-cli 免提权命令行] --> Client
    CLI --> Protocol
    CLI --> Core
    CLI --> NTFS
    SetupBin[cairn-setup-bin 安装/卸载/守卫入口] --> Setup[cairn-setup 安装逻辑]
    Setup --> UI
    Setup --> Protocol
    Client --> Protocol
    Protocol --> Core

    Service[CairnService.exe Windows服务] --> Core
    Service --> NTFS[cairn-ntfs 裸卷MFT与USN]
    Service --> Content[cairn-content Tantivy全文检索]
    Service --> Protocol

    Worker[CairnWorker.exe 文档与属性解析进程] --> Content
    Worker --> Protocol
    Worker --> Core

    NTFS --> Core
```

- **解析依赖与工作区边界**：`cairn-service` 与 `cairn-content` 对 `cairn-worker` 及第三方格式解析库（`lopdf`、`zip`、`quick-xml`、`chardetng`、`encoding_rs`）保持零直接与零传递依赖（由 `xtask check-hygiene` 核验 manifest 与 `Cargo.lock`）。
- **只读查询视图与双子管线**：`cairn-core::query::SourceView` 与 `EvalContext` 以借用视图隔离底层源存储与查询求值；`crates/cairn-service/src/sync_engine/worker_runner.rs` 以 `BELOW_NORMAL_PRIORITY_CLASS`、Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）、超时与 64 KiB 管道输出截断调度 `CairnWorker.exe`（经 `WorkerProvider` 定位，生产使用 `AdjacentWorkerProvider`），供 `content_pipeline` 与 `property_pipeline` 隔离运行，且 `cairn-worker` 在读文件前校验祖先与末段重解析点并限制 MP4 容器嵌套深度与原子计数；`MultiVolumeEngine` 按 `persist_lock -> config_apply_lock -> volumes -> folder_sources -> folder_watchers -> property_pipeline.(tables -> refresh -> status) -> index_journal` 锁序协作。
- **模块化源码组织**：`pipe_server/`（`mod.rs`、`tests.rs`）与 `volume_index/`（`mod.rs`、`presort.rs`、`refresh.rs`）等模块按职责拆分，`xtask check-size` 强制所有 `.rs` 文件不超过 2,000 行。

### 1.2 多进程协同与权限隔离模型

```mermaid
flowchart TD
    subgraph NonElevated [免提权标准用户空间]
        UI["Cairn.exe (GUI 交互端)"]
        CLI_Proc["CairnCli.exe (CLI 查询工具)"]
        Win32_Op["Win32 IFileOperation / SHEmptyRecycleBin（删除、还原、永久删除、清空回收站）"]
        UI -.调用.-> Win32_Op
    end

    subgraph IPC_Channel [本地安全通信通道]
        NamedPipe["Windows 命名管道 (\\.\\pipe\\Cairn.Service)<br>DACL 强安全描述符 + PIPE_REJECT_REMOTE_CLIENTS"]
    end

    subgraph Elevated [提权服务空间 (LocalSystem)]
        ServiceHost["CairnService.exe (后台服务)"]
        MFT_Engine["NTFS MFT/USN 增量引擎"]
        WorkerProc["CairnWorker.exe (低优先级文档文本与扩展属性解析子进程)"]
        DiskVol["\\.\\X: 原始 NTFS 磁盘设备句柄 (100% 只读)"]

        ServiceHost --> MFT_Engine
        ServiceHost --> WorkerProc
        MFT_Engine --> DiskVol
    end

    UI === NamedPipe
    CLI_Proc === NamedPipe
    NamedPipe === ServiceHost
```

- **服务只读权限收敛**：`CairnService.exe` 以 `LocalSystem` 启动，仅持裸盘读取权限。其管道通信层完全不提供任何写磁盘、删文件或改文件名的接口。
- **免提权文件写操作**：用户在 GUI 执行的删除到回收站、从回收站还原、永久删除与清空回收站，以及结果表单行就地重命名，由 `Cairn.exe` 直接向系统 Shell COM 发起 `IFileOperation` / `SHEmptyRecycleBin`，自然承接操作系统的回收站安全策略、撤销列表与原生进度/错误 UI。日常删除与永久删除先经过项目统一确认框；清空回收站保留原生警告；重命名在名称单元格内编辑，失败保留编辑器并提示原因。
- **SCM 启动时序**：服务以 `START_PENDING` 等待启动完成时，checkpoint 间隔必须短于 wait hint；当前 checkpoint 为 2s、wait hint 为 3s，避免 SCM 在服务自报完成前判定启动超时。

### 1.3 紧凑内存索引模型（≤ 125 Bytes/条）
- **定长文件记录（`FileRecord`，紧凑对齐，48 字节）**：
  包含 64 位文件引用号（FRN）、父目录下标 `parent_idx`、名称池偏移与长度、扩展名相对偏移、卷标识、DOS 属性与目录标记位、64 位大小、修改与创建时间戳。文件的大小是自身逻辑大小；目录的大小是索引内后代文件逻辑大小之和，随 USN 变更沿父链增量维护，因此表格显示、排序与 `size:` 过滤共用同一值。完整路径按需沿父链回溯解析，内存中仅存储分段文件名与父目录引用。
- **连续名称池（`NamePool` Arena）**：
  所有 UTF-8 文件名紧凑连续写入单一字节向量 `Vec<u8>`，并同步维护 Unicode 大小写折叠副本 `folded_arena`，避免逐条名称单独分配。
- **路径按需拼接与缓存**：
  仅在匹配带路径查询或客户端拉取分页数据时，沿 `parent_idx` 回溯祖先链即时拼接路径，辅以目录级路径缓存（`DirectoryPathCache`）实现 $O(1)$ 均摊开销。
- **预排序加速索引**：
  每卷通过 `PresortedCache` 按需懒构建并最多常驻 **1 个**当前活跃排序列（名称 / 路径 / 大小 / 修改时间，每条仅占 4 字节 `u32` 下标），切换排序列时释放旧列；少量 USN 增量变化通过归并补丁吸收，脏比超过 25% 时整列重建。全量全卷视图（`AllFilesView`）在深翻页时借助懒构建的 1,024 槽位块前缀计数（`OnceLock<Box<[u32]>>`）以 $O(\log(N/B) + B)$ 定位视口页，避免从头线性扫描。
- **查询内容词上限**：单条 `content:` 词条超过 4,096 字节时按不可满足处理，查询内内容词条超过 16 个时请求在管道边界被拒绝；上限避免分词器把粘贴文本展开为海量 token，使单次求值的内存与命中集规模保持可验证。

### 1.4 USN 增量同步与故障自愈状态机
- 每卷在持久化缓存头中记录 `(volume_serial_number, usn_journal_id, next_usn)`。
- 启动时通过 `FSCTL_QUERY_USN_JOURNAL` 严格核验：若日志 ID 不匹配或保存的 USN 发生回绕失效，仅触发该故障单卷标记为 `Rebuilding` 并触发后台局部重建，其余健康卷立刻转入 `Synced` 响应搜索。
- 采用常态 500ms、追赶期 50ms 的阻塞轮询读取 USN 记录：创建、删除、重命名事件直接增量入库；每轮轮询结束时立即处理本批数据修改事件并刷新元数据。
- 卷未启用 USN 时，降级为 `SnapshotMode` 快照模式并支持低频定时重新扫描。

### 1.5 NTFS $MFT 流式分块解析引擎
- 使用 `CreateFileW` 打开裸卷设备 `\\.\C:`（不带尾部反斜杠），共享模式设为 `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`。
- 解析引导扇区（Boot Sector）获取每扇区字节数、每簇扇区数与 MFT 起始簇（LCN）。
- 解析 0 号记录非驻留 `$DATA` 属性的 Runlist 映射簇物理偏移，读取 `$BITMAP` 槽位位图。
- 采用滑动窗口顺序流式分块读取，结合 Rayon 并行线程池解压 Fixup 校验序列与多属性记录，跳过系统保留元文件与未分配簇。

### 1.6 命名管道 IPC 协议与帧封装
- 管道地址：`\\.\pipe\Cairn.Service`，只有已安装的 LocalSystem 服务监听该管道。
- 协议版本由 `cairn-protocol` 的显式 `PROTOCOL_VERSION` 定义，与产品版本解耦，只在帧负载布局或消息语义变化时递增；连接必须先完成 `Hello` 握手，协议版本不一致时拒绝请求。
- 帧格式：`[u32: 负载长度][u16: 协议版本][postcard 序列化二进制内容]`。
- 响应封套：所有服务端响应必须包裹 `Envelope<T>`，强制携带各卷实时状态列表（`VolumeStatusSummary`），确保客户端 UI 每一帧都能明确掌握数据同步状态。
- 请求包含：`Hello`、`Query`、`Cancel`、`GetRows`、`GetStatus`、`Rescan`、`GetConfig`、`SetConfig`、`ReloadConfig`、`GetContentIndexStatus`、`CancelContentIndex`、`ClearContentIndex`、`GetSources`、`AddFolderSource`、`RemoveFolderSource`、`RescanSource`、`GetPropertyIndexStatus`、`SetPropertyIndexEnabled`、`GetIndexJournal`、`SetIndexJournalEnabled`。

### 1.7 Windows 中文输入法（IME）四大缺陷根治机制
1. **防重复上屏与丢字**：在 `EntityInputHandler` 中精确区分 `WM_IME_COMPOSITION` 组合态与最终 `WM_CHAR` 提交，上屏后即时清空 `marked_range` 并拦截同一按键周期的冗余字符。
2. **候选窗跟随光标**：通过 `bounds_for_range` 结合文本排印行坐标与当前屏幕 DPI 缩放比，精确计算输入光标的真实像素位置。
3. **安全避让输入行**：计算候选窗坐标时向下注入 4px 垂直缓冲边距，使 Windows 系统输入法候选窗始终置于输入框下外侧，保持输入行文本完整可视。
4. **UTF-16 与 UTF-8 选区无损映射**：维护双向字符偏移映射表，杜绝因直接切片 UTF-8 字符串导致的下标错位或崩溃。

### 1.8 物理数据存储位置与权限清单

| 内容项目 | 物理存储路径 | 权限控制标准 |
|:---|:---|:---|
| 文件名索引缓存 | `%ProgramData%\Cairn\index\vol_<drive>.idx` | 仅 SYSTEM 与 Administrators 可读写 |
| 全文内容索引 | `%ProgramData%\Cairn\content\` | 仅 SYSTEM 与 Administrators 可读写 |
| 服务端配置文件 | `%ProgramData%\Cairn\service.toml` | 仅 SYSTEM 与 Administrators 可写 |
| 服务端运行日志 | `%ProgramData%\Cairn\logs\` | 仅 SYSTEM 与 Administrators 可读写 |
| 客户端偏好设置 | `%APPDATA%\Cairn\settings.toml` | 当前登录标准用户可读写 |
| 客户端运行日志 | `%LOCALAPPDATA%\Cairn\logs\` | 当前登录标准用户可读写 |

---

## 2. 技术选型与供应链治理

| 领域 | 选型组件 | 选型考量与使用约束 |
|:---|:---|:---|
| **开发语言** | Rust Stable（锁定于 `rust-toolchain.toml`） | 内存安全、零成本抽象、高性能并发 |
| **桌面 GUI 框架** | `gpui-kit`（基于 GPUI） | GPU 加速渲染、现代声明式 UI、原生接入 Windows 无障碍 AccessKit |
| **Windows 底层 API** | `windows-rs` | 官方 Win32 / COM 强类型系统调用与句柄封装 |
| **Windows 服务宿主** | `windows-service` | 官方标准 Windows 服务控制管理器（SCM）集成 |
| **全文检索引擎** | `tantivy` | 高性能 Rust 原生搜索引擎，轻量无 JVM 依赖 |
| **并发并行计算** | `rayon` | 细粒度数据并行与轻量任务窃取线程池 |
| **子串高速扫描** | `memchr`（`memmem`） | 利用 SIMD 向量化加速子串匹配 |
| **序列化与配置** | `postcard`（IPC） / `toml`（配置） | 高密度零拷贝二进制通信与易读配置文件格式 |
| **文本编码自动识别** | `chardetng` + `encoding_rs` | 准确识别 GBK、UTF-16、BOM 等中文编码 |
| **系统托盘** | `tray-icon` | Windows 系统原生托盘菜单；全局热键 `Ctrl+Alt+Space` 由 `global-hotkey` 注册，组合被占用时启动提示一次，托盘入口保持可用 |
| **界面国际化 (i18n)** | `fluent-bundle` | 现代化多语言文案管理与参数化插值 |
| **日志与链路追踪** | `tracing` + `tracing-subscriber` | 结构化异步日志输出与性能诊断 |
| **测试框架** | `cargo test` + `proptest` | 单元测试与属性随机测试 |
| **发布打包工程** | WiX Toolset（MSI 事务引擎）+ GPUI Setup | 产出单文件安装包 `CairnSetup.exe`（内嵌 MSI 载荷与服务事务） |

---

## 3. 安全边界

安全实现、DACL、索引目录权限、第三方提取隔离与零遥测约束见 [ipc-security.md](ipc-security.md)。

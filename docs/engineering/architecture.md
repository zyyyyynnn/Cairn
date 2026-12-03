# 系统架构、技术选型与安全

> 实现细节与当前验证见 [ipc-security.md](ipc-security.md)、[indexing.md](indexing.md) 与 [frontend.md](frontend.md)。

## 1. 系统架构与数据流模型

### 1.1 Cargo Workspace 单向分层

工作区依赖严格从外向内单向指引，内核底层不依赖外层或 Windows API：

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

- **依赖边界**：`cairn-service` 与 `cairn-content` 对 `cairn-worker` 及第三方解析库（`lopdf`、`zip`、`quick-xml`、`chardetng`、`encoding_rs`）保持零直接与零传递依赖。
- **边界核验**：`xtask check-hygiene` 核验上述 manifest 与 `Cargo.lock` 约束。
- **查询视图**：`cairn-core::query::SourceView` 与 `EvalContext` 以借用视图隔离底层源存储与查询求值，使多卷索引与文件夹源共享同一套过滤、评分与排序语义。
- **Worker 调度**：`sync_engine/worker_runner.rs` 使用 `BELOW_NORMAL_PRIORITY_CLASS`、Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）、超时与 64 KiB 输出截断。
- **双管线隔离**：被调度的 `CairnWorker.exe` 供 `content_pipeline` 与 `property_pipeline` 隔离运行。
- **Worker 定位**：`WorkerProvider` 负责定位可执行文件，生产使用 `AdjacentWorkerProvider`。
- **Worker 输入防护**：`cairn-worker` 在读文件前校验祖先与末段重解析点，并限制 MP4 容器嵌套深度与原子计数。
- **锁序**：`MultiVolumeEngine` 按以下顺序协作：

```text
persist_lock
→ config_apply_lock
→ volumes
→ folder_sources
→ folder_watchers
→ property_pipeline.(tables → refresh → status)
→ index_journal
```

- **源码组织**：`pipe_server/`（`mod.rs`、`tests.rs`）与 `volume_index/`（`mod.rs`、`presort.rs`、`refresh.rs`）按职责拆分；`xtask check-size` 强制单个 `.rs` 文件不超过 2,000 行。

### 1.2 多进程协同与权限隔离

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

- **服务只读权限收敛**：`CairnService.exe` 以 `LocalSystem` 启动，仅持裸盘读取权限；管道层不提供写磁盘、删文件或改文件名的接口。
- **免提权文件写操作**：删除到回收站、还原、永久删除、清空回收站与结果表单行就地重命名，由 `Cairn.exe` 直接调用 Shell COM `IFileOperation` / `SHEmptyRecycleBin`。系统回收站策略、撤销列表与原生进度/错误 UI 由此承接。
  - 日常删除与永久删除先经统一确认框。
  - 清空回收站保留原生警告。
  - 重命名在名称单元格内编辑；失败时保留编辑器并提示原因。
- **SCM 启动时序**：服务以 `START_PENDING` 等待启动完成时，checkpoint 间隔必须短于 wait hint；当前 checkpoint 为 2s、wait hint 为 3s，避免 SCM 在服务自报完成前判定超时。

### 1.3 紧凑内存索引模型（≤ 125 Bytes/条）

- **定长文件记录（`FileRecord`，48 字节）**：包含 64 位文件引用号（FRN）、父目录下标 `parent_idx`、名称池偏移与长度、扩展名相对偏移、卷标识、DOS 属性与目录位、64 位大小、修改与创建时间戳。
- **目录大小**：文件记录自身逻辑大小；目录记录索引内后代文件逻辑大小之和，随 USN 变更沿父链增量维护。表格显示、排序与 `size:` 过滤共用同一值。
- **路径解析**：内存只存分段文件名与父目录引用，完整路径按需沿父链回溯。客户端拉取分页数据或执行带路径查询时即时拼接，并以目录级路径缓存（`DirectoryPathCache`）实现均摊 $O(1)$。
- **连续名称池（`NamePool`）**：UTF-8 文件名紧凑写入单一 `Vec<u8>`，同步维护 Unicode 大小写折叠副本 `folded_arena`，避免逐条名称单独分配。
- **FRN 查找**：`FrnLookup` 使用键、值、状态分离的开放寻址表，最大负载 75%；删除使用墓碑并周期性重哈希。单硬链接记录下标内联，多硬链接仍进入 overflow 表。
- **预排序加速**：每卷通过 `PresortedCache` 懒构建当前活跃排序列（名称、路径、大小、修改时间），最多常驻 **1 列**，每条仅占 4 字节 `u32` 下标；切换列时释放旧列。单来源、单升序排序键且该列快照无待合并增量的过滤查询，在匹配集较大时直接过滤该列取得结果顺序，不再重新排序匹配集。
  - 少量 USN 增量通过归并补丁吸收；脏比超过 25% 时整列重建。
  - `AllFilesView` 深翻页使用 1,024 槽位块前缀计数（`OnceLock<Box<[u32]>>`），以 $O(\log(N/B) + B)$ 定位视口页。
- **内容词上限**：单条 `content:` 词条超过 4,096 字节按不可满足处理；查询内内容词条超过 16 个时，请求在管道边界被拒绝。上限约束单次求值的内存与命中集规模。

### 1.4 USN 增量同步与故障自愈状态机

- 每卷在持久化缓存头记录 `(volume_serial_number, usn_journal_id, next_usn)`。
- 启动时通过 `FSCTL_QUERY_USN_JOURNAL` 核验：日志 ID 不匹配或保存的 USN 回绕失效时，仅将该卷标记为 `Rebuilding` 并触发后台局部重建；其余健康卷立即进入 `Synced` 响应搜索。
- 常态 500ms、追赶期 50ms 阻塞轮询 USN 记录；创建、删除、重命名事件直接增量入库，每轮结束立即处理本批数据修改事件并刷新元数据。
- 卷未启用 USN 时降级为 `SnapshotMode`，支持低频定时重扫。

### 1.5 NTFS $MFT 流式分块解析

- `CreateFileW` 打开裸卷 `\\.\C:`（不带尾部反斜杠），共享模式为 `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`。
- 解析引导扇区，获取每扇区字节数、每簇扇区数与 MFT 起始簇（LCN）。
- 解析 0 号记录的非驻留 `$DATA` Runlist，映射簇物理偏移；读取 `$BITMAP` 槽位位图。
- 滑动窗口顺序流式分块读取，结合 Rayon 并行解压 Fixup 校验序列与多属性记录，跳过系统保留元文件与未分配簇。

### 1.6 命名管道 IPC 协议与帧封装

- 管道地址为 `\\.\pipe\Cairn.Service`，仅已安装的 LocalSystem 服务监听。
- 协议版本由 `cairn-protocol` 的 `PROTOCOL_VERSION` 定义，与产品版本解耦；只在帧负载布局或消息语义变化时递增。连接必须先完成 `Hello` 握手，版本不一致即拒绝。
- 帧格式：`[u32: 负载长度][u16: 协议版本][postcard 序列化二进制内容]`。
- 响应封套：所有服务端响应包裹 `Envelope<T>`，强制携带各卷实时状态列表（`VolumeStatusSummary`），确保客户端每帧都能掌握同步状态。

| 分类 | 请求 |
| --- | --- |
| 握手与取消 | `Hello`、`Cancel` |
| 查询与状态 | `Query`、`GetRows`、`GetStatus` |
| 配置 | `GetConfig`、`SetConfig`、`ReloadConfig` |
| 索引维护 | `Rescan` |
| 内容索引 | `GetContentIndexStatus`、`CancelContentIndex`、`ClearContentIndex` |
| 文件夹源 | `GetSources`、`AddFolderSource`、`RemoveFolderSource`、`RescanSource` |
| 属性索引 | `GetPropertyIndexStatus`、`SetPropertyIndexEnabled` |
| 索引日志 | `GetIndexJournal`、`SetIndexJournalEnabled` |

### 1.7 Windows 中文输入法（IME）四大缺陷根治

1. **防重复上屏与丢字**：`EntityInputHandler` 区分 `WM_IME_COMPOSITION` 组合态与 `WM_CHAR` 提交；上屏后立即清空 `marked_range`，并拦截同一按键周期的冗余字符。
2. **候选窗跟随光标**：`bounds_for_range` 结合文本排印行坐标与屏幕 DPI 缩放，计算输入光标的真实像素位置。
3. **安全避让输入行**：候选窗坐标向下注入 4px 垂直缓冲，使候选窗位于输入框下外侧，输入行保持完整可见。
4. **UTF-16 与 UTF-8 选区无损映射**：维护双向字符偏移映射表，避免直接切片 UTF-8 字符串导致下标错位或崩溃。

### 1.8 物理数据存储位置与权限

| 内容 | 物理路径 | 权限 |
| --- | --- | --- |
| 文件名索引缓存 | `%ProgramData%\Cairn\index\vol_<drive>.idx` | 仅 SYSTEM 与 Administrators 可读写 |
| 全文内容索引 | `%ProgramData%\Cairn\content\` | 仅 SYSTEM 与 Administrators 可读写 |
| 服务端配置 | `%ProgramData%\Cairn\service.toml` | 仅 SYSTEM 与 Administrators 可写 |
| 服务端日志 | `%ProgramData%\Cairn\logs\` | 仅 SYSTEM 与 Administrators 可读写 |
| 客户端偏好 | `%APPDATA%\Cairn\settings.toml` | 当前登录标准用户可读写 |
| 客户端日志 | `%LOCALAPPDATA%\Cairn\logs\` | 当前登录标准用户可读写 |

---

## 2. 技术选型与供应链治理

| 领域 | 选型 | 使用约束 |
| --- | --- | --- |
| 开发语言 | Rust nightly（锁定于 `rust-toolchain.toml`） | 内存安全、零成本抽象与高性能并发 |
| 桌面 GUI | `gpui-kit`（基于 GPUI） | GPU 加速渲染、声明式 UI 与 AccessKit 无障碍 |
| Windows API | `windows-rs` | 官方 Win32 / COM 强类型调用与句柄封装 |
| 服务宿主 | `windows-service` | 官方 SCM 集成 |
| 全文检索 | `tantivy` | Rust 原生搜索引擎，无 JVM 依赖 |
| 并发计算 | `rayon` | 细粒度数据并行与任务窃取线程池 |
| 子串扫描 | `memchr`（`memmem`） | SIMD 向量化子串匹配 |
| 序列化与配置 | `postcard`（IPC）、`toml`（配置） | 紧凑二进制通信与易读配置 |
| 文本编码识别 | `chardetng` + `encoding_rs` | 识别 GBK、UTF-16 与 BOM |
| 系统托盘 | `tray-icon`、`global-hotkey` | 原生托盘菜单；`Ctrl+Alt+Space` 被占用时启动提示一次，托盘入口保持可用 |
| 界面国际化 | `fluent-bundle` | 多语言文案与参数化插值 |
| 日志与追踪 | `tracing` + `tracing-subscriber` | 结构化异步日志与性能诊断 |
| 测试 | `cargo test` + `proptest` | 单元测试与属性随机测试 |
| 发布打包 | WiX Toolset（MSI）+ GPUI Setup | 单文件 `CairnSetup.exe`（内嵌 MSI 载荷与服务事务） |

---

## 3. 安全边界

安全实现、DACL、索引目录权限、第三方提取隔离与零遥测约束见 [ipc-security.md](ipc-security.md)。

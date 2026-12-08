# 系统架构、技术选型与安全

> 协议安全、索引同步、前端工程与性能约束详见 [ipc-security.md](ipc-security.md)、[indexing.md](indexing.md)、[frontend.md](frontend.md) 与 [performance.md](performance.md)。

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
    SetupBin[cairn-setup-bin 安装/卸载入口] --> Setup[cairn-setup 安装逻辑]
    InstallGuard[cairn-install-guard MSI 目录守卫] --> Setup
    Setup --> UI
    Client --> Protocol
    Protocol --> Core
    Content --> Core
    Protocol --> Tokio

    Service[CairnService.exe Windows服务] --> Core
    Service --> NTFS[cairn-ntfs 裸卷MFT与USN]
    Service --> Content[cairn-content Tantivy全文检索]
    Service --> Protocol

    Worker[CairnWorker.exe 文档与属性解析进程] --> Content
    Worker --> Protocol
    Worker --> Core

    NTFS --> Core
```
- **framed 与 content 边**：protocol 的 `framed` 特性引入 tokio，worker 构建不启用该特性以保持无异步运行时；content 对 core 的依赖仅用于共享常量（如重解析点属性标志）。
- **共享源边界**：同一身份与格式化原语经文本包含在多 crate 间共享，站点清单由 hygiene 门固化（新增站点须先登记并记录边界决策），以守住 xtask 打包闭包仅 setup 的既定边界；逐 crate 打包能力缺失为已记录取舍。身份常量的规范路径为 protocol 的 identity 模块（setup 的 PRODUCT_* 为其领域别名）。

- **依赖边界**：`cairn-service` 与 `cairn-content` 对 `cairn-worker` 及第三方解析库（`lopdf`、`zip`、`quick-xml`、`chardetng`、`encoding_rs`）保持零直接与零传递依赖，由 `xtask check-hygiene` 校验。
- **Worker 调度**：`sync_engine/worker_runner.rs` 使用 `BELOW_NORMAL_PRIORITY_CLASS`、Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）、超时与 64 KiB 输出截断，`content_pipeline` 与 `property_pipeline` 通过 `WorkerProvider`（生产用 `AdjacentWorkerProvider`）隔离调用 `CairnWorker.exe`；Worker 读文件前校验祖先与末段重解析点并限制 MP4 容器深度。
- **源码组织**：按职责拆分（如 `pipe_server/` 与 `volume_index/`），单文件行数上限受 `xtask check-size` 约束；并发锁序与索引状态机详见 [indexing.md](indexing.md)，紧凑内存布局详见 [performance.md](performance.md)。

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

### 1.3 NTFS `$MFT` 流式读取与 IPC 封套

- **裸卷扫描**：`CreateFileW` 以 `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE` 打开 `\\.\C:`（不带尾部反斜杠），解析引导扇区定位 `$MFT` 簇与 `$DATA` Runlist 并结合 `$BITMAP` 跳过未分配簇，流式分块搭配 Rayon 并行解压与 Fixup 校验；USN 增量追赶、故障自愈与文件夹源见 [indexing.md](indexing.md)。
- **IPC 帧格式**：`[u32: 负载长度][u16: 协议版本][postcard 序列化二进制内容]`，仅 `\\.\pipe\Cairn.Service` 监听；所有服务端响应包裹 `Envelope<T>` 并强制携带各卷 `VolumeStatusSummary`（握手与权鉴见 [ipc-security.md](ipc-security.md)）。

| 分类 | 请求 |
| --- | --- |
| 握手与取消 | `Hello`、`Cancel` |
| 查询与状态 | `Query`、`GetRows`、`GetStatus` |
| 配置 | `GetConfig`、`SetConfig`、`ReloadConfig` |
| 索引维护 | `Rescan`、`WaitForIndexChange` |
| 内容索引 | `GetContentIndexStatus`、`CancelContentIndex`、`ClearContentIndex` |
| 文件夹源 | `GetSources`、`AddFolderSource`、`RemoveFolderSource`、`RescanSource` |
| 属性索引 | `GetPropertyIndexStatus`、`SetPropertyIndexEnabled` |
| 索引日志 | `GetIndexJournal`、`SetIndexJournalEnabled` |

### 1.4 物理数据存储位置与权限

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
| 桌面 GUI | `gpui-kit`（基于 GPUI） | GPU 加速渲染、声明式 UI 与 AccessKit 无障碍（IME 与布局约束见 [frontend.md](frontend.md)） |
| Windows API | `windows-sys` / `windows` | 引擎与基础 crate 以 `windows-sys` 轻量 FFI 为主；仅 `cairn-app` 保留 `windows` 强类型 Win32 / COM 封装；`cairn-setup` 与其余基础 crate 使用 `windows-sys` |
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

# 系统架构与技术边界

> 专题细节见 [ipc-security.md](ipc-security.md)、[indexing.md](indexing.md)、[frontend.md](frontend.md) 与 [performance.md](performance.md)。

## 1. 系统架构

### 1.1 Workspace 分层与依赖隔离

工作区依赖严格由外向内单向指引，具体依赖图以各 `Cargo.toml` 为准，架构上强制以下不可跨越边界：

- **内核纯粹性**：`cairn-core` 不依赖任何外层 crate 或 Windows API，保证核心引擎与查询求值可跨环境测试。
- **异步与解析隔离**：`cairn-protocol` 的 `framed` 特性引入 `tokio`，`cairn-worker` 禁用该特性以保持零异步运行时；`cairn-service` 与 `cairn-content` 对 `cairn-worker` 及外部文档解析库保持零直接与传递依赖（受 `xtask check` 门禁约束）。
- **共享源边界**：`crates/cairn-shared/` 经 `include!` 在多 crate 间共享身份常量、计数格式化与构建辅助，引用清单由 `xtask` 卫生门禁固化，以维持 `xtask` 打包闭包最小化。
- **Worker 隔离**：`CairnService` 通过 `BELOW_NORMAL_PRIORITY_CLASS`、kill-on-close Job Object、超时与 64 KiB 输出截断调度 `CairnWorker.exe`；Worker 读盘前校验重解析点并限制容器嵌套深度。

### 1.2 多进程协同与权限隔离

```mermaid
flowchart TD
    subgraph NonElevated [免提权标准用户空间]
        UI["Cairn.exe (NSH 桌面端)"]
        CLI_Proc["CairnCli.exe (CLI)"]
        Win32_Op["Win32 IFileOperation / SHEmptyRecycleBin"]
        UI -.写操作.-> Win32_Op
    end

    subgraph IPC_Channel [本地安全通信]
        NamedPipe["\\\\.\\pipe\\Cairn.Service<br>DACL + PIPE_REJECT_REMOTE_CLIENTS"]
    end

    subgraph Elevated [提权服务空间 (LocalSystem)]
        ServiceHost["CairnService.exe"]
        MFT_Engine["NTFS MFT/USN 与多源引擎"]
        WorkerProc["CairnWorker.exe (低优先级隔离解析)"]
        DiskVol["\\\\.\\X: 只读裸卷句柄"]

        ServiceHost --> MFT_Engine
        ServiceHost --> WorkerProc
        MFT_Engine --> DiskVol
    end

    UI === NamedPipe
    CLI_Proc === NamedPipe
    NamedPipe === ServiceHost
```

- **只读服务红线**：`CairnService.exe` 以 `LocalSystem` 运行，仅持裸盘读取权限；命名管道不暴露任何写磁盘、删文件或重命名接口。
- **免提权写操作**：删除、还原、永久删除、清空回收站与单行重命名均在免提权 `Cairn.exe` 内经 Shell COM `IFileOperation` / `SHEmptyRecycleBinW` 执行。
- **SCM 启动时序**：`START_PENDING` 期间 checkpoint（2s）必须短于 wait hint（3s），避免 SCM 误判启动超时。

### 1.3 IPC 帧与存储布局

- **IPC 帧格式**：`[u32 负载长度][u16 协议版本][postcard 载荷]`，仅监听 `\\.\pipe\Cairn.Service`；服务端响应统一封装 `Envelope<T>` 并携带各卷 `VolumeStatusSummary`（协议校验与错误码见 [ipc-security.md](ipc-security.md)）。

| 内容 | 物理路径 | 权限 |
| --- | --- | --- |
| 文件名索引缓存 | `%ProgramData%\Cairn\index\vol_<drive>.idx` | 仅 SYSTEM / Administrators |
| 全文内容索引 | `%ProgramData%\Cairn\content\` | 仅 SYSTEM / Administrators |
| 服务端配置与日志 | `%ProgramData%\Cairn\service.toml`、`logs\` | 仅 SYSTEM / Administrators |
| 客户端偏好与日志 | `%APPDATA%\io.github.zyyyyynnn.cairn\storage.json`、`logs\`（及 `.setup\logs\`） | 当前登录标准用户 |
| 客户端缓存与更新 | `%LOCALAPPDATA%\io.github.zyyyyynnn.cairn\`（及 `.setup\`）、`%LOCALAPPDATA%\Cairn\updates\` | 当前登录标准用户 |

客户端应用标识定义于 `crates/cairn-shared/identity.rs`，`cairn-host` 构建脚本断言其与 `desktop/nsh.json` 一致。卸载移除上述全部客户端与机器目录（进程占用目录由退出后延迟清理）；升级安装保留 `%LOCALAPPDATA%\Cairn\updates\`。

## 2. 关键技术约束

| 领域 | 选型与约束 |
| --- | --- |
| 工具链 | Rust nightly（锁定于 `rust-toolchain.toml`，Edition 2024），全工作区继承 `[workspace.lints]` 与 `clippy.toml` |
| 桌面 UI | Native Shell（NSH，版本锁定见 [frontend.md](frontend.md)）+ `fluent-bundle` 中英双语 |
| Win32 绑定 | `cairn-desktop` 统一使用强类型 `windows` crate；其余含 FFI 的底层 crate 使用 `windows-sys` |
| 检索与并发 | `cairn-core`（`rayon` + `memchr` + 线性时间 `regex`）、`tantivy`（全文）、`postcard`（IPC） |
| 安装分发 | NSH Setup 单文件安装器 + WiX v5 MSI（详见 [release.md](release.md)） |

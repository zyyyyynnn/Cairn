# 系统架构与技术边界

## 1. 系统架构

### 1.1 Workspace 分层与依赖隔离

- `cairn-core` 的查询求值独立于 Windows API 与外层模块。服务和内容索引通过进程边界使用文档解析器，依赖图由仓库门禁检查。
- Worker 使用同步协议，读取前校验重解析点，限制嵌套深度。服务限制其优先级、运行时间和输出（64 KiB），用 Job Object 在句柄关闭时终止子进程。
- 共享身份与构建辅助代码通过 `include!` 复用。卫生检查限制引用范围，避免打包工具引入应用依赖。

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

服务以只读句柄访问裸卷，持久化索引与授权配置。对搜索结果的重命名、删除和还原均由桌面端以当前用户身份执行。管道鉴权、帧格式与错误码见 [IPC 安全边界](ipc-security.md)。

`START_PENDING` 期间 checkpoint（2s）必须短于 wait hint（3s），避免 SCM 误判启动超时。

### 1.3 存储布局

| 内容 | 物理路径 | 权限 |
| --- | --- | --- |
| 文件名索引缓存 | `%ProgramData%\Cairn\index\vol_<drive>.idx` | 仅 SYSTEM / Administrators |
| 全文内容索引 | `%ProgramData%\Cairn\content\` | 仅 SYSTEM / Administrators |
| 服务端配置与日志 | `%ProgramData%\Cairn\service.toml`、`logs\` | 仅 SYSTEM / Administrators |
| 客户端偏好与日志 | `%APPDATA%\io.github.zyyyyynnn.cairn\storage.json`、`logs\`（及 `.setup\logs\`） | 当前登录标准用户 |
| 客户端缓存与更新 | `%LOCALAPPDATA%\io.github.zyyyyynnn.cairn\`（及 `.setup\`）、`%LOCALAPPDATA%\Cairn\updates\` | 当前登录标准用户 |

应用标识由 `crates/cairn-shared/identity.rs` 定义，与 `desktop/nsh.json` 一起校验。升级保留项与卸载清理范围见[安装与更新](release.md)。

## 2. 平台约束

目标平台为 Windows x64 MSVC。工作区使用 [Rust 工具链](../../rust-toolchain.toml) 锁定的稳定版与统一 lint。桌面端通过 `windows` 使用强类型 Win32 绑定，底层 FFI 使用 `windows-sys`。NSH 宿主与原生扩展的版本约束见[桌面工程](frontend.md)。

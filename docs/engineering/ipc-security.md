# 服务、IPC 与权限边界

本文描述 Cairn 的进程权限拓扑、命名管道协议与安全边界。代码位置见文末。

## 1. 进程拓扑

| 进程 | 权限 | 职责 |
| --- | --- | --- |
| `Cairn.exe` | 标准用户 | GPUI 界面、结果渲染与 Win32 Shell 文件操作（`IFileOperation` / 回收站）；不直接读取 `$MFT`。 |
| `CairnCli.exe` | 标准用户 | 命令行检索、JSON / CSV 导出与索引管理；通过同一命名管道与服务交互。 |
| `CairnService.exe` | LocalSystem | 后台索引、NTFS `$MFT` / USN 读取、文件夹源监控、只读索引日志与服务数据目录维护。 |
| `CairnWorker.exe` | 低优先级隔离子进程 | Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）、`BELOW_NORMAL_PRIORITY_CLASS` 与后台 I/O 隔离的纯 Rust 文档文本及扩展属性解析；拒绝沿路径遍历重解析点；无命名管道暴露。其令牌由服务令牌派生并删除除文件遍历通知特权外的全部特权，但保留服务账户的 SID 与完整性级别：隔离边界是特权剥离与进程 containment，不是文件系统沙箱，Worker 按设计可写服务数据目录。 |

- `CairnService --console` 仅用于开发与测试；生产必须由 Windows 服务承载。
- 服务名：`CairnService`。

## 2. 命名管道

| 名称 | 使用方 |
| --- | --- |
| `\\.\pipe\Cairn.Service` | 已安装的 LocalSystem 服务 |

桌面客户端只连接这一条服务管道；服务不可用时显示离线态。

## 3. 授权与协议

- **身份来源**：客户端身份由服务端从管道客户端的 OS access token 推导。`pid` 只用于日志，`client_protocol_version` 只参与版本协商，二者都不作为权限依据。
- **无法识别**：无法推导身份的连接在 Windows 上直接断开，不服务任何帧。`CallerAuthorization::Unauthenticated` 仅用于非 Windows 构建与单元测试，除握手外的请求一律拒绝。
- **始终允许**：`Hello` 与 `Cancel` 始终允许。索引配置是本地用户操作；`admin_only_query` 是唯一需要管理员的配置项，由配置写锁内的比较保护，并发提交不会各自基于过期值判断。
- **组枚举**：依赖客户端 `CreateFile` 授予 `SECURITY_IMPERSONATION`；级别不足时探针失败，调用方按标准用户处理。身份判决使用 `CheckTokenMembership`（计入禁用与 deny-only 组），`TokenGroups` 只用于日志审计。
- **同步识别**：`ImpersonateNamedPipeClient` 与 `Impersonation::drop` 的 `RevertToSelf` 之间没有 `.await`，tokio worker 不会在执行中切换线程，impersonation 不越过本次调用。
- **DACL 生效**：管道拒绝远程客户端；DACL 由当前配置生成，变更对之后创建的实例生效。`admin_only_query` 在配置写锁内提交，下一次请求即生效；既有连接的每个请求都会再次授权。
- **并发限额**：连接数与重请求并发分别由信号量限制，避免连接洪泛与 O(records) 请求同时占用内存和卷读锁。
- **协议版本**：帧头与 `Hello` 携带显式 `PROTOCOL_VERSION`，与产品版本解耦，只在 wire 布局或消息语义变化时递增。连接必须先完成 `Hello`；版本不一致、未握手与未授权分别返回专用错误码。帧头版本在任何反序列化之前校验，不一致时按对端版本回帧。
- **配置乐观并发**：`GetConfig` 返回当前 revision；revision 是进程内单调递增的值，不写入 `service.toml`，服务重启归零，客户端须重读后才能提交。`SetConfig` 须回送 `expected_revision`；在 `config_apply_lock` 内顺序固定为先授权（`admin_only_query` 切换检查）、再比对 revision、再判断内容有无变更：revision 不符一律以 412 拒绝且配置不变（内容未变亦然）；revision 相符且内容无变更的提交（含重载相同文件）为成功空操作，不校验、不落盘、不推进 revision，但应用后钩子照常执行，错误态管线可借此重试；实际变更才推进 revision，校验后在临时文件上加固再原子落盘。
- **分页与摘要**：查询结果采用会话游标分页，不在一次响应中反序列化完整结果集；查询应答的卷摘要必须在释放卷读锁后读取。
- **客户端重试**：客户端连接使用退避重试；服务端每个连接独立处理，支持并发客户端。

### 3.1 错误码

`ResponsePayload::Error.code` 为机器可读错误码，常量与数值定义在 `cairn_protocol::message`。文本为英文技术描述，本地化由呈现层负责（UI-07）。

| 错误码 | 常量 | 含义 |
| --- | --- | --- |
| 400 | `ERROR_CODE_HANDSHAKE_REQUIRED` | 请求在 `Hello` 握手前到达，协议版本尚未协商。 |
| 401 | `ERROR_CODE_ADMIN_ONLY_QUERY` | `admin_only_query` 已开启且调用方不是管理员。 |
| 403 | `ERROR_CODE_UNAUTHORIZED` | 无法从访问令牌推导身份，或策略拒绝请求（含未认证调用方、非管理员修改 `admin_only_query`）。 |
| 409 | `ERROR_CODE_PROTOCOL_VERSION_MISMATCH` | 协议版本不一致，需同时更新应用与服务。 |
| 410 | `ERROR_CODE_SESSION_EXPIRED` | 查询会话不存在或已过期（失效、重载或压缩后）。 |
| 412 | `ERROR_CODE_CONFIG_REVISION_CONFLICT` | `SetConfig` 的 `expected_revision` 已不是服务当前配置 revision（另一写入方已改过配置），提交未应用；客户端须重读配置后重试。`409` 已表示协议版本不一致，故不复用。 |
| 416 | `ERROR_CODE_QUERY_TOO_COMPLEX` | 内容检索项超过 `MAX_CONTENT_TERMS`（16），或不同 `child:` 模式超过 `MAX_CHILD_FILTERS`（8），求值前整体拒绝。 |
| 417 | `ERROR_CODE_INVALID_REQUEST` | 请求参数无效或引用了未知来源。 |
| 429 | `ERROR_CODE_TOO_MANY_WATCHERS` | `WaitForIndexChange` 等待槽位耗尽时返回；调用方应关闭该长连接并退避，不得立即重连风暴。 |
| 500 | `ERROR_CODE_INTERNAL_ERROR` | 服务内部错误，请求未完成处理。 |

## 4. 权限使用

- **`SeRestorePrivilege`**：服务数据目录 owner 修复所必需；只有该特权允许把任意有效 SID 设为 owner。`SeTakeOwnershipPrivilege` 只能把 owner 设为自己可合法声明的 SID，仅有它时 elevated `--console` 会以 `ERROR_INVALID_OWNER` 失败。
- **特权恢复**：仅本次启用的场景在修复完成后恢复原状态；账户原本持有的启用状态不被改变，长期索引进程不会新增保留该特权。
- **`AdjustTokenPrivileges`**：可能在未分配全部权限时仍返回成功；必须以 `ERROR_NOT_ALL_ASSIGNED` 判定失败，不能只检查返回值。
- **受限启动的可选特权预启用**：worker 启动时尝试预启用 `SeAssignPrimaryTokenPrivilege` 与 `SeIncreaseQuotaPrivilege`；未持有（`ERROR_NOT_ALL_ASSIGNED`）时不视为失败，因为派生受限主令牌的 `CreateProcessAsUserW` 本身承担 fail-closed 门禁。此豁免不适用于上一条必须持有的特权调整。
- **服务数据 ACL**：只允许 SYSTEM 与内置 Administrators；桌面客户端不写入服务数据目录。
- **配置写入顺序**：新配置先写同目录临时文件，在其上施加并校验受限描述符与所有者（`enforce_restricted_acl`）后再原子替换；临时文件加固失败时不执行替换，目标文件保持原内容。
- **根目录保护**：服务数据根整体受保护，配置与日志随根目录覆盖，不逐个子目录枚举；启动时未被认证的 `service.toml` 不会因后续 reload 重新读取而变为可信。
- **存在性判断**：`Path::exists()` 不能用于创建决策，它把“不存在”与“存在但无权查询”都报为 `false`。只有 `NotFound` 是缺失；`PermissionDenied` 表示目录存在但不可列出，应进入 ACL 检查而不是 `create_dir_all`。
- **创建与修复分离**：先创建证明缺失的目录，再对每个位置独立执行 DACL / owner 修复；单点失败不阻止其余位置，首个失败最后返回。目录存在性由读取安全描述符本身证明，`READ_CONTROL` 是 owner 的隐式权限。
- **DACL 写入**：只需对象 owner 的隐式 `WRITE_DAC`，非特权进程也能完成；受保护 DACL（`PROTECTED_DACL`）切断 `%ProgramData%` 对 `BUILTIN\Users` 的继承。`enforce` 先写 DACL 再修 owner；owner 修复失败不回滚 DACL，DACL 校验优先。
- **owner 与 group**：分开写入；省略 group，避免无法以 `SY` 为主组的进程连 owner 写入都被拒绝。
- **启动前置**：服务启动先完成数据目录 ACL / owner 修复；失败则拒绝索引，不在未受控目录上运行。
- **并发与管道**：索引/查询代码不跨线程共享可变状态；管道读写必须带超时、背压与取消路径。

## 5. UAC 与提权操作

- 运行期唯一的管理员请求是启动已安装的服务，由 `Cairn.exe --start-service` 承担。提升的是产品自身映像，同意对话框显示 Cairn 的名称与图标；服务名固定写在代码里，不接受参数指定。
- `--start-service` 独占该进程：单独出现才执行启动；混入其他参数时以 `ERROR_INVALID_ARGUMENT` 退出，不初始化界面。
- 被提升的映像是本进程目录中的 `Cairn.exe`，其可信度取决于目录写权限。安装目录由安装器施加受保护 DACL，仅 SYSTEM 与 Administrators 可写。
- 需要管理员的验证与安装步骤合并为一个脚本，一次 UAC 提示，不按检查项分散弹窗。
- UAC 取消或超时后不循环重试；先完成所有非提权事项，再集中处理提权项。
- 提权脚本必须包含异常退出恢复逻辑，不能把服务或配置留在半完成状态。

## 6. 卸载

卸载必须移除服务注册、IPC 监听与程序目录，不留仍可连接的管道或服务残留。

## 7. 安全基线

| 安全措施 | 实现与验收标准 |
| --- | --- |
| 命名管道访问控制 | 创建时指定 `PIPE_REJECT_REMOTE_CLIENTS`，并注入 SDDL `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)`，仅允许本地交互式登录用户连接。 |
| 管道配置权限 | 未认证连接禁止修改服务端配置；本地已认证用户可提交索引配置，由 LocalSystem 校验并原子落盘，GUI 无需提权（SVC-05）；`admin_only_query` 仅管理员可改。 |
| 索引文件存储权限 | `%ProgramData%\Cairn\` 仅 SYSTEM 与管理员组可读写。 |
| Unsafe 收敛：安全入口 | 所有纯安全 crate 入口强制 `#![forbid(unsafe_code)]`（受 `xtask/src/hygiene_check.rs` 门禁约束），覆盖 `cairn-core`、`cairn-protocol`、`cairn-content`、`cairn-client`、`cairn-cli`、`cairn-service` 二进制入口、`cairn-worker` 二进制与解析模块、`cairn-setup-bin` 与 `cairn-install-guard` 入口及 `xtask`。 |
| Unsafe 收敛：FFI 边界 | Win32 FFI 与裸扇区 `unsafe` 收敛于 6 个 crate（`cairn-ntfs`、`cairn-service` 库、`cairn-app`、`cairn-setup`、`cairn-ui`、`cairn-worker` 库）；所有 `unsafe` 块配 `// SAFETY:` 说明，所有 `unsafe fn` 配 `# Safety` 文档。 |
| 第三方抽取隔离 | 富文档与外部文件的内容/属性抽取在 `CairnWorker.exe` 中执行；`cairn-service` 与 `cairn-content` 对工作进程及外部解析依赖（`lopdf`、`zip`、`quick-xml`、`chardetng`、`encoding_rs`）零直接与传递依赖。 |
| 隐私第一 | 零遥测、零后台回传。除用户主动触发的更新检查（WinHTTP 强制 HTTPS 与 TLS 1.2+、GitHub 主机白名单、关闭自动重定向并逐跳校验 `Location`、下载体积上限、SHA-256 校验与 `MoveFileExW` 原子替换）外不发起网络请求；内容索引默认关闭。 |

## 代码位置

- `crates/cairn-protocol/src/message.rs`：管道名、协议版本与请求/响应类型。
- `crates/cairn-service/src/pipe_server/`：管道实例、DACL、握手与请求处理。
- `crates/cairn-service/src/sync_engine/worker_runner.rs`：`CairnWorker.exe` 的 Job Object、低优先级与超时隔离。
- `crates/cairn-service/src/caller_auth.rs`：基于 access token 的调用方识别与授权。
- `crates/cairn-service/src/security.rs`：数据目录 ACL 与特权使用。
- `crates/cairn-service/src/main.rs`：`CairnService` 的 console / service 入口。

# 服务、IPC 与权限边界

## 1. 进程拓扑

| 进程 | 权限 | 职责 |
| --- | --- | --- |
| `Cairn.exe` | 标准用户 | NSH 桌面端与 Win32 Shell 写操作（`IFileOperation` / 回收站），不直读 `$MFT`。 |
| `CairnCli.exe` | 标准用户 | 命令行检索、导出与索引管理。 |
| `CairnService.exe` | LocalSystem | 只读 `$MFT`/USN 索引、文件夹源监控、只读日志与服务目录维护（`--console` 仅限开发测试）。 |
| `CairnWorker.exe` | 低优先级隔离 | Job Object（kill-on-close）、`BELOW_NORMAL` 与后台 I/O 隔离的纯 Rust 文档/属性解析；拒绝遍历重解析点，无管道暴露。 |

Worker 令牌从服务令牌派生并剥离除遍历通知外的全部特权（保留服务账户 SID 与完整性级别，按设计可写服务内容索引目录）。服务名固定为 `CairnService`。

## 2. 命名管道

唯一服务管道为 `\\.\pipe\Cairn.Service`：创建时指定 `PIPE_REJECT_REMOTE_CLIENTS`，默认 SDDL 为 `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)`（本地交互用户可读写），开启 `admin_only_query` 切为 `D:(A;;GA;;;SY)(A;;GA;;;BA)`。服务不可用时客户端显离线态。

## 3. 授权与协议

- **令牌鉴权**：身份严格由管道客户端 OS access token 推导（`CheckTokenMembership` 计入禁用与 deny-only 组）；`pid` 仅用于日志，`client_protocol_version` 仅用于协商。Windows 上无法识别身份的连接直接断开；`ImpersonateNamedPipeClient` 到 `RevertToSelf` 之间无 `.await`，防止跨线程泄漏模拟态。
- **策略生效与限流**：`Hello` 与 `Cancel` 始终允许；`admin_only_query` 仅管理员可改，既有连接的每次请求均重新鉴权。连接数与重请求并发由信号量限制，查询采用游标分页并在释放卷读锁后读取状态摘要。
- **协议版本**：帧头与 `Hello` 携带独立于产品版本的 `PROTOCOL_VERSION`，帧头版本在反序列化前校验；未握手、版本不匹配与未授权返回专用错误码。
- **配置乐观并发**：`GetConfig` 返回进程内递增 revision（不落盘，重启归零）；`SetConfig` 须回送 `expected_revision`，在 `config_apply_lock` 内固定按**授权检查 → revision 比对（不符回 412 且不变更）→ 无变更判定**顺序执行：revision 相符且内容无变更为空操作（仅启动配置不可信且要求持久化时落盘，应用后钩子照常执行），实际变更才推进 revision、校验并原子落盘。

### 3.1 错误码

常量定义于 `cairn_protocol::message`，客户端负责本地化（UI-07）：

| 错误码 | 常量 | 含义 |
| --- | --- | --- |
| 400 | `ERROR_CODE_HANDSHAKE_REQUIRED` | 请求在 `Hello` 握手前到达。 |
| 401 | `ERROR_CODE_ADMIN_ONLY_QUERY` | 开启 `admin_only_query` 且调用方非管理员。 |
| 403 | `ERROR_CODE_UNAUTHORIZED` | 无法推导身份或策略拒绝（含非管理员修改 `admin_only_query`）。 |
| 409 | `ERROR_CODE_PROTOCOL_VERSION_MISMATCH` | 协议版本不一致，需同步更新应用与服务。 |
| 410 | `ERROR_CODE_SESSION_EXPIRED` | 查询会话不存在或已过期。 |
| 412 | `ERROR_CODE_CONFIG_REVISION_CONFLICT` | `SetConfig` 的 `expected_revision` 过期，须重读配置后重试。 |
| 416 | `ERROR_CODE_QUERY_TOO_COMPLEX` | 内容词超 16 个或不同 `child:` 模式超 8 个，求值前拒绝。 |
| 417 | `ERROR_CODE_INVALID_REQUEST` | 请求参数无效或引用未知来源。 |
| 429 | `ERROR_CODE_TOO_MANY_WATCHERS` | `WaitForIndexChange` 槽位耗尽，客户端须关闭并退避。 |
| 500 | `ERROR_CODE_INTERNAL_ERROR` | 服务内部错误。 |

## 4. 权限使用

- **特权最小化**：修复数据目录 owner 需临时启用 `SeRestorePrivilege` 并仅在本次启用后恢复原态；`AdjustTokenPrivileges` 须以 `ERROR_NOT_ALL_ASSIGNED` 判败（Worker 启动预启用 `SeAssignPrimaryTokenPrivilege`/`SeIncreaseQuotaPrivilege` 例外，由 `CreateProcessAsUserW` 承担 fail-closed 门禁）。
- **目录与配置加固**：`%ProgramData%\Cairn\`（`root`/`index`/`content`/`logs`）与 `service.toml` 仅允许 SYSTEM 与 Administrators，切离 `%ProgramData%` 继承（`PROTECTED_DACL`）。`prepare_data_layout` 按父到子逐个创建并施加无继承位 `RESTRICTED_SDDL`（根加锁失败跳过创建缺失子目录，单点失败不阻断其余检查）；目录存在性以 `NotFound` vs `PermissionDenied` 区分，禁用 `Path::exists()`。先写 DACL 再修 owner（省略 group），启动期加固失败拒绝索引。
- **配置原子写入**：新配置先写同目录临时文件、施加并校验受限 ACL 后原子替换，加固失败保持原文件不变。

## 5. UAC、卸载与安全基线

- **提权边界**：运行期自我提权仅用于 `Cairn.exe --start-service`（提升同目录受信 `Cairn.exe`）与经 SHA-256 校验并加锁的 `CairnSetup.exe`；`--start-service` / `--stop-service` 独占进程，混参返回 87 且不初始化界面。安装目录仅 SYSTEM/Administrators 可写。
- **卸载清理**：必须移除服务注册、IPC 监听与程序目录，不留可连接管道或残留服务。
- **Unsafe 收敛**：所有纯安全入口与子模块强制 `#![forbid(unsafe_code)]`（完整清单由 `xtask/src/hygiene_check.rs` 门禁固化）；FFI 与裸扇区 `unsafe` 收敛于平台与底层模块，全部配 `// SAFETY:` 与 `# Safety`。
- **隐私与更新传输**：零遥测，除用户主动检查更新外不联网；WinHTTP 强制 HTTPS/TLS 1.2+、GitHub 白名单、禁用自动重定向并逐跳校验 `Location`、限体积并校验 SHA-256 后原子落盘。

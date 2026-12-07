# 索引、同步与多来源管线

本文件定义 Cairn 索引层（NTFS `$MFT` / USN、`IndexSource` 文件夹源、内容索引、扩展属性索引与只读索引日志）的不变量与并发边界。

## 1. 数据真值与持久化

- **先落盘，再宣布同步完成**：索引快照写入未确认前不得上报 `Synced`。
- **原子替换**：索引与配置文件使用临时文件加原子替换，异常退出不留半个可解析文件。
- **快照校验**：校验和覆盖实际写入载荷；记录计数与目录大小有效性位按固定头偏移读写并校验版本与边界，匹配 `INDEX_MAGIC` / `INDEX_VERSION`。
- **目录大小**：每个新文件沿 `parent_idx` 链累加，扫描后以全量聚合为持久化权威值，删除墓碑祖先时移除整棵子树总量；表格显示、排序与 `size:` 过滤共用同一值。

## 2. USN 与增量修复

- 启动先核验 `(volume_serial_number, usn_journal_id, next_usn)`：日志 ID 变更或 USN 落出 `[first_usn, next_usn]` 窗口时仅重建该卷（`Rebuilding`），其余卷立即可搜；无日志卷降级为 `SnapshotMode` 并支持定时重扫，快照本身不证明新鲜度。
- 全量扫描前记录 T0，结束后回放 T0 至 journal tail 的增量；回放未到 tail 前保持 `CatchingUp`，且每次轮询（含空批次）都查询 tail（常态 500ms、追赶 50ms 复用 512 KiB `usn_read_buf`）；journal backlog 超 64 MiB 时改用全新 `$MFT` 扫描。
- `Synced` 只能由 journal catch-up 或活跃目录 watcher 产生；`VolumeStatus::set` 拒绝 `Synced`，`restore` 只回滚卷曾持有的状态。
- 识别硬链接变更（每非 DOS 名称独立记录，不误判增删）；`USN Created` 不携带文件大小，去抖阶段重新读取磁盘元数据与属性位；目录重命名不产生子项 USN 记录但影响子树路径与排除判定。
- 启动先压缩旧缓存并保留待处理 FRN 变更集（数据变更、重命名、内容删除），再开放查询。

## 3. 并发、内存与流式查询

- 不跨线程共享可变状态。`MultiVolumeEngine` 遵循全局锁序：

```text
persist_lock
→ config_apply_lock
→ volumes
→ folder_sources
→ folder_watchers
→ property_pipeline.(tables → refresh → status)
→ index_journal
```

- **次要边**：`volumes -> config | summary_cache`、`folder_sources -> folder_scanning`、`config_apply_lock -> config`。
- **叶锁**：`volume.exclusion_cache`、`content_pipeline.(commands, cancel_lock, inline_clear_lock, folder_documents)`；文件夹文档注册表与种子节流状态（待写变更数与上次写出时刻）同属 `folder_documents` 锁；`usn_read_buf` 非叶锁，跨越 `volumes`、`config`、`property_pipeline.tables` 与 `index_journal`。
- **文件夹状态同步**：`folder_status_sync` 锁内读写 generation，锁外取源摘要与属性代次后再重查并单独发通知，严禁在 `folder_sources`、`property_pipeline.refresh` 或 `index_journal` 锁内唤醒等待器。
- **摘要与配置防竞争**：响应封套从 `summary_cache` 读卷状态避免被长查询阻塞；`config_apply_lock` 串行保护配置比较到管线切换。
- **代次与会话防过期**：卷表 `generation` 随变更递增以拒绝过期分页游标；最后一个客户端断开时持有连接注册锁直到会话清理完成，随后释放预排序与路径缓存（细则见 [performance.md](performance.md)）。
- **服务目录防自索引**：服务自有目录（索引、内容、配置、日志）按 FRN 排除，防止自身写入循环入库。
- **查询投影**：查询通过只读借用投影 [`SourceView`](../../crates/cairn-core/src/query.rs) 与 `EvalContext` 执行，使多卷索引与文件夹源共享过滤、评分与排序语义；不跨 `render` 触发分页，由滚动/偏移钩子或 `defer` 调度。

### 3.1 排除规则只有一套语义（IDX-09）

- **路径段边界**：`node_modules` 只匹配同名路径段而不误伤 `node_modules_cache`；含分隔符如 `target\debug` 匹配连续段；`C:\Users` 匹配到段边界。
- **规则集分离与热改**：文件名查询读 `excluded_paths`，内容索引叠加 `content_excluded_paths`（从而可单独排除系统/依赖目录）；`SetConfig` 修改后分别在下次查询或下次建索生效，无需重启。

## 4. `IndexSource` 与文件夹索引源

现状限定：当前实现为 NTFS 卷与文件夹源两个具体类型。查询侧只读投影已由 `IndexSource` trait 收口（[`index_source.rs`](../../crates/cairn-service/src/sync_engine/index_source.rs)：`view`、`presorted_order`、`frn_lookup`、`source_id`），两类来源经该投影共享查询、预排序分发与 FRN 查找语义（见 §3）；摄入生命周期按来源具体实现、不强行统一：NTFS 卷经 USN 日志增量推进，文件夹源经目录扫描与监视事件推进，二者状态机与失败语义不同，统一上卷只会以可选分支掩盖分化。

- **统一抽象**：NTFS 卷保持 `$MFT` / USN 管线；其余来源须满足两组义务——只读投影实现 `IndexSource` trait（稳定身份 ID 而非易复用的盘符、统一预排序与 FRN 查找），生命周期义务按来源实现（可取消首次扫描、变更监控溢出降级重扫、独立五态状态机、统一排除与结果合计），且完全由 `LocalSystem` 服务独占管理（无用户态回退，仅覆盖服务身份可读路径，映射网络盘/云盘/远程索引不在范围）。
- **文件夹源不变量**：
  - 路径 canonicalize 后大小写不敏感去重并作为身份；拒绝 UNC、设备路径、相对路径、reparse point 根、不存在目录及与未排除 NTFS 卷重叠的路径。
  - 扫描期间先挂 watcher 缓冲事件再回放，监控就绪前维持 `SnapshotMode`，就绪后切 `Synced`；watcher 失败或反复溢出保持 `SnapshotMode` 并按重试预算抑制无限重扫（默认每日重扫 `86400s`，`folder_rescan_interval_secs = 0` 关闭）；离线来源保留快照并标注 `Offline`。
  - 文件夹源无 NTFS FRN，使用源内稳定 ID（硬链接不适用），各自维护 generation、排除 epoch 与预排序快照；盘符作用域（如 `c:`）仅适用于 NTFS 卷；侧栏点击源行限定文件夹源作用域，再次点击该行、切换文件类型、进入回收站或清空查询时释放，无作用域时文本查询跨来源合并。

## 5. 内容索引与扩展属性

- **进程与依赖隔离**：全文与属性提取全部在低优先级隔离进程 `CairnWorker.exe`（纯 Rust 解析器，禁用 Shell / 第三方 handler）执行；`cairn-service` 仅在无活动内容线程时执行显式 `clear_index_inline`。
- **内容索引生命周期**：默认关闭；关闭先停活动 worker 再清理索引，关闭失败不在活动配置下误删；回填完成标记携带 `CONTENT_BACKFILL_SCHEMA`，版本变更触发重建；启用期间可见进度与错误原因，关闭/清空均不影响文件名索引。
- **文件夹内容回填计数**：全量回填总计为卷合格文件与各文件夹源合格文件之和，卷批次与文件夹批次共用同一进度计数先后推进；文件夹任务沿用扩展名白名单、单文件大小上限与内容排除规则，键为 `(sid, 源内 frn)`。
- **文件夹文档种子**：回填完成标记落盘时同时原子写出文件夹文档种子（`folder-documents.bin`）：按 sid 分组、组内与组间均排序的源内 frn 集，带魔数、schema 与校验和。启动恢复时解码校验魔数、校验和、schema 与条目序，并核对 sid 集与标记登记的文件夹源一致；种子缺失（存在文件夹源时）、损坏或 sid 重派后不匹配（源移除后重加按新 sid 派发）即作废并整轮重建。
- **文件夹增量、删除导出与失败重导出**：增量删除按文档注册表与存活集差分导出，源移除时导出其全部文档删除，源仍在但无存活集（离线快照）时不导出删除，与文件名快照一致。增量批次仅在成功后登记注册表（任务与删除一并登记，删除置于末块），失败批次不登记，下一轮对账按注册表与存活集差集重导出删除。
- **扩展属性侧表**：按（来源，记录）键存高频属性（时长、作者、标签、尺寸、帧速率），未开启不分配；槽位记录修改时间并在提交与读取时核验版本防过期；单文件崩溃或超时只计入失败数降级，不阻塞文件名查询；在 USN、文件夹变更及来源重扫后按（来源，记录）增量重抽与清理失效槽位。

## 6. 只读索引日志

- 由 NTFS USN 与索引源扫描/监控事件派生，内存采用定长元数据加 span（FIFO 淘汰推进读指针，禁用即释放缓冲；外部上限 20 万条 / 32 MiB），仅通过只读管道与 CLI/GUI 查询和导出，不保存至网络且不提供写接口或 GUI 文件操作撤销。

## 代码位置

- `crates/cairn-service/src/sync_engine/`：USN、索引日志、内容/属性双管线、`worker_runner.rs`、`folder_source.rs` 与 `volume_index/`（`mod.rs`、`presort.rs`、`refresh.rs`）。
- `crates/cairn-core/src/engine.rs`、`crates/cairn-core/src/query.rs`、`crates/cairn-core/src/syntax.rs`：`SourceView`、`EvalContext`、语法解析与查询过滤。
- `crates/cairn-core/src/dir_size.rs`、`crates/cairn-core/src/file_kind.rs`：目录后代大小聚合与文件类别判定。

## 排除匹配与会话分页不变式

- 排除段规则在分段边界上匹配连续片段，例如 `node_modules` 命中 `C:\proj\node_modules` 而不命中 `node_modules_cache`。候选路径先折叠 `.` 与 `..` 段，规则应写折叠后的形式。绝对前缀规则在解析期同时存储词法规范化与规范两种拼写，只枚举其自身拼写：按原样书写的拼写（短名或 junction 别名）与规范拼写均可命中；其他别名拼写与混合拼写不枚举，生产候选全程采用单拼写构造。盘符相对拼写（如 `C:..\x`）在解析期拒绝，不排除任何路径。位于文件夹根之下的 junction 叶记录保留自身名称、不改用目标名，按目标路径书写的规则不排除该叶记录；junction 子树本身从不下降。
- 查询会话的分页只在每个触及来源仍保持查询时刻的表代次时服务。来源表被重建后，缓存索引可能指向另一行或越界，故拒绝该页并返回会话过期；来源已不在表中时跳过缺失行，偏移越过长度时返回空页并成功。查询标识为客户端本地计数，归属是注册表键的一部分，过期标识不能取消其他客户端的查询。

# 索引、同步与多来源管线

本文件定义 Cairn 索引层（NTFS `$MFT`/USN、`IndexSource` 文件夹源、内容索引、扩展属性与只读日志）的核心不变量与并发边界。

## 1. 数据真值与持久化

- **先落盘后声明同步**：索引快照写入确认前不得上报 `Synced`。
- **原子落盘与校验**：快照与配置均经临时文件原子替换；快照按 `INDEX_MAGIC` / `INDEX_VERSION` 与载荷校验和验证完整性。
- **目录大小**：新文件沿 `parent_idx` 累加，扫描后以全量聚合为持久化真值，删除目录墓碑时扣除整棵子树；显示、排序与 `size:` 共用同一值。

## 2. USN 与增量修复

- 启动核验 `(volume_serial_number, usn_journal_id, next_usn)`：日志 ID 变更或 USN 脱窗仅重建该卷（`Rebuilding`），其余卷立即可搜；无日志卷降级 `SnapshotMode` 并支持重扫。
- 全量扫描前锚定 T0，扫描后回放至 journal tail；未追平前维持 `CatchingUp`（常态 500ms / 追赶 50ms 轮询），backlog 超 64 MiB 转全新 `$MFT` 扫描。
- `Synced` 仅能由 USN catch-up 或活跃目录 watcher 产生；硬链接按非 DOS 名称独立记录，USN 创建事件在去抖阶段补读磁盘元数据与属性位。
- 启动先压缩旧缓存并保留待处理 FRN 变更集，再开放查询。

## 3. 并发、内存与流式查询

- 不跨线程共享可变状态，`MultiVolumeEngine` 遵循严格全局锁序：

```text
persist_lock → config_apply_lock → volumes → folder_sources → folder_watchers
→ property_pipeline.(tables → refresh → status) → index_journal
```

- **次要与管线锁约束**：
  - 次要边：`volumes -> config | summary_cache`、`folder_sources -> folder_scanning`、`config_apply_lock -> config`。
  - 管线锁：`content_pipeline.seed_write_lock -> content_pipeline.(status, folder_documents)`；`usn_read_buf` 为非叶锁，跨越 `volumes`/`config`/`property_pipeline.tables`/`index_journal`。
  - 唤醒规则：`folder_status_sync` 必须在释放 `folder_sources`/`property_pipeline.refresh`/`index_journal` 后通知等待器；响应封套从 `summary_cache` 读状态，避免被长查询阻塞。
- **代次与会话防过期**：卷表 `generation` 随变更递增；分页会话校验各来源代次，来源重建返回会话过期（410），偏移越界返回空页。查询 ID 绑定连接归属；末客户端断开时释放预排序与路径缓存（细则见 [performance.md](performance.md)）。
- **防自索引**：服务自有数据目录按 FRN 排除。
- **统一只读投影**：所有来源经 [`SourceView`](../../crates/cairn-core/src/query.rs) 与 `EvalContext` 共享过滤与排序语义。

### 3.1 排除规则（IDX-09）

- **段边界匹配**：`node_modules` 仅匹配完整路径段（不误伤 `node_modules_cache`）；候选路径先折叠 `.` / `..`。
- **拼写与 junction**：绝对前缀同时保留词法与规范拼写；拒绝盘符相对路径（如 `C:..\x`）；文件夹源下的 junction 叶记录保留自身名称，永不下降其目标子树。
- **规则分离与热改**：文件名查询读 `excluded_paths`，内容索引叠加 `content_excluded_paths`，`SetConfig` 修改热生效。

## 4. `IndexSource` 与文件夹索引源

查询侧由 [`IndexSource`](../../crates/cairn-service/src/sync_engine/index_source.rs) trait 统一只读投影（`view`、`presorted_order`、`frn_lookup`、`source_id`、`stamp`）；摄入生命周期按 NTFS 卷（USN）与文件夹源（扫描 + watcher）各自实现，均由 `LocalSystem` 服务独占管理（无用户态回退，不含网络盘/云盘）。

- **身份与准入**：路径规范化后大小写不敏感去重；拒绝 UNC、设备路径、相对路径、reparse point 根、不存在目录及与未排除 NTFS 卷重叠的目录。
- **状态与重扫**：扫描前先挂 watcher 缓冲事件，就绪后切 `Synced`；watcher 异常或持续溢出保持 `SnapshotMode` 并受重试预算约束，支持每日重扫（默认 `86400s`，`0` 关闭）；离线来源保留快照并标 `Offline`。
- **作用域**：文件夹源使用源内稳定 ID（盘符限定仅用于 NTFS 卷）；界面经搜索框范围选择器切换来源作用域。

## 5. 内容索引、扩展属性与只读日志

- **进程隔离**：全文与属性抽取均在低优先级 `CairnWorker.exe`（纯 Rust 解析器，禁用 Shell/IFilter）执行；服务仅在无活动内容线程时执行内联清空。
- **内容索引与文件夹文档种子**：默认关闭；关闭先停 Worker 再清理，失败不误删。全量回填合并统计卷与文件夹源合格文件（键为 `(sid, frn)`，卷与文件夹 `sid` 段不重叠）。回填完成标记（携带 `CONTENT_BACKFILL_SCHEMA`）与文件夹文档种子（`folder-documents.bin`，含魔数、schema 与校验和）同步原子落盘；启动恢复校验失败或 `sid` 集合不匹配时丢弃并整轮重建。
- **文件夹内容增量对账**：删除集按文档注册表与存活集差分导出（离线保留快照时不导出删除，源移除导出全部删除）；仅成功批次登记注册表，失败批次下轮自动重导出。
- **扩展属性侧表**：按 `(source, record)` 存时长、作者、标签、尺寸、帧速率；未开启零分配；槽位按修改时间与版本校验防过期；单文件失败降级不阻塞文件名查询，随 USN/文件夹变更增量重抽。
- **只读索引日志**：由 USN 与文件夹事件派生，内存定长环缓冲（上限 20 万条 / 32 MiB，禁用即释放），仅提供只读查询与导出。

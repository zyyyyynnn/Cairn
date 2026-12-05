# 质量门禁与测试

> 测试分层规则、`PROPTEST_CASES` 配额、`#[ignore]` 台账与人工验证方式见 [testing.md](testing.md)。

## 分层测试策略

| 层级 | 工具与位置 | 覆盖目标 |
| --- | --- | --- |
| 单元测试 | `cargo test` | 语法 AST、运算符优先级、通配符、过滤条件、日期与大小计算及核心协调接口。 |
| 属性与差分测试 | `proptest`、`tests/integration` | 查询解析无 panic、通配/正则 DFA/NFA 一致性、`NamePool` 插入取回与 UTF-8 折叠不变量。 |
| NTFS / 索引一致性 | `cairn-service` `sync_engine::tests` | 内存 `VolumeIndex` 上的 MFT/USN、硬链接重命名保留、万次随机操作增量与全量重建零差异（SM-5）及单卷自愈。 |
| 安全与权限 | `cairn-service` `security::tests` | 默认与管理员 SDDL（SY/BA/IU 授权、NU/WD 拒绝）、内核安全描述符构造与目录/配置 DACL 收紧。 |
| UI 与无障碍 | `CairnApp` 无头契约 + 真实窗口验收 | 快捷键注册表、AccessKit 角色、导航焦点、布局与视觉渲染。 |
| 输入法专项 | 手工与集成核验清单 | 微软拼音、搜狗拼音、微信输入法的组合输入、候选窗与选区行为。 |
| 性能与内存门禁 | `xtask bench-query --check` | 10 万条合成语料下，`VolumeIndex::memory_footprint()` 空闲与单列排序态 **≤ 125 B/record**，查询 P95 回归上限 250ms。不带 `--check` 时对给定语料运行同一账本；语料缺失时回退到同一合成夹具。SM-1 的 400 万条目标由发布前 release 实测。 |

`PROPTEST_CASES` 分层配额见 [testing.md](testing.md)。

## 静态检查与回归门禁

代码变更合入与构建交付必须通过以下检查：

| 顺序 | 门禁 | 覆盖内容 |
| --- | --- | --- |
| 1 | `cargo fmt --all --check` | 根目录 [rustfmt.toml](../../rustfmt.toml) 格式规则。 |
| 2 | `cargo clippy --workspace --all-targets -- -D warnings` | 继承根 [Cargo.toml](../../Cargo.toml) 的 `[workspace.lints]` 与 [clippy.toml](../../clippy.toml)（统一禁止原始 GPUI 颜色构造器，主题色走 `cairn_ui::theme`）。 |
| 3 | `cargo doc --workspace --no-deps` | `RUSTDOCFLAGS=-D warnings` 零警告。 |
| 4 | `cargo xtask check` | 依次执行全部仓库子检查（详见下文 `xtask check` 子检查表）。 |
| 5 | `cargo deny check` | 仅针对 `x86_64-pc-windows-msvc` 校验许可证、安全漏洞与 yanked 依赖；配置与例外理由见 [deny.toml](../../deny.toml)。 |
| 6 | `cargo run --release -p xtask -- bench-query --check` | release 编译后运行内存与查询延迟回归门禁。 |

本地提交前使用 `cargo xtask verify`（一次执行 `fmt`、`repository-gates`、`clippy` 与 `test`）；参数用法、`cargo xtask` 别名规则及输出行为详见 [testing.md](testing.md)。

### `xtask check` 子检查

以下子检查由 [xtask/src/](../../xtask/src/) 实现，各校验细节与存量基线以源码为准：

| 顺序 | 子检查 | 职责边界 |
| --- | --- | --- |
| 1 | `check-i18n` | 排除测试代码后的中英 `.ftl` 文案键值对齐与插值变量一致性。 |
| 2 | `check-size` | 单文件总行数与纯生产行数上限，并对历史存量实施双向棘轮。 |
| 3 | `check-tests` | 拦截测试区静默跳过、裸 `is_err()` 断言、非虚拟时钟 `sleep`、无兜底条件断言与原始 GPUI 颜色字面量（存量双向棘轮）。 |
| 4 | `check-comments` | 强制全仓许可证头、允许的注释类别与公开契约 rustdoc 规则（实现见 [comment_check.rs](../../xtask/src/comment_check.rs)）。 |
| 5 | `check-docs` | 校验必需文档页面存在与工作区相对链接可解析。 |
| 6 | `check-hygiene` | 校验 `[workspace.lints]` 继承、纯安全入口 `#![forbid(unsafe_code)]`、`cairn-service` / `cairn-content` 解析依赖隔离、反抑制 lint、`#[ignore]` 台账同步与文案符号规范。 |
| 7 | `version` | 校验产品版本号仅存在于 `Cargo.toml`、`Cargo.lock` 与 `CHANGELOG.md`，成员包继承 `version.workspace = true`，数字格式满足 MSI 字段上限，且 [release.md](release.md) §6.1 的来源路径有效。 |
| 8 | `check-changelog` | 校验根目录 `CHANGELOG.md` 存在且顶部为 `## Unreleased`、`###` 分类名称与顺序合法、正文无 `#<number>` 引用，以及已发布节符合 MSI 三段式约束与有效日期。 |

Rust 注释只保留许可证头、公开模块/API 文档、`SAFETY:` 契约及必要决策链接，禁用临时标记、编号流水账与阶段标识；具体判定规则以 [comment_check.rs](../../xtask/src/comment_check.rs) 为准。

## 变异测试

变异测试不阻塞合入；本地抽检与 GitHub Actions 手动全量扫描命令见 [testing.md](testing.md)。

## CI 路径分流

CI 流水线（[.github/workflows/ci.yml](../../.github/workflows/ci.yml)）与 PR 标题校验（[.github/workflows/pr-title.yml](../../.github/workflows/pr-title.yml)）按变更风险分流，控制重复构建并维持必需检查 fail-closed：

- PR 按改动路径裁剪测试与打包任务，release 二进制构建使用 `lto=off`（`opt-level=3`）以缩短反馈时间；`Benchmark / Query` 与常规 `main` / `merge_group` 保持 ThinLTO 全量验证。
- 匹配 `chore(release): prepare v` 的 `push` 提交跳过重复 `CI` 构建，由发布工作流接管门禁、安装包构建与 GitHub Release 发布。

## 中文输入法（IME）验收清单

对微软拼音、搜狗拼音与微信输入法分别执行：

1. 连续输入长拼音并选词上屏，验证无多余字符、重复字符与丢字。
2. 组合期间使用 Backspace、方向键与数字键选词，缓冲区与高亮保持稳定。
3. 候选窗紧随光标右下；主窗口位于屏幕底部边缘时安全上翻或避让，不遮挡输入行。
4. 搜索框内反复切换中英文模式（Shift 与 CapsLock），不产生乱码。
5. 已有中文前缀（如 `content:架构 `）时继续输入拼音，光标与选区坐标稳定。
6. 在 1.0×、1.25×、1.5×、1.75× 与多显示器缩放比例下重复第 1–5 项，位置坐标精确。

## 关键技术验收清单

| 验收项 | 通过标准 |
| --- | --- |
| GPUI Kit Input + 三款输入法 | 完整通过“中文输入法（IME）验收清单”第 1–6 项。 |
| 虚拟 DataTable 渲染 100 万行 | 连续高速滚动 **≥ 60 FPS**，内存平稳无泄漏。 |
| CJK 字体回退、高 DPI、多显示器 | 中文无方块字；跨缩放拖动时排版与光标无错位。 |
| MFT 流式分块解析吞吐量 | 满足 IDX-02 与 NFR-01；NVMe 首次全量扫描 **≤ 15 秒**。 |
| 管道访问控制 | 标准交互用户可连接；远程与未授权连接被阻断。 |
| Tantivy + CJK bigram 索引 | 中英混排召回满足 CNT-03，索引体积在预算内。 |
| 托盘、单实例与事件循环 | 全局热键 `Ctrl+Alt+Space` 协同稳定；多实例正确唤醒；无死锁。 |
| Windows 10 (1809+) / 11 | 两个系统版本下服务与桌面端均能启动并执行功能。 |

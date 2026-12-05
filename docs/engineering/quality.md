# 质量门禁与测试

> 测试通过标准以实际命令输出为准。

## 1. 自动化测试与质量门禁

### 1.1 分层测试策略

| 层级 | 工具与位置 | 覆盖目标 |
| --- | --- | --- |
| 单元测试 | `cargo test` | 语法 AST、运算符优先级、通配符、过滤条件、日期与大小计算及模块协调 Seam。 |
| 属性与差分测试 | `proptest`、`tests/integration` | 查询解析无 panic、通配/正则 DFA/NFA 一致性、`NamePool` 插入取回与 UTF-8 折叠不变量。 |
| NTFS / 索引一致性 | `cairn-service` `sync_engine::tests` | 内存 `VolumeIndex` 上的 MFT/USN、硬链接重命名保留、万次随机操作增量与全量重建零差异（SM-5）及单卷自愈。 |
| 安全与权限 | `cairn-service` `security::tests` | 默认与管理员 SDDL（SY/BA/IU 授权、NU/WD 拒绝）、内核安全描述符构造与目录/配置 DACL 收紧。 |
| UI 与无障碍 | `CairnApp` 无头契约 + 真实窗口验收 | 快捷键注册表、AccessKit 角色、导航焦点、布局与视觉渲染。 |
| 输入法专项 | 手工与集成核验清单 | 微软拼音、搜狗拼音、微信输入法的组合输入、候选窗与选区行为。 |
| 性能与内存门禁 | `xtask bench-query --check` | 10 万条合成语料下，`VolumeIndex::memory_footprint()` 空闲与单列排序态 **≤ 125 B/record**，查询 P95 回归上限 250ms。不带 `--check` 时对给定语料运行同一账本；语料缺失时回退到同一合成夹具。SM-1 的 400 万条目标由发布前 release 实测。 |

属性测试用例数由 proptest 原生 `PROPTEST_CASES` 分层控制：PR 与日常本地运行使用默认配额（256）；发布前深扫在本地显式提高，例如 `PROPTEST_CASES=1024`。

### 1.2 静态检查与回归门禁

代码变更合入与构建交付必须无条件通过：


| 顺序 | 门禁 | 覆盖内容 |
| --- | --- | --- |
| 1 | `cargo fmt --all --check` | 根目录 `rustfmt.toml` 格式规则。 |
| 2 | `cargo clippy --workspace --all-targets -- -D warnings` | 继承 `[workspace.lints]`；10 项 clippy `deny`、4 项 `warn`、rustdoc 断链检查；`clippy.toml` 以 `disallowed-methods` 拦截 12 个原始 GPUI 颜色构造器，主题色统一走 `cairn_ui::theme`。 |
| 3 | `cargo doc --workspace --no-deps` | `RUSTDOCFLAGS=-D warnings` 零警告。 |
| 4 | `cargo xtask check` | 依次执行 §1.2.1 的八项子检查；默认全部执行并汇总，`--fail-fast` 遇首个失败停止。 |
| 5 | `cargo deny check` | 许可证、安全漏洞与 yanked 依赖；配置见 `deny.toml`。 |
| 6 | `cargo run --release -p xtask -- bench-query --check` | release 编译后运行 `CairnXtask.exe bench-query --check`，执行内存与查询延迟回归门禁。 |
| 7 | 版本治理 | 见 §1.2.1 的 `version`。 |

`cargo xtask verify` 是本地提交前的一站式入口，依次执行 `fmt`、`repository-gates`、`clippy` 与 `test`。
它默认 fail-fast；`--keep-going` 继续执行后续顶层命令，`--skip-tests` 跳过测试，`-p <crate>` 可重复并限定 clippy 与 test 目标。
`repository-gates` 在单个分组内收集全部八项门禁失败，不产生嵌套分组。

`cargo xtask` 别名仅用于无需 `bench` / `package` 特性的轻量命令；`bench-query` 与 `package` 继续使用 `cargo run -p xtask -- ...`。输出层在 Terminal、GitHub Actions 与 Plain 管道模式间自动适配，子进程原生 stdout/stderr 实时透传，不做缓冲隐藏或正则改写。

clippy 的 10 项 `deny` 规则：

- `allow_attributes`、`allow_attributes_without_reason`、`undocumented_unsafe_blocks`、`missing_safety_doc` 与 `await_holding_lock`。
- `too_many_arguments`、`large_enum_variant`、`dbg_macro`、`todo` 与 `unimplemented`。

4 项 `warn` 规则为 `uninlined_format_args`、`redundant_closure_for_method_calls`、`unnested_or_patterns` 与 `manual_let_else`。

Rust 侧另有 `unsafe_op_in_unsafe_fn = "deny"`、`elided_lifetimes_in_paths = "warn"` 与 rustdoc `broken_intra_doc_links` / `private_intra_doc_links = "deny"`。

#### 1.2.1 `xtask check` 子检查

| 顺序 | 子检查 | 校验内容 |
| --- | --- | --- |
| 1 | `check-i18n` | 排除 `#[cfg(test)]` 后的本地化键值对齐、`{ $var }` 插值变量一致性。 |
| 2 | `check-size` | 单文件 2000 行总上限、1000 行纯生产上限；9 个历史超标文件双向棘轮。 |
| 3 | `check-tests` | 测试区静默跳过、裸 `assert!(...is_err())`、非虚拟时钟 `sleep`、无 `else` 兜底条件断言与原始 GPUI 颜色字面量；存量双向棘轮。 |
| 4 | `check-comments` | 全仓注释例外、许可证头存在性与有效可见性。 |
| 5 | `check-docs` | 必需页面存在；根相对与工作区相对链接可解析。 |
| 6 | `check-hygiene` | `[workspace.lints]` 继承、15 处纯安全入口 `#![forbid(unsafe_code)]`、`cairn-service` / `cairn-content` 的 manifest 与 `Cargo.lock` 传递依赖隔离、9 项可抑制 `deny` lint 反抑制、`#[ignore]` 台账与 `testing.md` 同步、文案与符号规范。 |
| 7 | `version` | 产品版本字面量只出现在 `Cargo.toml`、`Cargo.lock` 与 `CHANGELOG.md`（若存在）；成员使用 `version.workspace = true`；数字三段式、前导零与 MSI 字段上限；`release.md` §6.1 的来源路径存在。 |
| 8 | `check-changelog` | 校验根目录 `CHANGELOG.md` 存在且顶部为 `## Unreleased`、`###` 分类名称与顺序合法、正文无 `#<number>` 引用，以及已发布节符合 MSI 三段式约束与有效日期。 |

Rust 注释只允许以下类别：

- 每个 `.rs` 必须存在的许可证头。
- crate / module 文档。
- 仅从库目标公开模块链或 `pub use` 重导出可达的 `pub` 项 rustdoc。
- Clap / unsafe 工具消费文档。
- 邻接 `unsafe {` 块的 `SAFETY:` 注释。
- 经验证的决策链接。

bin-only crate、`pub(crate)` 模块与 `#[cfg(test)]` 项的 rustdoc 不属于公开契约。

`TODO` / `FIXME` / `XXX` / `HACK`、编号步骤（`N.`、`N)`）、`Issue #` / `PR #` 编号与 `Seam` / `Phase` / `Round` / `Step` 阶段标记一律拒绝；其余全仓 `.rs` 注释由 `check-comments` 拒绝。

`deny.toml` 只针对 `x86_64-pc-windows-msvc`；许可证白名单与 GPUI 栈的 unmaintained 例外均有理由记录。漏洞与 yanked 不设全局忽略，新增 ignore 必须附上游依据。

### 1.3 变异测试

变异测试不阻塞合入。

- 本地准备：先 `New-Item -ItemType Directory -Force scratch | Out-Null`，再 `git diff origin/main --output=scratch/changes.diff`。
- 本地抽检：运行 `cargo mutants -p cairn-core -p cairn-ntfs --in-diff scratch/changes.diff`，抽检改动行的断言强度。
- 完整扫描：经 GitHub Actions 手动工作流 `mutants.yml`（`workflow_dispatch`）触发，报告以 `mutants-report` 上传并保留 7 天。

### 1.4 CI 路径分流

`changes` 由 `.github/workflows/ci.yml` 输出 `run_engine`、`run_desktop_tests` 与 `run_package`；PR 标题校验由独立轻量工作流 `.github/workflows/pr-title.yml` 负责。

| 变更路径 | 执行内容 |
| --- | --- |
| `push` 到 `main` / `merge_group` | 无条件执行全量门禁、完整 ThinLTO 发布构建与 WiX 打包。 |
| 纯后端引擎 | 引擎测试、基准校验与 `Release / Engine` 构建。 |
| 仅工具链 `xtask`（非打包、版本、构建入口或基准文件） | Repository Gates 与 `Test / Service & Tooling`；不触发引擎、基准或打包构建。 |
| `cairn-core`、`cairn-protocol`、`cairn-client` 等共享 crate | 并行追加桌面与安装库测试，不触发桌面发布构建与 WiX 打包。 |
| 桌面、安装器、打包脚本、根配置、工作流或未分类路径 | 全量执行。 |

`Benchmark / Query` 始终使用真实 ThinLTO；PR 的 release 二进制构建使用 `lto=off`，保持 `opt-level=3` 与完整测试、基准、打包验证。四个受保护汇总检查与 PR 标题检查均独立 fail-closed。

### 1.5 中文输入法（IME）验收清单

对微软拼音、搜狗拼音与微信输入法分别执行：

1. 连续输入长拼音并选词上屏，验证无多余字符、重复字符与丢字。
2. 组合期间使用 Backspace、方向键与数字键选词，缓冲区与高亮保持稳定。
3. 候选窗紧随光标右下；主窗口位于屏幕底部边缘时安全上翻或避让，不遮挡输入行。
4. 搜索框内反复切换中英文模式（Shift 与 CapsLock），不产生乱码。
5. 已有中文前缀（如 `content:架构 `）时继续输入拼音，光标与选区坐标稳定。
6. 在 1.0×、1.25×、1.5×、1.75× 与多显示器缩放比例下重复第 1–5 项，位置坐标精确。

### 1.6 关键技术验收清单

| 验收项 | 通过标准 |
| --- | --- |
| GPUI Kit Input + 三款输入法 | 完整通过 §1.5 清单第 1–6 项。 |
| 虚拟 DataTable 渲染 100 万行 | 连续高速滚动 **≥ 60 FPS**，内存平稳无泄漏。 |
| CJK 字体回退、高 DPI、多显示器 | 中文无方块字；跨缩放拖动时排版与光标无错位。 |
| MFT 流式分块解析吞吐量 | 满足 IDX-02 与 NFR-01；NVMe 首次全量扫描 **≤ 15 秒**。 |
| 管道访问控制 | 标准交互用户可连接；远程与未授权连接被阻断。 |
| Tantivy + CJK bigram 索引 | 中英混排召回满足 CNT-03，索引体积在预算内。 |
| 托盘、单实例与事件循环 | 全局热键 `Ctrl+Alt+Space` 协同稳定；多实例正确唤醒；无死锁。 |
| Windows 10 (1809+) / 11 | 两个系统版本下服务与桌面端均能启动并执行功能。 |

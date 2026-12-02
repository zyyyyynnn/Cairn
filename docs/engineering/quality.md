# 质量门禁与测试

> 测试通过标准以实际命令输出为准。

## 1. 自动化测试与质量门禁体系

### 1.1 分层测试策略

| 测试层级 | 工具与方式 | 验证目标与覆盖内容 |
|:---|:---|:---|
| **单元测试** | `cargo test` | 覆盖语法解析 AST、运算符优先级、通配符、过滤条件、日期与大小计算及各模块协调 Seam |
| **属性与差分测试** | `proptest` / `tests/integration` | 查询解析无 panic、通配/正则 DFA/NFA 一致性、`NamePool` 插入取回与 UTF-8 折叠不变量 |
| **NTFS / 索引一致性测试** | `cairn-service` `sync_engine::tests` | 内存 `VolumeIndex` 上的 MFT/USN、硬链接重命名保留、万次随机操作增量与全量重建零差异（SM-5）及单卷自愈 |
| **安全与权限测试** | `cairn-service` `security::tests` | 校验默认与管理员 SDDL（SY/BA/IU 授权、NU/WD 拒绝）、内核安全描述符构造与目录/配置 DACL 收紧 |
| **UI 与无障碍测试** | `CairnApp` / 无头结构化契约 + 真实窗口验收 | 快捷键注册表、AccessKit 角色、导航焦点、布局与视觉渲染需经过实机窗口核验 |
| **输入法专项测试** | 手工与集成核验清单 | 微软拼音、搜狗拼音、微信输入法三款主流 IME 组合无丢字、不重字、候选窗不遮挡 |
| **端到端性能与全账本基准** | `xtask bench-query --check` | 固定 10 万条多级目录合成语料下统计 `VolumeIndex::memory_footprint()` 完整堆账本（空闲态与单列懒排序态 `<= 125 B/record`）并校验查询 P95 回归上限 250ms；不带 `--check` 时对给定语料运行同一账本并校验空闲态内存上限（语料缺失时回退到同一合成夹具）。SM-1 的 400 万条 P95 目标由发布前 release 实测。本基准不包含 Everything 对照 |

属性测试用例数由 proptest 原生 `PROPTEST_CASES` 分层控制：PR 与日常本地运行使用默认配额（256），发布前深扫在本地显式提高（如 `PROPTEST_CASES=1024`）。

### 1.2 静态检查与回归门禁
代码变更合入与构建交付必须无条件通过：
1. `cargo fmt --all --check`（遵循根目录 `rustfmt.toml`）
2. `cargo clippy --workspace --all-targets -- -D warnings`（继承根目录 `[workspace.lints]`，含 `unsafe_op_in_unsafe_fn = "deny"`、`elided_lifetimes_in_paths = "warn"`、全部 10 项 clippy `deny` 规则 `allow_attributes`/`allow_attributes_without_reason`/`undocumented_unsafe_blocks`/`missing_safety_doc`/`await_holding_lock`/`too_many_arguments`/`large_enum_variant`/`dbg_macro`/`todo`/`unimplemented`、4 项 clippy `warn` 规则 `uninlined_format_args`/`redundant_closure_for_method_calls`/`unnested_or_patterns`/`manual_let_else` 与 `rustdoc` 断链检查，零警告；`clippy.toml` 以 `disallowed-methods` 拦截 12 个原始 GPUI 颜色构造器，主题色统一走 `cairn_ui::theme` 语义令牌）
3. `cargo doc --workspace --no-deps`（`RUSTDOCFLAGS=-D warnings` 零警告）
4. `cargo run -p xtask -- check`（按 `check-i18n`、`check-size`、`check-tests`、`check-comments`、`check-docs`、`check-hygiene`、版本治理的顺序执行，覆盖排除 `#[cfg(test)]` 后的本地化键值及 `{ $var }` 插值变量对齐、核心文档集与根相对/工作区相对链接、2000 行总上限与 1000 行纯生产上限（13 个历史超标文件双向棘轮）、测试区静默跳过/裸 `assert!(...is_err())`/非虚拟时钟 `sleep`/无 `else` 兜底条件断言/原始 GPUI 颜色字面量（存量双向棘轮）、全仓 `.rs` 注释例外与许可证头存在性、`[workspace.lints]` 继承、15 处纯安全入口 `#![forbid(unsafe_code)]`、`cairn-service`/`cairn-content` 的 manifest 与 `Cargo.lock` 传递依赖隔离、9 项 `deny` lint 反抑制、按模块限定名登记的 `#[ignore]` 测试台账及全仓非调研文档/文案与文案符号规范）
5. `cargo deny check`（许可证、安全漏洞与 yanked 检查；仓库已提供 `deny.toml`）
6. `cargo run --release -p xtask -- bench-query --check`（release 编译后直接运行同机 `CairnXtask.exe bench-query --check`，执行全账本内存与查询延迟回归门禁）
7. 版本治理：`cargo run -p xtask -- check` 校验当前产品版本字面量只允许出现在 `Cargo.toml`、`Cargo.lock` 与 `CHANGELOG.md`（若存在）；外部依赖版本仅在依赖名与版本相邻时豁免；成员 manifest 必须使用 `version.workspace = true`；`check` 与 `package` 同时校验数字三段式、前导零与 MSI 字段上限；`check` 同时校验 `release.md` §6.1 登记的来源路径存在。

变异测试不阻塞合入：本地先 `New-Item -ItemType Directory -Force scratch | Out-Null`，再 `git diff origin/main --output=scratch/changes.diff`，随后运行 `cargo mutants -p cairn-core -p cairn-ntfs --in-diff scratch/changes.diff` 抽检改动行的断言强度；完整扫描经 GitHub Actions 手动工作流 `mutants.yml`（`workflow_dispatch`）触发，报告以 `mutants-report` 上传并保留 7 天。

CI 路径分流（`.github/workflows/ci.yml`）：`changes` 输出 `run_engine`、`run_desktop_tests` 与 `run_package`，PR 标题校验由独立轻量工作流 `.github/workflows/pr-title.yml` 负责。`push` 到 `main` 与 `merge_group` 无条件执行全量门禁、完整 ThinLTO 发布构建与 WiX 打包；`Benchmark / Query` 始终使用真实 ThinLTO；PR 的 release 二进制构建使用 `lto=off`（保持 `opt-level=3` 与完整测试/基准/打包验证）。仅触及纯后端引擎或非打包 `xtask` 时仅运行引擎测试、基准校验与 `Release / Engine` 构建；触及 `cairn-core`、`cairn-protocol`、`cairn-client` 等共享 crate 时并行追加桌面与安装库测试而不触发桌面发布构建与 WiX 打包；触及桌面、安装器、打包脚本、根配置、工作流或未分类路径时执行全量。四大受保护汇总检查在任意路径下均独立 fail-closed。

Rust 注释只允许许可证头（每个 `.rs` 必须存在）、crate/module 文档、仅从库目标公开模块链或 `pub use` 重导出可达的 `pub` 项 rustdoc、Clap/unsafe 工具消费文档、邻接 `unsafe {` 块的 `SAFETY:` 注释与经验证的决策链接；bin-only crate、`pub(crate)` 模块与 `#[cfg(test)]` 项的 rustdoc 不属于公开契约。注释中的 `TODO`/`FIXME`/`XXX`/`HACK`、编号步骤（`N.`、`N)`）、`Issue #`/`PR #` 编号及 `Seam`/`Phase`/`Round`/`Step` 阶段标记（含 `Seam-6` 等变体）一律拒绝，其余全仓 `.rs` 注释由 `check-comments` 拒绝。

`deny.toml` 只针对 `x86_64-pc-windows-msvc`；许可证白名单与 GPUI 栈的 unmaintained 例外均有理由记录。漏洞与 yanked 不设全局忽略，新增 ignore 必须附上游依据。

### 1.3 中文输入法（IME）验收清单
对微软拼音、搜狗拼音、微信输入法分别执行以下 6 项标准用例：
1. 连续输入长拼音字符串并选词上屏，验证无多余字符、无重复字符、无丢字。
2. 在拼音组合期间使用 Backspace 退格、方向键移动游标、数字键选词，缓冲区状态与高亮保持稳定。
3. 检查输入法候选窗始终紧随光标右下方，当主窗口位于屏幕底部边缘时，候选窗安全上翻或避让，不遮挡输入行。
4. 在搜索框内反复切换中英文模式（Shift 键与 CapsLock 键），行为自然不产生乱码。
5. 在输入框已有中文前缀（如 `content:架构 `）后继续输入拼音，验证光标与选区坐标计算准确稳定。
6. 在 1.0×、1.25×、1.5×、1.75× 等多显示器缩放比例下重复 1~5 项验证，位置坐标保持精确。

### 1.4 关键技术验收清单

| 验收项目 | 验收通过标准 |
|:---|:---|
| GPUI Kit Input + 三款主流输入法 | 完整通过 §1.3 专项清单 1~6 项 |
| 虚拟 DataTable 渲染 100 万行 | 连续高速滚动稳定 >= 60 FPS，内存平稳无泄漏 |
| CJK 字体回退、高 DPI、多显示器 | 中文字符无豆腐块方块字，跨缩放比拖动排版与光标无位移错位 |
| MFT 流式分块解析吞吐量 | 满足 IDX-02 与 NFR-01，NVMe 首次全量扫描 <= 15 秒 |
| 管道访问控制与安全性 | 标准交互用户可正常连接；远程与未授权连接被严格阻断 |
| Tantivy + CJK bigram 索引 | 中英混排召回完全满足 CNT-03，索引体积控制在预期预算内 |
| 托盘、单实例与事件循环协同（全局热键 `Ctrl+Alt+Space`） | 三者协同稳定运行，多实例启动正确唤醒前台窗口，无死锁 |
| Windows 10 (1809+) 与 Windows 11 兼容性 | 两个系统版本下后台服务与桌面端均能顺畅启动并执行各项功能 |

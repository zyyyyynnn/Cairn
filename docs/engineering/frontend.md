# 前端与 GPUI 规范

本文记录 Cairn 在 `gpui-kit 0.12.0` 及配套组件上验证的工程约束。涉及框架内部实现的条目在依赖升级后必须重新复验。

## 布局与尺寸

| 约束 | 规则 |
| --- | --- |
| BorderBox | taffy 默认按 border-box 计算；固定高度已包含边框，不要把 1px 细线再加进总高度。 |
| rem 单一来源 | `rems()` 依赖 `window.rem_size()`；壳层按 `BASE_FONT_PX = 14px` 与 `zoom` 计算，不引入 16px rem 基准。虚拟化高度与布局常量使用同一换算。 |
| 窗口最小尺寸 | `window_min_size` 只在创建时读取，没有运行时 setter；需要动态限制时由应用层 resize，或按启动时最坏情况预算。 |
| 滚动条挂载 | `.overflow_x_scroll()` 不会自动绘制滚动条；taffy 的 `scrollbar_width` 默认为 0。需要 `ScrollbarMode::Always` 并挂载 `Scrollbar`。显式滚动条统一通过 `overlay_scrollbar` 构造，轨道透明且不绘制灰底或分隔线。 |
| 键盘滚动 | GPUI 没有内置键盘滚动；应用层监听按键，调用 `ScrollHandle::set_offset`，并用 `max_offset()` 限制边界。 |
| 列宽共享 | 表头与数据行读取同一套 flex 比例，否则拖拽列宽后表头与单元格错位。 |
| CJK 排版 | GPUI 没有避头尾与 CJK 分词；不可换行文本必须显式分配宽度预算，不能假设标点会自动处理。 |

## 状态、焦点与输入

| 约束 | 规则 |
| --- | --- |
| 实体回读 | `read(cx)` 不要在 `&mut self` 中递归回读同一实体，否则可能触发不可展开的 panic；所需字段由调用方传入。 |
| 按键监听 | `on_key_down` 挂在持有焦点的节点上；GPUI 只把按键派发给焦点节点及其祖先。 |
| 输入模态 | 维护 `keyboard_navigation`；鼠标点击时清除键盘焦点环，只保留中性底色，避免行选择导致整表出现冗余外框。 |
| 行身份 | 可键盘导航的行使用稳定 `FocusHandle` + `use_keyed_state` + 稳定 `ElementId`；包装层 `track_focus`，并拦截 Enter 的 `OpenSelected` 冒泡。 |
| 文本光标 | 搜索框光标用 `div().absolute().left_0()` 脱离 flex 流，占位符不因光标占位发生位移。 |
| 等宽数字 | `FontFeatures` 是 `Arc<Vec<(String, u32)>>` 的公开元组，没有 `tabular()` 辅助；用 `("tnum", 1)` 显式构造。 |

## 交互与渲染

| 约束 | 规则 |
| --- | --- |
| Hover | 在交互包装层的普通子节点上添加 `.hover()` 可能不触发；hover 样式放在拥有 hitbox 的交互节点上。 |
| 鼠标监听 | `Window::on_mouse_event` 只接收当前绘制帧注册的监听器；拖拽监听在 `canvas` 绘制回调中注册。 |
| Dialog 打开时机 | `window.open_dialog(...)` 必须由后续用户动作触发，不能在窗口创建闭包中打开。 |
| Button Hover | 在主题与全局交互样式中统一配置 hover，不在 `Button` 上重复声明，否则会 panic。 |
| 加载态按钮 | 无图标 `Button::loading(true)` 会动态插入默认 `IconName::Loader` spinner 并导致宽度跳动；加载态按钮必须配置固定 `.icon(...)` 与 `.loading_icon(IconName::LoaderCircle)`。 |

## 窗口与平台

| 约束 | 规则 |
| --- | --- |
| 单实例唤醒 | 首个实例创建消息专用窗口并注册私有消息；第二实例投递显示请求后退出，旧实例经托盘 `Show` 命令按窗口生命周期处理，`Hidden` 恢复并探测、`Visible` 置前、`Exiting` 忽略。运行实例通过构造时从 GPUI `Window` 捕获的精确 HWND 执行 `ShowWindow`、`BringWindowToTop` 与 `SetForegroundWindow`，不按标题或 PID 枚举窗口；托盘唤醒走同一 `WindowActivation` 路径。 |
| 窗口生命周期 | `WindowLifecycle::{Visible, Hidden, Exiting}` 收敛关闭、托盘与退出。关闭按钮、`Esc` 与托盘切换隐藏窗口时，中止查询、释放结果行、片段、日志与 Tooltip 状态、暂停状态轮询并断开 `ServiceSession`；恢复时索引查询重新探测，回收站等本地列表从保留清单重建行。开机自启命令带 `--autostart`，窗口以 `show: false` 创建并立即释放后台状态；单实例显示请求经托盘命令回到 `Visible`。退出先停止后台服务，成功后才调用 `cx.quit()`，失败恢复可见并提示。 |
| 主题切换 | 在同一个 `Theme::update` 中同时修改 mode 与修复颜色可能被丢弃；先切 mode，再在下一步修复颜色。 |
| UI 验收 | 组件渲染、焦点、键盘与布局回归使用 `HeadlessAppContext`，不创建可见 OS 窗口。`shell/accessibility.rs` 的控件注册表保证键、角色与文案自洽；平台相关的窗口截图、输入法与 AccessKit 角色报告仍在真实窗口中验收。 |
| Sidebar 无障碍 | `Sidebar<E>` 不提供独立 a11y 树，不要把根节点当作导航 landmark；需要可访问交互时，由应用层建立显式 role / name / focus 结构。 |
| 布局方向 | `gpui_kit::init(cx)` 会按系统语言初始化 `LayoutDirection`；仅提供 `zh-CN` / `en-US` 的应用须随后调用 `cairn_ui::locale::init_layout_direction(cx)` 固定 `LayoutDirection::Ltr`。 |
| 滚动条外观 | `Theme::sync_scrollbar_appearance` 将 Windows 自动隐藏设置映射为 `ScrollbarMode::Hover`（开启自动隐藏）或 `ScrollbarMode::Always`（关闭）。 |
| 显式状态机 | 搜索匹配使用 `QueryMatchMode::{Plain(TextModifiers), Regex}`；导航历史使用 `NavHistory`；工作区位置与结果表面使用 `ActiveLocation::{Index, RecycleBin}`、`LocationProfile` 与 `SurfaceLocation::{Index, LocalListing(LocalListingStage)}`，约束命令、排序回退与列显隐。 |
| 异步代次 | `ServiceDomain::probe_generation`、`SubsystemState::generation`（配合 `begin_load` / `finish_load_if_current` / `supersede_load` / `begin_action`）与 `DeleteRefreshContext` 隔离并发异步回调，防止过期任务覆盖当前状态；`schedule_delayed_refresh` 仅在服务已连接时调度。 |
| 运行时端口 | `AppRuntimePorts` 注入设置持久化、全局热键与更新状态读取。更新只接受 `https://` 且命中 GitHub 主机白名单的重定向/下载链路，限制下载体量，并通过唯一临时文件 `sync_all()` + `MoveFileExW` 原子落盘；配置持久化同样使用 `create_new(true)` + `sync_all()` + `MoveFileExW`。定位文件经 Shell COM `SHParseDisplayName` + `SHOpenFolderAndSelectItems` 执行；托盘命令通过类型化 `TrayCommand` 的 `tokio::sync::mpsc` channel 投递到 GPUI 主线程，退出由主线程在后台服务停止成功后调用 `cx.quit()`；窗口激活使用绑定当前 GPUI `Window` 的 `WindowActivation` adapter。 |

## 壳层布局与动效

| 约束 | 规则 |
| --- | --- |
| 布局阶梯 | `app::layout::STEP` 是 4px 的 rem 换算；只有 `CONTROL_HEIGHT`（32px）与 `ROW_HEIGHT`（28px）是独立数值，其余带高与间距都是二者的倍数。100% 缩放时得到整数像素；新增带高应引入命名关系，而不是新字面量。 |
| 标题栏几何 | 标题栏左侧保持 `SIDEBAR_WIDTH`；折叠侧栏只隐藏下方的树，不移动菜单栏与导航控件。 |
| 对齐脊线 | `CONTENT_INSET`（12px）是查询带、表头、行图标与状态摘要的共享左缘；`TIGHT_LEAD`（4px）是外层收紧量，由内部控件的 8px 内边距补足到 12px。搜索带与标题栏使用相同 chrome 底色。 |
| 光学修正 | 侧栏标签按字体墨迹中心校正；图标进入 1rem 盒时使用 1.75 单位描边的侧栏变体，保持 0.875rem 时的笔画重量；状态句的 24px 图标动作按墨迹中心落座（`STATE_ACTION_OPTICAL_OFFSET`）。 |
| 圆角遮罩 | GPUI 按矩形裁剪子节点，面板内的表头与行表面会覆盖圆角；`rounded_panel_corners` 只在四角弧线与矩形之间补绘背景，不参与布局与命中测试。缩放遮罩绘制在内容之上、四角月牙之下。 |
| 列宽拖拽 | 表头列宽是 flex-grow 比例；指针位移须换算回配置空间（`delta_px * widths.total() / table_width`），否则边界偏离光标。 |
| 顶栏菜单 | 触发器在 mouse-down 切换并阻止冒泡，避免 `PopupMenu` 的“外部点击关闭”与 click 重开叠加。菜单用 `deferred` + `anchored` 锚定在触发器左下，不用 `Popover`，因为其模态表面会截走 Up / Down / Enter。 |
| 结果表焦点环 | 用 `contains_focused` 判断表格是否持有焦点（Tab 会进入内部重试按钮），且仅在键盘模态下绘制。 |
| 窗口缩放遮罩 | 拖动窗口时内容区覆盖实心遮罩，几何静止 `RESIZE_QUIET` 后按 `MASK_DISSOLVE` 淡出。GPUI 在内部模态循环中消费 `WM_EXITSIZEMOVE` 且不重新派发，因此只能在窗口 bounds 观察回调中用计时器判定结束（`WindowResizeTracker`：代数守卫加轮询上限）。观察挂在 `render` 之外；`render` 不修改状态也不启动任务。 |
| 启动顺序 | `gpui_kit::init` → `init_layout_direction` → 字体与文本渲染 → `init_keymap` → 应用主题 → `gpui_kit::open_window`。keymap 必须先于任何窗口或菜单读取；`open_window` 让 `Root` 拥有窗口第一层；持久化外观在首帧前安装。 |
| 窗口选项 | 以 `TitleBar::window_options()` 为基线；标题交给平台（任务栏与 Alt+Tab 读取），`hide_title` 只影响自绘标题栏。默认与最小尺寸同为 1280x800 逻辑像素并居中摆放。 |
| 对话框页脚 | 左取消、右确认；浅色中性按钮按填充亮度判断后向内收缩 1 个设备像素，色度按钮保留整块填充，两种尺寸视觉等大。 |

## 交互补充约束

| 约束 | 规则 |
| --- | --- |
| 焦点恢复 | 渲染区域消失导致焦点丢失时，`on_focus_lost` 先回到窗口给出的最近恢复目标；目标不在查询框内时回到查询框，保证键盘命令可达。 |
| 重命名草稿 | 编辑器失焦不丢弃草稿，点击编辑器内部不清空输入，只有 Escape 取消；写入进行中由草稿独占，第二次 Enter 不重复提交。 |
| 结果表入口 | `ResultSetChange` 集中决定行与滚动去留：Replace 立即清行并回顶部；Refresh 在索引追赶期间保留行；Background 与 Probe 保持行和滚动且不淡入；InPlace 保留行但新顺序从顶部开始。只有真正的内容到达才播放入口淡入，Reduce Motion 下直接落位。 |
| 快捷键播报 | 控件注册表（`CONTROL_SHORTCUTS`）是对外通告快捷键的唯一来源；多个键合并为一个字符串（AccessKit 的 `keyboard_shortcut` 只承载单值）。组件菜单内的快捷键由 keymap 提示，不在调用点重复注册。 |

## 相关代码

- `crates/cairn-app/src/app/mod.rs`、`crates/cairn-app/src/app/window_lifecycle.rs`、`crates/cairn-app/src/startup.rs`：布局阶梯、窗口尺寸、窗口生命周期与 `AppRuntimePorts`。
- `crates/cairn-app/src/shell/theme.rs`：字号、主题与等宽数字。
- `crates/cairn-app/src/shell/location.rs`、`crates/cairn-app/src/shell/nav_history.rs`：`ActiveLocation` / `LocationProfile` 与 `NavHistory`。
- `crates/cairn-app/src/search/modifiers.rs`、`crates/cairn-app/src/search/bar_view.rs`：`QueryMatchMode`、搜索框与光标。
- `crates/cairn-app/src/table/columns.rs`、`crates/cairn-app/src/table/surface.rs`：列定义、排序回退与 `SurfaceLocation`。
- `crates/cairn-app/src/shell/menu_popup.rs`、`crates/cairn-app/src/shell/selection_actions.rs`：顶栏弹层与选区动作。
- `crates/cairn-app/src/service/mod.rs`、`crates/cairn-app/src/shell/update.rs`、`crates/cairn-app/src/shell/tray.rs`、`crates/cairn-app/src/shell/single_instance.rs`：代次守卫、原子更新与单实例/托盘退出。
- `crates/cairn-app/src/shell/accessibility.rs`：可观察控件注册。

## 搜索输入与 IME

### 编辑快捷键

| 操作 | 快捷键 |
| --- | --- |
| 撤销 | `Ctrl+Z` |
| 重做 | `Ctrl+Y` / `Ctrl+Shift+Z` |
| 剪切 | `Ctrl+X` / `Shift+Delete` |
| 复制：有查询选区时复制查询文本，否则复制选中项完整路径 | `Ctrl+C` / `Ctrl+Insert` |
| 粘贴 | `Ctrl+V` / `Shift+Insert` |
| 全选：结果区已加载行 / 搜索框文本 | `Ctrl+A` |
| 清空搜索 | `Escape` |
| 按词删除 | `Ctrl+Backspace` / `Ctrl+Delete` |
| 按词移动光标 | `Ctrl+Left` / `Ctrl+Right` |

“编辑”菜单同步暴露撤销、重做、剪切、复制、粘贴、全选与清空，中英文文案一致。结果区全选只覆盖已加载行，上限 1,000 项；一次“打开所在文件夹”最多打开 8 个目录，超出时拒绝并提示缩小选择范围。

### Undo / Redo 语义

- `SearchInputState` 最多保存 **64** 个 `InputSnapshot`，每个快照包含 `text` 与 `selection`。
- 连续单字符输入在 **500ms** 内合并为一个快照。
- 粘贴、剪切、清空、整段删除与词级删除立即压栈。
- 新编辑清空 redo 分支；撤销/重做同时恢复选区。
- 粘贴文本先把 CRLF / LF 规整为空格，避免多行内容打断单行查询框。

### 焦点、光标与 IME

- **焦点环**：仅在 `keyboard_navigation` 为真（Tab / 方向键）时显示；鼠标激活时，侧边栏与表格以中性底色表达选中态。
- **分层渲染**：
  - 选区高亮：按文本布局 `layout.x_for_index` 绘制背景矩形。
  - IME 组合线：跟踪 `marked_range`，下划线贴底。
  - 文本主体：单行不折行文本流。
  - 悬浮 Caret：仅在聚焦且无选区时绝对定位，脱离 flex 流，避免影响排版宽度。
- **鼠标选择**：
  - 单击按指针 X 对齐字符边界；Shift+单击基于锚点扩展。
  - 双击按 `select_word_at` 切分词元（CJK 字符、英数单词、连续标点与连续空白各为单元）；三击全选。
  - 划选期间在窗口顶层挂载全屏透明 canvas，捕获全局移动与释放，滑出输入框仍可平滑选择。
- **光标导航性能**：方向键及 Shift / Ctrl 组合移动只重绘光标与选区（`cx.notify()`）；后台查询仅在文本内容变化时触发。
- **输入法映射**：组合文本通过 `marked_range` 跟踪，维护替换区间、候选窗屏幕定位与 UTF-16 / UTF-8 选区映射。
- **按键派发**：搜索框的 `on_key_down` 挂在持有 `track_focus` 的节点上。
- **自绘查询框**：查询框不使用 `Input` 组件，由 `impl EntityInputHandler for CairnApp` 驱动平台 IME（SPEC SM-3）。两个输入所有者会拆分映射或丢候选文本；主题表面、rem 几何、焦点样式与搜索图标仍取自组件 tokens。

### 验证位置

- `crates/cairn-app/src/search/input.rs`：快照栈、词边界、IME 范围替换及单测。
- `crates/cairn-app/src/shell/query_edit.rs`：撤销/重做/剪切/粘贴动作与焦点恢复。
- `crates/cairn-app/src/shell/commands.rs`：全局键位与必选绑定。
- `crates/cairn-app/src/main.rs`：单实例唤醒与托盘。
- `crates/cairn-app/src/shell/sidebar_view.rs`：焦点模态与键盘导航。

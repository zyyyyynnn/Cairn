# 查询语法规范

> 需求 ID 见 [SPEC.md](../SPEC.md)。

## 1. 查询语法

### 1.1 搜索项与运算符优先级

搜索项结构：`[!][修饰符:...[修饰符:]][函数:]<文本>`。

- **与（AND）**：空格分隔。`foo bar` 同时包含 `foo` 与 `bar`。
- **或（OR）**：竖线 `|` 分隔。`foo|bar`。
- **非（NOT）**：前置 `!`。`!foo`。
- **分组**：尖括号 `<...>`。`!<foo bar>`。
- **字面量**：双引号 `"..."`；引号内空格、竖线与感叹号均按纯文本匹配。
- **优先级**：默认或（`|`）先于与（空格）求值，`apple banana|orange` 等价于 `apple <banana|orange>`。

### 1.2 通配符与路径

- `*` 匹配除反斜杠 `\` 外的零个或多个字符。
- `**` 匹配包含反斜杠的跨层级路径。
- `?` 匹配除反斜杠外的单个字符。
- **通配符全词**：搜索项含通配符时自动匹配完整文件名；子串模糊匹配需显式写作 `*foo*`。
- **路径自适应**：搜索项含 `\` 时切换为完整路径匹配；以 `\` 结尾限定文件夹；支持 `c:`、`c:|d:`、`!e:` 盘符限定。

### 1.3 修饰符支持矩阵

| 修饰符 | 别名 | 行为 | 优先级 |
| --- | --- | --- | --- |
| `case:` / `no-case:` | | 开启 / 关闭大小写敏感。 | P0 |
| `whole-words:` / `no-whole-words:` | `ww:` | 仅匹配独立单词（按非字母数字边界切分）。 | P0 |
| `whole:` | `wfn:`, `entire:` | 强制匹配完整文件名。 | P0 |
| `path:` / `no-path:` | `\:` | 开启 / 关闭完整绝对路径匹配。 | P0 |
| `regex:` | | 将搜索项作为正则表达式求值。 | P0 |
| `file:` / `folder:` | | 仅匹配文件 / 仅匹配目录。 | P0 |
| `prefix:` / `suffix:` | | 匹配单词前缀 / 后缀（按单词边界断词）。 | P1 |
| `start-with:` / `end-with:` | `^:`, `$:` | 匹配文件名最开头 / 最末尾。 | P1 |
| `diacritics:` / `no-diacritics:` | `diac:` | 区分 / 忽略音标变音符号。 | P1 |
| `ignore-punctuation:` | `nopunc:` | 检索时忽略所有标点。 | P1 |
| `ignore-whitespace:` | `nows:` | 检索时忽略所有空白。 | P1 |
| `pinyin:` | `py:` | 拼音与首字母缩写匹配。 | P1 |

P1 条目按目标层级规划。`pinyin:`、`nopunc:`、`nows:` 与 `diacritics:` 已实现，并在“搜索”菜单提供图形开关；实现状态以 [SPEC §3.10](../SPEC.md) 为准。

### 1.4 过滤函数与日期区间

| 函数 | 示例 | 行为 |
| --- | --- | --- |
| `ext:` | `ext:rs;toml;md` | 分号分隔多个扩展名；忽略前导点与通配符，如 `ext:*.tar.gz`。 |
| `size:` | `size:>10mb`、`size:1kb..500mb` | 文件逻辑大小过滤（1KB = 1024 Bytes，支持 B / KB / MB / GB / TB）。 |
| `date-modified:` | `dm:today`、`dm:2026-01-01..2026-10-15` | 修改日期；支持相对时长（`2days`、`3weeks`、`4hours`）、`YYMMDD`、月份/星期名与 `mtd` / `ytd` / `qtd`。 |
| `date-created:` | `dc:>2026`、`dc:yesterday` | 创建日期，格式与 `dm:` 一致。 |
| `parent:` | `parent:C:\Windows` | 仅匹配指定绝对路径的直接子项，忽略末尾反斜杠。 |
| `content:` | `content:架构`、`content:"error code"` | 触发 Tantivy 全文检索；支持复合分组 `content:<abc 123>`。单条查询至多 16 个内容检索项（含重复与否定），超限在管道边界以 416 拒绝。 |
| `len:` | `len:>20`、`len:4..16` | 按文件名字符长度过滤。 |
| `attrib:` | `attrib:HS`、`attrib:!D` | 按 DOS 属性位过滤（`R/H/S/D/A/P/C/L`，支持前导 `!` 取反）。 |
| `depth:` | `depth:<=3`、`depth:2..4` | 按绝对路径层级过滤。 |
| `child:` / `childcount:` / `childfilecount:` / `childfoldercount:` / `empty:` | `child:Cargo.toml`、`empty:` | 按目录子项名、直接子项数或空目录过滤。 |
| `dupe:` / `namedupe:` / `sizedupe:` / `namepartdupe:` / `unique:` | `dupe:name;size`、`unique:` | 按名称、大小、主干或组合检测重复或唯一项。 |
| `length:` / `author:` / `tags:` / `dimensions:` / `width:` / `height:` / `framerate:` | `author:张三`、`dim:1920x1080` | 扩展属性侧表检索；需先启用属性索引，未启用时明确降级。 |
| `sort:` | `sort:size-descending;name-ascending` | 声明单键或多键排序（别名含 `date-modified` / `date-created` / `ext` / `dimensions` / `framerate`）。 |

### 1.5 快速过滤器宏

- 内置宏：`audio:`、`doc:`、`exe:`、`image:`、`video:`、`zip:`，扩展名映射与侧栏文件类型分类一致。
- 宏可用 `|` 组合，例如 `audio:|video:`。
- `service.toml` 的 `[quick_filter_extensions]` 按宏名替换内置列表。键限六个内置宏名，值为分号分隔的小写字母数字扩展名（最多 64 段，每段至多 24 字符）。
- 未覆盖的宏保持内置映射；未知宏名不会因此成为可用宏。

### 1.6 正则与 ReDoS 防护

- 使用 Rust 官方 `regex` 库，匹配时间为 $O(M \times N)$，无回溯型 ReDoS 风险。
- 正则编译结果进入内存缓存，快速轮询或百万行滚动时复用已编译的有限状态机。

### 1.7 与 PCRE / Everything 的差异

- **正则**：使用 Rust `regex` 引擎保证线性时间；不支持环视断言与反向引用。
- **QRY-10 已实现（输入与边界）**：`pinyin:` / `py:`（全拼/首字母）、`diacritics:` / `no-diacritics:`、`ignore-punctuation:` / `nopunc:`、`ignore-whitespace:` / `nows:`、`len:`、`attrib:` 与 `depth:`。
- **QRY-10 已实现（结构与排序）**：`child:` 系列、`dupe:` 系列、`unique:` 与 `sort:` 多键排序。
- **QRY-10 已实现（属性函数）**：`IDX-12` 的 `length:` / `author:` / `tags:` / `dimensions:` / `width:` / `height:` / `framerate:`。
- **限制**：单条查询最多 8 个不同 `child:` 模式与 8 个排序键；超出 `child:` 上限以 416 拒绝，排序键超出部分由服务端截断。
- **未实现**：字符实体转义（如 `&sp:`）、正则捕获列与自定义宏。

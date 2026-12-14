# 查询语法规范

> 需求 ID 见 [SPEC.md](../SPEC.md)。

## 1. 搜索项与优先级

结构：`[!][修饰符:...][函数:]<文本>`。

- **与（AND）**：空格分隔（`foo bar`）。
- **或（OR）**：`|` 分隔（`foo|bar`）。
- **非（NOT）**：前置 `!`（`!foo`）。
- **分组与字面量**：`<...>` 分组（`!<foo bar>`）；`"..."` 内符号按纯文本匹配。
- **优先级**：`|` 高于空格，`apple banana|orange` 等价于 `apple <banana|orange>`。

## 2. 通配符与路径

- `*` 匹配不含 `\` 的任意字符，`**` 跨层级匹配，`?` 匹配单个非 `\` 字符。
- 含通配符时匹配完整文件名；子串匹配写作 `*foo*`。
- 含 `\` 自动切换完整路径匹配；尾随 `\` 限定目录；支持 `c:`、`c:|d:`、`!e:` 盘符限定。

## 3. 修饰符

| 修饰符 | 别名 | 行为 |
| --- | --- | --- |
| `case:` / `no-case:` | | 开启 / 关闭大小写敏感。 |
| `whole-words:` / `no-whole-words:` | `ww:` | 按非字母数字边界匹配整词。 |
| `whole:` | `wfn:`, `entire:` | 强制匹配完整文件名。 |
| `path:` / `no-path:` | `\:` | 开启 / 关闭完整绝对路径匹配。 |
| `regex:` | | 正则表达式匹配（Rust `regex` 引擎，线性时间 $O(M \times N)$，无回溯 ReDoS）。 |
| `file:` / `folder:` | | 仅匹配文件 / 仅匹配目录。 |
| `prefix:` / `suffix:` | | 按词边界匹配前缀 / 后缀。 |
| `start-with:` / `end-with:` | `^:`, `$:` | 匹配文件名开头 / 末尾。 |
| `diacritics:` / `no-diacritics:` | `diac:`, `no-diac:` | 区分 / 忽略变音符号。 |
| `ignore-punctuation:` / `no-ignore-punctuation:` | `nopunc:`, `no-punc:`, `punc:` | 忽略 / 保留标点。 |
| `ignore-whitespace:` / `no-ignore-whitespace:` | `nows:`, `no-ws:`, `ws:` | 忽略 / 保留空白。 |
| `pinyin:` / `no-pinyin:` | `py:`, `no-py:` | 开启 / 关闭全拼与首字母匹配。 |

## 4. 过滤函数

| 函数 | 示例 | 行为 |
| --- | --- | --- |
| `ext:` | `ext:rs;toml;md` | 分号分隔扩展名，忽略前导点与通配符（如 `ext:*.tar.gz`）。 |
| `size:` | `size:>10mb`、`size:1kb..500mb` | 逻辑大小过滤（1KB = 1024 B，支持 `B/K/KB/M/MB/G/GB/T/TB`）。 |
| `date-modified:` / `date-created:` | `dm:today`、`dc:>2026`、`dm:2026-01-01..2026-10-15` | 修改/创建日期；支持相对时长（`2days`/`3weeks`/`4hours`）、`YYYY-MM-DD`、`MM/YYYY`、`YYYY-MM`、`YYYY`、`YY`、`YYMMDD`、月/星期名及 `mtd`/`ytd`/`qtd`。 |
| `parent:` | `parent:C:\Windows` | 匹配绝对路径的直接子项，忽略尾随 `\`。 |
| `content:` | `content:架构`、`content:<abc 123>` | Tantivy 全文检索；单查询最多 16 项（含重复与否定），超限回 416。 |
| `len:`（`name-len:`） | `len:>20`、`len:4..16` | 文件名字符长度过滤。 |
| `attrib:`（`attributes:`） | `attrib:HS`、`attrib:!D` | DOS 属性位过滤（`R/H/S/D/A/P/C/L`，支持 `!` 取反）。 |
| `depth:`（`parents:`） | `depth:<=3`、`depth:2..4` | 绝对路径层级过滤。 |
| `child:` / `childcount:` / `childfilecount:` / `childfoldercount:` / `empty:` | `child:Cargo.toml`、`empty:` | 按子项名、直接子项数或空目录过滤。 |
| `dupe:` / `namedupe:` / `sizedupe:` / `namepartdupe:` / `unique:` | `dupe:name;size`、`unique:` | 按名称、大小、主干或组合去重或取唯一项。 |
| `length:`（`duration:`）/ `author:`（`artist:`）/ `tags:`（`tag:`）/ `dimensions:`（`dim:`）/ `width:` / `height:` / `framerate:`（`fps:`） | `author:张三`、`dim:1920x1080` | 扩展属性侧表检索；需开启属性索引，未启用时明确降级。 |
| `sort:` | `sort:size-descending;name-ascending` | 单键或多键排序（支持 `date-modified`/`date-created`/`ext`/`dimensions`/`framerate` 等）。 |

## 5. 快速过滤器宏

- 内置宏：`audio:`、`doc:`、`exe:`、`image:`、`video:`、`zip:`（与侧栏分类一致），支持 `|` 组合。
- 可在 `service.toml` 的 `[quick_filter_extensions]` 按内置宏名覆盖（分号分隔小写字母数字扩展名，至多 64 段、每段 ≤ 24 字符）；未覆盖项保持默认，不接受未知宏名。

## 6. 限制与差异

- **正则**：不支持环视断言与反向引用。
- **上限**：单条查询最多 8 个不同 `child:` 模式（超限回 416）与 8 个排序键（超出截断）。
- **未实现**：字符实体转义（如 `&sp:`）、正则捕获列与自定义宏。

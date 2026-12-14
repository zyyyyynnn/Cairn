# 竞品研究索引

外部产品研究按单品组织；Cairn 自身规格以 [SPEC.md](../SPEC.md) 及 [product/](../product/)、[engineering/](../engineering/) 为准。

| 文档 | 内容 |
| --- | --- |
| [everything.md](everything.md) | Everything 1.5：MFT/USN、目录大小、内容索引、服务安全与平台能力 |
| [search-launchers.md](search-launchers.md) | Listary、Flow Launcher、PowerToys Run |
| [references.md](references.md) | 官方语法文档、开源检索工具、Rust 生态与 Windows IME 参考 |

## 外部产品对照

| 产品 | 类别 | 数据获取层 | 实时性 | 许可 |
| --- | --- | --- | --- | --- |
| Everything 1.5 | 实时文件搜索 | MFT + USN 常驻索引 | 实时 | 免费可商用（Server 企业需 Site License） |
| Listary | 搜索 + 启动器 | NTFS 自动索引 + 实时监控 | 近实时 | 免费个人 / Pro $19.95 |
| Flow Launcher | 启动器 | 委托 Everything / Windows Index | 取决于引擎 | MIT |
| PowerToys Run | 启动器 | Windows Search Index | 取决于系统索引 | MIT |

**核心结论**：MFT 直读 + USN 增量监控是公开可复现的桌面检索基线；外部性能口径仅作参照，Cairn 目标以自测为准。

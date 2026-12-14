# 图标与视觉资产

## 1. 母版与产物

唯一存放目录为 `assets/icons/`，由两份 1024×1024 SVG 母版维护：

- `cairn-icon.svg`：应用图标（深色圆角底板与六瓣白色花标）。
- `cairn-mark.svg`：透明底单色六瓣矢量花标。

| 派生资产 | 规格 | 用途 |
| --- | --- | --- |
| `cairn-{32,64,128,256}.png` | 固定阶梯 PNG | 应用图标与派生显示 |
| `cairn.ico` | 16 / 32 / 48 / 256 | PE 资源与安装包 |

光栅产物由 `cairn-icon.svg` 经无头浏览器 1024px 透明底导出、Pillow 降采样并按 PNG 载荷组装 ICO。

## 2. 使用位置

- **标题栏**（搜索与安装维护窗口）：`cairn-mark.svg` 矢量渲染，着色取主题前景色，与 Cormorant SemiBold 字标并列。
- **关于面板**：`cairn-icon.svg` 矢量渲染。
- **PE / 安装包**：`cairn.ico`。

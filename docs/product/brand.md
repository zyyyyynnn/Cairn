# 图标与视觉资产

## 1. 母版与尺寸

母版为两份 1024×1024 SVG：`assets/icons/cairn-icon.svg` 是应用图标（深色圆角底板与六瓣白色花标，保持灰度层次与轻微浮雕）；`assets/icons/cairn-mark.svg` 是标题栏花标（透明底六瓣花标，以 100% 档 20px 为基准矢量渲染，颜色取主题前景色）。

| 资产 | 规格 | 用途 |
| --- | --- | --- |
| `cairn-32.png` / `cairn-64.png` / `cairn-128.png` / `cairn-256.png` | 固定阶梯 PNG | 应用图标与派生显示 |
| `cairn.ico` | 16 / 32 / 48 / 256 | PE 与安装包 |
| `cairn-32.rgba` | 32px RGBA | 托盘 |

光栅产物收敛于上述阶梯，由 `cairn-icon.svg` 母版渲染生成：无头浏览器以 1024px 透明底输出，Pillow 降采样至各档，ICO 按 PNG 载荷组装。`assets/icons/` 是全项目唯一样本位置；exe 图标、安装包、标题栏与托盘统一引用该目录资产。

## 2. 使用位置

- 标题栏：`cairn-mark.svg` 以 **20px（100% 档）** 为基准矢量渲染，随缩放档位（紧凑 0.9 / 标准 1.0 / 宽松 1.1）调整，颜色取主题前景色（亮色 `#1A1A1A`、暗色 `#E4E4E4`）；与 16px Cormorant SemiBold 字标并列。
- 托盘：`cairn-32.rgba`。
- PE / 安装包：`cairn.ico`。

更新应用图标时替换 `cairn-icon.svg` 并按固定阶梯重新导出；更新标题栏花标时直接替换 `cairn-mark.svg`。

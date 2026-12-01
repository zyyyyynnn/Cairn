# 第三方补丁依赖

构建实际使用的补丁依赖以当前 tag 与同名只追加分支归档，Cargo 按 commit 固定；`patches/` 下只保留当前基线的审计 diff，不参与构建。

| 项目 | 值 |
|:---|:---|
| crate | `gpui-pre-windows` |
| 基线 | crates.io `0.3.14` |
| 基线校验和 | `8badbaa4129a88e4d2fdaa1615fc61b2a59d4ebb2ac36e5de51f75598f0dd992` |
| 上游快照 | `zed@f126950` |
| 当前 tag | `deps/gpui-pre-minpower` |
| 历史分支 | `deps/gpui-pre-minpower`（只追加） |
| 固定 commit | `922d7931bceb2341115a6f4624753436193f5224` |
| 审计 diff | [gpui-pre-minpower.patch](patches/gpui-pre-minpower.patch) |

## 构建路径

`Cargo.toml` 的 `[patch.crates-io]` 固定到上述 commit，不得改为 `tag =` 固定。`refs/tags/deps/gpui-pre-minpower` 始终指向 `refs/heads/deps/gpui-pre-minpower` 的当前 tip；分支只追加导入提交，因此旧 commit 保持可达。两者短名相同，脚本与命令使用 `refs/heads/` 或 `refs/tags/` 全名。tag 名不带版本，基线版本记录在 tag message 与本页，重建时名称不变。

## 变更

- `src/directx_devices.rs`：先请求 `DXGI_GPU_PREFERENCE_MINIMUM_POWER`，失败后回退到 `EnumAdapters` 顺序枚举；相对 0.3.14 为 37 行新增、20 行删除。
- `Cargo.lock`：库 crate 不使用，删除。
- 除上述两项外，源码与 crates.io 0.3.14 一致。

## 动机与范围

目标是避免启动路径等待冷挂起的独显完成设备创建。本机测量（Ryzen 9 7940H、Radeon 780M、RTX 4070 Laptop、Windows 11）：核显 80.9–89.5 ms，独显 826.0–3106.1 ms，见 [performance.md](performance.md) §4。

该结论来自单机样本，不能外推为所有混合显卡机器的比例；适用场景是独显处于低功耗或断电状态、核显常驻的笔记本。桌面或独显直连机器上强制核显可能引入跨适配器拷贝。

## 上游状态与取舍

Zed 在 #39263 / PR #39264（2025-10-10 合并）中主动移除了 `MINIMUM_POWER` 请求，改为默认使用扫描输出适配器。本补丁是对该决定的有意反向，取舍是优先启动速度；稳态帧延迟尚未测量，作为已知限制保留。

## 升级流程

1. 在 `refs/heads/deps/gpui-pre-minpower` 上追加一个新提交，导入新版本 crates.io 源码并校验 checksum；不重写历史。
2. 重放并刷新 `patches/gpui-pre-minpower.patch`，运行启动验收与查询验收。
3. 将 `refs/tags/deps/gpui-pre-minpower` 重建到新 tip 并推送；tag 只表示当前基线，不保留旧版本名。
4. 更新 `[patch.crates-io]` 的 `rev`、`Cargo.lock` 与本页。旧 commit 仍可通过分支历史可达。

每次 `gpui-kit` 或 `gpui-pre-windows` 升级都必须重新评估该补丁。规则集禁止其他协作者删除或移动 `deps/**` tag；owner 通过 RepositoryRole admin bypass 保留重建权限。
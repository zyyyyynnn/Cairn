# 第三方补丁依赖

构建实际使用的补丁依赖以 tag 归档，Cargo 按 commit 固定；`patches/` 下的 diff 只用于审计与升级重放，不参与构建。

| 项目 | 值 |
|:---|:---|
| crate | `gpui-pre-windows` |
| 基线 | crates.io `0.3.14` |
| 基线校验和 | `8badbaa4129a88e4d2fdaa1615fc61b2a59d4ebb2ac36e5de51f75598f0dd992` |
| 上游快照 | `zed@f126950` |
| 归档 tag | `deps/gpui-pre-windows-0.3.14` |
| 固定 commit | `922d7931bceb2341115a6f4624753436193f5224` |
| 审计 diff | [gpui-pre-windows-0.3.14-minpower.patch](patches/gpui-pre-windows-0.3.14-minpower.patch) |

## 构建路径

`Cargo.toml` 的 `[patch.crates-io]` 固定到上述 commit。tag 只承担可达性与归档身份，不得改为 `tag =` 固定，因为 tag 可以移动而 commit 不能。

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

1. 从现有 tag 建临时分支，导入新版本 crates.io 源码并校验 checksum。
2. 重放并刷新 `patches/` 下的 diff，运行启动验收与查询验收。
3. 打新 tag（`deps/gpui-pre-windows-<version>`），推送并加保护。
4. 更新 `[patch.crates-io]` 的 `rev`、`Cargo.lock` 与本页；删除临时分支。

每次 `gpui-kit` 或 `gpui-pre-windows` 升级都必须重新评估该补丁。归档 tag 的删除与移动权限应与发布 tag 一样受保护。
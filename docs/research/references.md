# 权威出处与外部基准

## 1. Everything 官方文档与公告

- [What's New in Everything 1.5](https://www.voidtools.com/support/everything/whats_new/)
- [Search Syntax](https://www.voidtools.com/support/everything/search_syntax/) / [Modifiers](https://www.voidtools.com/support/everything/search_modifiers/) / [Functions](https://www.voidtools.com/support/everything/search_functions/) / [Keyboard Shortcuts](https://www.voidtools.com/support/everything/keyboard_shortcuts/)
- [Everything Service](https://www.voidtools.com/support/everything/everything_service/)
- 论坛技术贴：[MFT 与 USN（p=53547）](https://www.voidtools.com/forum/viewtopic.php?p=53547)、[1.5 更新记录（t=9787）](https://www.voidtools.com/forum/viewtopic.php?t=9787)、[1.5 索引公告（p=35398）](https://www.voidtools.com/forum/viewtopic.php?p=35398)、[IPC3 命名管道（p=75613）](https://www.voidtools.com/forum/viewtopic.php?p=75613)

## 2. 开源文件管理与检索参考

- [files-community/Files](https://github.com/files-community/Files)（[文档](https://files.community/docs)）：WinUI 3 侧栏组织与 `IFileOperation` 回收站交互。
- [sharkdp/fd](https://github.com/sharkdp/fd) / [BurntSushi/ripgrep](https://github.com/BurntSushi/ripgrep)：Smart Case、SIMD 向量化检索与自动编码识别。
- [junegunn/fzf](https://github.com/junegunn/fzf) / [jhspetersson/fselect](https://github.com/jhspetersson/fselect) / [Canop/broot](https://github.com/Canop/broot)：即时过滤、元数据查询与键盘流转。
- [sxyazi/yazi](https://github.com/sxyazi/yazi) / [jarun/nnn](https://github.com/jarun/nnn) / [eza-community/eza](https://github.com/eza-community/eza)：异步 I/O、内存控制与列元数据呈现。

## 3. Rust 底层参考与 Windows IME 案例

- NTFS / USN 与隔离抽取：[ntfs-reader](https://crates.io/crates/ntfs-reader)、[usn-journal-rs](https://crates.io/crates/usn-journal-rs)、[UltraSearch](https://github.com/Dicklesworthstone/ultrasearch)。
- Windows IME 缺陷案例：[Zed #56327（重复上屏）](https://github.com/zed-industries/zed/issues/56327)、[Zed #56149（高 DPI 候选窗偏移）](https://github.com/zed-industries/zed/issues/56149)、[Zed #64850（候选窗遮挡输入行）](https://github.com/zed-industries/zed/issues/64850)、[Zed #64389（UTF-16/UTF-8 偏移越界）](https://github.com/zed-industries/zed/issues/64389)。

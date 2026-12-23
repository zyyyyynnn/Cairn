sidebar_locations = 位置
sidebar_recycle_bin = 回收站
volume_offline_title = 驱动器 { $drive } 已离线
volume_offline_body = 重新连接驱动器后，Cairn 会自动同步。
volume_snapshot_title = 驱动器 { $drive } 处于快照模式
volume_snapshot_body = 无法读取变更日志，Cairn 会定期扫描此驱动器。
volume_rebuilding_title = 驱动器 { $drive } 的索引重建中断
volume_rebuilding_body = 暂时无法完成扫描，后台服务会自动重试。

menu_settings = 设置

result_list_label = 搜索结果
toggle_case_label = 区分大小写
toggle_whole_word_label = 全字匹配
toggle_match_path_label = 匹配路径
toggle_regex_label = 正则表达式
toggle_pinyin_label = 拼音匹配
toggle_pinyin_glyph = 拼
filter_all = 所有文件
filter_audio = 音频
filter_doc = 文档
filter_exe = 可执行文件
filter_image = 图片
filter_video = 视频
filter_zip = 压缩包
filter_folder = 文件夹

col_name = 名称
col_path = 位置
col_original_location = 原位置
col_size = 大小
col_modified = 修改日期
col_deleted = 删除日期
col_created = 创建日期
col_length = 时长
col_author = 作者
col_tags = 标签
col_dimensions = 尺寸
col_framerate = 帧速率
col_ext = 扩展名

query_undo = 撤销
query_redo = 重做
query_copy = 复制
query_cut = 剪切
query_paste = 粘贴
edit_select_all = 全选
query_clear = 清空搜索
status_objects_count = { $count_text } 个项目
status_selected_count = 已选 { $count_text } 项
selection_limit_title = 已达到选择上限
selection_limit_message = 已选前 { $count_text } 项，可缩小搜索范围。
reveal_limit_title = 未打开文件夹
reveal_limit_message = 涉及 { $count } 个文件夹，一次最多打开 { $limit } 个。
status_objects_summary = { $count_text } 个项目 { $size }

search_placeholder = 搜索文件或文件夹
recycle_bin_filter_placeholder = 搜索回收站
recycle_bin_filter_label = 搜索回收站
search_box_label = 搜索文件或文件夹

ctx_open = 打开
ctx_rename = 重命名
ctx_open_path = 打开所在文件夹
ctx_search_in_dir = 在此文件夹中搜索
ctx_copy_path = 复制完整路径
ctx_copy_original_location = 复制原位置
ctx_copy_name = 复制文件名
ctx_delete = 删除
sort_reverse = 反向排序
ctx_restore_all = 还原所有项目
ctx_empty_recycle_bin = 清空回收站
recycle_bin_empty_confirm_title = 清空回收站？
recycle_bin_empty_confirm_description = 所有项目都将永久删除，无法还原。
recycle_bin_empty_confirm_action = 清空回收站
tab_close = 关闭标签页
tab_closed = 已关闭标签页
tab_reopen = 重新打开
scope_all = 所有位置
ctx_restore = 还原
ctx_delete_permanently = 永久删除
ctx_properties = 属性
rename_failed_title = 重命名失败
file_action_failed_title = 无法完成文件操作
file_open_invalid = 此路径无效，无法打开。
file_open_missing = 找不到该项目，它可能已被移动或删除。
file_open_access_denied = 访问被拒绝。检查项目权限后重试。
file_open_failed = Windows 无法打开此项目，请重试。
rename_error_empty = 输入新名称。
rename_error_unchanged = 名称没有变化。
rename_error_invalid_char = 从名称中移除“{ $char }”。
rename_error_control_char = 从名称中移除控制字符。
rename_error_trailing_dot_or_space = 移除名称末尾的点或空格。
rename_error_reserved = Windows 保留了此名称，请使用其他名称。
rename_error_too_long = 名称过长，请缩短后重试。
rename_error_target_exists = 此文件夹中已有同名项目，请使用其他名称。
rename_error_access_denied = 没有重命名权限。检查项目权限后重试。
rename_error_read_only = 项目为只读。取消只读后重试。
rename_error_path_too_long = 路径过长。缩短路径后重试。
rename_error_shell = Windows 无法重命名此项目，请重试。
delete_confirm_title = 删除“{ $name }”？
delete_confirm_title_many = 删除 { $count } 个项目？
delete_confirm_description = 删除后可从回收站还原。
delete_confirm_description_many = 这些项目可从回收站还原。
delete_confirm_action = 删除
delete_confirm_cancel = 取消
recycle_bin_delete_confirm_title = 永久删除“{ $name }”？
recycle_bin_delete_confirm_title_many = 永久删除 { $count } 个项目？
recycle_bin_delete_confirm_description = 删除后无法还原。
recycle_bin_delete_confirm_description_many = 删除后无法还原。
recycle_bin_delete_confirm_action = 永久删除
recycle_bin_restore_all_confirm_title = 还原所有项目？
recycle_bin_restore_all_confirm_description = 所有项目都将还原到原位置。
recycle_bin_restore_all_confirm_action = 还原所有项目
service_unreachable_title = 无法连接后台服务
search_failed_title = 搜索失败
live_refresh_paused = 自动更新已暂停，刷新结果以重新连接
service_not_running_title = 后台服务未运行，启动服务后即可搜索
service_timeout_title = 后台服务未响应
service_config_conflict_title = 设置已更改。刷新后重新保存
service_not_installed_title = 后台服务未安装，重新运行 Cairn 安装程序
service_incompatible_title = 后台服务版本不兼容，重新安装最新版 Cairn
service_unauthorized_title = 当前账户无权访问后台服务，请切换账户
service_retry_button = 重新连接
service_start_failed = 无法启动后台服务
service_start_button = 启动后台服务

settings_section_about = 关于与更新
journal_dialog_title = 索引日志
settings_theme_label = 界面主题
settings_theme_system = 跟随系统
settings_theme_light = 浅色
settings_theme_dark = 深色
settings_zoom_label = 界面缩放
settings_zoom_compact = 紧凑
settings_zoom_standard = 标准
settings_zoom_relaxed = 宽松
settings_language_label = 显示语言
settings_language_system = 跟随系统
settings_language_zh_cn = 简体中文
settings_language_en_us = English
settings_close_tray = 隐藏到托盘
settings_close_exit = 退出 Cairn
settings_exclude_ignore = 排除与忽略
settings_ignore_punctuation = 忽略标点符号
settings_ignore_whitespace = 忽略空白字符
settings_ignore_diacritics = 忽略变音符号
settings_add_folder_source = 添加文件夹源
settings_folder_picker_title = 选择要索引的文件夹
settings_source_kind_folder = 文件夹源
settings_index = 索引设置
index_read_failed = 无法读取索引设置
index_settings_loading = 正在读取索引设置
index_settings_saving = 正在保存索引设置
index_change_failed = 无法更改索引设置
index_clear_failed = 无法清空内容索引
settings_content_index = 内容索引
menu_clear_content_index = 清空内容索引
settings_property_index = 扩展属性索引
settings_journal_filter_all = 全部
settings_journal_keyword_label = 筛选索引日志
settings_journal_no_match = 未找到匹配的记录，请调整筛选条件
settings_about_repo_button = 打开项目主页
about_project_failed = 无法打开项目主页
menu_download_update = 下载更新
menu_restart_to_install = 重启并安装
update_checking = 正在检查更新
update_available = 有新版本
update_downloading = 正在下载
update_ready = 更新已就绪
update_ready_short = 已就绪
update_install_cancelled = 已取消安装
update_installing = 正在启动安装程序
update_view = 查看更新
update_retry = 重新检查
update_up_to_date_title = Cairn 已是最新版本
update_check_failed_title = 无法检查更新
update_check_failed_body = 检查网络连接后重试。
update_verify_failed_title = 无法校验更新
update_verify_failed_body = 安装包校验失败，请重新下载。
update_download_failed_title = 无法下载更新
update_download_failed_body = 检查网络连接后重试。
update_install_failed_title = 无法启动更新
update_install_failed_body = 重新下载更新后再试。
update_success_title = Cairn 已更新
update_interrupted_title = 更新未完成
update_interrupted_body = 重新检查更新后再试。
tab_new = 新建标签页
scope_select = 选择搜索范围
scope_manage = 管理文件夹源
sidebar_toggle = 显示或隐藏侧边栏
nav_back = 后退
nav_forward = 前进
nav_back_unavailable = 没有可后退的位置
nav_forward_unavailable = 没有可前进的位置
empty_index_empty_title = 索引为空，检查后台服务是否已完成扫描
recycle_bin_empty_title = 回收站为空
recycle_bin_no_matches_title = 没有匹配的项目，清空搜索可查看全部
recycle_bin_restore_failed = 无法还原所选项目
recycle_bin_delete_failed = 无法永久删除所选项目
recycle_bin_empty_failed = 清空回收站失败
recycle_bin_unavailable_title = 无法读取回收站，检查访问权限后重试
status_refresh = 刷新
toast_dismiss = 关闭通知
bin_error_access_denied = 访问被拒绝。检查项目权限后重试。
bin_error_read_only = 原位置为只读。取消只读后重试。
bin_error_conflict = 原位置已有同名项目。重命名该项目后重试。
bin_error_missing_item = 项目已不在回收站中。刷新列表查看最新内容。
bin_error_original_location = 原位置不可用。重新连接驱动器后重试。
bin_error_path_too_long = 原路径过长。缩短路径后重试。
bin_error_path_too_deep = 原文件夹层级过深。减少层级后重试。
bin_error_no_items = 没有可操作的项目。刷新列表后重试。
bin_error_generic = Windows 无法完成操作，请重试。
bin_error_items = { $items }：{ $reason }
bin_error_more_items = ，还有 { $count } 个项目
bin_list_separator = 、
empty_no_matches = 未找到匹配项，尝试其他关键词或路径
hotkey_unavailable_title = Ctrl+Alt+Space 不可用
hotkey_unavailable_message = 可从系统托盘打开 Cairn
empty_content_disabled_title = 开启内容搜索即可查找文件正文
empty_content_backfilling_title = 正在建立内容索引，完成后即可搜索正文
empty_content_error_title = 内容搜索不可用，仍可搜索文件名
empty_content_unreadable_title = 无法读取内容搜索状态
query_too_complex_title = 内容搜索最多支持 { $limit } 个关键词，请减少关键词
query_degraded_property_index = 开启属性索引后才能按属性搜索
result_content_match = 内容
tray_show = 显示 Cairn
tray_search = 搜索
tray_settings = 设置
tray_check_updates = 检查更新
tray_exit = 退出

index_status_retry = 重试
empty_content_scope_line = 未找到匹配项。内容搜索会跳过系统和开发工具文件夹

index_clear = 清空内容索引？

index_clear_confirm_action = 清空索引

index_clear_description = 内容搜索将关闭，重新开启时会重建索引。

menu_index_journal_open = 索引日志

settings_autostart = 开机自启

settings_close_action = 关闭窗口时

toast_rescan_failed_title = 无法启动索引扫描

toast_rescan_started_title = 已启动索引扫描

toggle_exclude_hidden_label = 排除隐藏文件

toggle_exclude_system_label = 排除系统文件

tray_theme_cycle = 切换主题
tray_language_cycle = 切换语言
tray_close_cycle = 切换窗口关闭方式
tray_about = 关于 Cairn

journal_dialog_record_toggle = 记录索引变更
journal_dialog_disable_hint = 关闭记录会清空已有日志

journal_dialog_status_summary = 共 { $count } 条（{ $size }）

journal_dialog_refresh = 刷新
journal_dialog_busy = 请等待索引日志更新完成

journal_dialog_col_kind = 类型

journal_dialog_empty_off = 开启记录后，新的索引变更会显示在这里。

journal_dialog_empty = 暂无索引变更记录

journal_kind_created = 创建

journal_kind_modified = 修改

journal_kind_renamed = 重命名

journal_kind_deleted = 删除

journal_kind_attribute_changed = 属性更改

journal_kind_overflow_rescan = 重新扫描

source_state_synced = 已同步

source_state_catching_up = 同步中

source_state_rebuilding = 重建中

source_state_offline = 离线

source_state_snapshot_mode = 快照模式

folder_sources_path_label = 文件夹路径

folder_sources_add = 添加

folder_sources_remove = 移除

folder_sources_rescan = 重新扫描

folder_sources_empty = 输入路径或选择要索引的文件夹
folder_sources_busy = 请等待当前文件夹操作完成

tab_scroll_left = 向左滚动标签页
tab_scroll_right = 向右滚动标签页
tab_scroll_left_unavailable = 已经是第一个标签页
tab_scroll_right_unavailable = 已经是最后一个标签页

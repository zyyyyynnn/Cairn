# Cairn 简体中文界面资源
#
# 文案按界面语言规则书写，不做逐词翻译：目的地用名词、命令用动词、状态用形容词。
# 短控件标签与单行状态标题不加句末标点；说明句与安装器正文加句末标点。`…` 只用于
# 表示“正在进行”的状态文本，不用于命令或输入占位符。快捷键写在键表与 AccessKit 的
# keyshortcuts 里，不写进标签文字。

# 标题栏只写品牌名，产品职责由窗口本身说明。
app_title = Cairn

# 侧边导航：目的地是名词，不带"管理/面板"这类外壳词。
sidebar_locations = 位置
sidebar_recycle_bin = 回收站
volume_offline_title = 驱动器 { $drive } 已离线
volume_offline_body = 无法访问该驱动器，重新连接后将自动同步。
volume_snapshot_title = 驱动器 { $drive } 处于快照模式
volume_snapshot_body = 变更日志不可用，将定期扫描以更新索引。
volume_rebuilding_title = 驱动器 { $drive } 索引重建受阻
volume_rebuilding_body = 暂时无法完成扫描，服务将自动重试。

menu_settings = 设置

result_list_label = 搜索结果列表
table_header_label = 结果表列标题
result_table_label = 结果表

toggle_case_label = 区分大小写
toggle_whole_word_label = 全字匹配
toggle_match_path_label = 匹配路径
toggle_regex_label = 正则表达式
toggle_pinyin_label = 拼音匹配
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

# 编辑与排序菜单条目。
query_undo = 撤销
query_redo = 重做
query_copy = 复制
query_cut = 剪切
query_paste = 粘贴
edit_select_all = 全选
query_clear = 清空搜索
status_objects_count = { $count_text } 个项目
status_selected_count = 已选择 { $count_text } 项
selection_limit_title = 已达到选择上限
selection_limit_message = 已选择前 { $count_text } 项。请缩小查询范围后再试。
reveal_limit_title = 未打开全部文件夹
reveal_limit_message = 选中项分布在 { $count } 个文件夹，超过一次最多打开 { $limit } 个文件夹的限制。请缩小选择范围后重试。
status_objects_summary = { $count_text } 个项目 { $size }

# 搜索框占位符
search_placeholder = 搜索文件或文件夹
recycle_bin_filter_placeholder = 搜索回收站
recycle_bin_filter_label = 搜索回收站
search_box_label = 搜索文本

ctx_open = 打开
ctx_rename = 重命名
ctx_open_path = 打开所在文件夹
ctx_search_in_dir = 在此目录中搜索
ctx_copy_path = 复制完整路径
ctx_copy_original_location = 复制原位置
ctx_copy_name = 复制文件名
ctx_delete = 删除
sort_reverse = 反向排序
ctx_restore_all = 还原所有项目
ctx_empty_recycle_bin = 清空回收站
recycle_bin_empty_confirm_title = 清空回收站？
recycle_bin_empty_confirm_description = 回收站中的所有项目都将永久删除，无法还原。
recycle_bin_empty_confirm_action = 清空回收站
tab_close = 关闭标签
scope_all = 全部索引
ctx_restore = 还原
ctx_delete_permanently = 永久删除
ctx_properties = 属性
rename_label = 重命名文件
rename_failed_title = 重命名失败
rename_error_empty = 名称不能为空。
rename_error_unchanged = 名称没有变化。
rename_error_invalid_char = 名称不能包含“{ $char }”。
rename_error_control_char = 名称包含控制字符。
rename_error_trailing_dot_or_space = 名称不能以点或空格结尾。
rename_error_reserved = 该名称是 Windows 保留名称。
rename_error_too_long = 名称超出 Windows 允许的长度。
rename_error_target_exists = 该文件夹中已存在同名项目；请换一个名称。
rename_error_access_denied = Windows 拒绝了重命名；检查项目权限后重试
rename_error_read_only = 项目为只读；清除只读属性后重试
rename_error_path_too_long = 路径超出 Windows 限制；缩短后重试
rename_error_shell = Windows 未能完成重命名；请重试
delete_confirm_title = 删除“{ $name }”？
delete_confirm_title_many = 删除 { $count } 个项目？
delete_confirm_description = 此项目会移到回收站，之后可以从回收站还原。
delete_confirm_description_many = 这些项目会移到回收站，之后可以从回收站还原。
delete_confirm_action = 删除
delete_confirm_cancel = 取消
recycle_bin_delete_confirm_title = 永久删除“{ $name }”？
recycle_bin_delete_confirm_title_many = 永久删除 { $count } 个项目？
recycle_bin_delete_confirm_description = 此项目将永久删除，无法还原。
recycle_bin_delete_confirm_description_many = 这些项目将永久删除，无法还原。
recycle_bin_delete_confirm_action = 永久删除
recycle_bin_restore_all_confirm_title = 还原所有项目？
recycle_bin_restore_all_confirm_description = 回收站中的所有项目都将还原到其原位置。
recycle_bin_restore_all_confirm_action = 还原所有项目
delete_failed_title = 无法删除所选项目

service_not_running_title = 后台服务未运行，文件索引和内容搜索暂不可用
service_timeout_title = 后台服务未响应，请重试
service_config_conflict_title = 服务配置已变更，本次提交未生效，请重新读取后再提交
service_not_installed_title = 后台服务未安装，重新运行安装程序
service_incompatible_title = 后台服务版本不兼容，请在帮助菜单检查更新并重新安装
service_unauthorized_title = 当前账户无权使用后台服务，改用授权账户
# 可恢复连接故障的同行重试按钮（指针与键盘均可达）。
service_probe_label = 正在连接后台服务
service_retry_button = 重试连接
# 运行期提权仅用于这个明确的启动按钮，以及退出程序时停止服务。
service_start_button = 启动后台服务

# 设置项位于菜单栏的“设置”菜单里。
# 选择即时生效；单选类条目以圆点、布尔开关以勾选标识当前值。
settings_section_general = 常规与外观
settings_section_search = 默认搜索偏好
settings_section_sources = 索引与数据源
settings_section_indexing = 内容与属性索引
settings_section_journal = 索引日志
settings_section_about = 更新与关于
exit_stop_failed_title = 无法退出 Cairn
exit_stop_failed_body = 服务未停止，请稍后重试。
menu_download_update = 下载更新
menu_updating = 正在更新
menu_restart_to_install = 重启以安装
update_up_to_date_title = Cairn 已是最新版本
update_up_to_date_body = 当前最新版本为 { $version }。
update_no_releases_body = 尚无已发布的更新。
update_check_failed_title = 无法检查更新
update_check_failed_body = 检查网络连接后重试。
update_incomplete_title = 更新包不完整
update_incomplete_body = 发布中缺少安装包或校验文件。稍后重试。
update_verify_failed_title = 无法校验更新
update_verify_failed_body = 下载的安装包与校验值不符。重试。
update_download_failed_title = 无法下载更新
update_download_failed_body = 检查网络连接后重试。
update_cancelled_title = 更新已取消
update_cancelled_body = Cairn 未被更改。
update_install_failed_title = 无法启动更新
update_install_failed_body = 重试。
update_success_title = Cairn 已更新
update_success_body = 已安装版本 { $version }。
update_interrupted_title = 更新未完成
update_interrupted_body = 打开“帮助 > 检查更新”重试。
tab_new = 新建标签页
scope_select = 限定搜索范围
scope_volumes = 本地卷
scope_manage = 添加或管理文件夹源
scope_clear = 清除范围限定
sidebar_toggle = 折叠或展开侧边栏
nav_back = 后退
nav_forward = 前进
window_minimize = 最小化
window_maximize = 最大化
window_restore = 还原
window_close = 关闭

empty_index_empty_title = 索引为空，确认后台服务已完成扫描
recycle_bin_empty_title = 回收站为空，删除的文件会先到这里
recycle_bin_no_matches_title = 回收站中没有匹配的项目，清空搜索查看全部
recycle_bin_restore_failed = 无法还原所选项目
recycle_bin_delete_failed = 无法永久删除所选项目
recycle_bin_empty_failed = 清空回收站失败
recycle_bin_unavailable_title = 无法读取回收站，检查访问权限后重试
recycle_bin_retry = 重试
status_recycle_bin_unavailable = 回收站不可用
status_loading = 正在加载
status_refreshing = 正在刷新
status_refresh = 刷新
toast_status = 通知
toast_dismiss = 关闭通知
toast_accessible_name = { $title }。{ $message }
bin_error_access_denied = 拒绝访问；检查项目权限后重试
bin_error_read_only = 原位置为只读；清除只读属性后重试
bin_error_conflict = 原位置已有同名项目；重命名或移除后重试
bin_error_missing_item = 项目已不在回收站中；关闭提示后刷新列表
bin_error_original_location = 原位置不可用；重新连接驱动器后重试
bin_error_path_too_long = 原位置路径过长；缩短原位置路径后重试
bin_error_path_too_deep = 原位置层级过深；缩短原位置路径后重试
bin_error_no_items = 没有可操作的项目；关闭提示后刷新列表
bin_error_generic = Windows 未能完成操作；重试
bin_error_items = { $items }：{ $reason }
bin_error_more_items = ，还有 { $count } 个项目
bin_list_separator = 、
empty_no_matches = 没有匹配的文件或文件夹，尝试其他关键词或路径
search_cancelled_title = 搜索已取消
hotkey_unavailable_title = 全局热键不可用
hotkey_unavailable_message = Ctrl+Alt+Space 已被其他程序占用；可从托盘打开窗口
empty_content_loading_title = 正在读取内容搜索状态
empty_content_disabled_title = 内容搜索未开启，开启后可搜索文件正文
empty_content_backfilling_title = 正在建立内容索引；完成后才能搜索内容
empty_content_error_title = 内容搜索不可用，文件名搜索仍可使用
empty_content_unreadable_title = 内容搜索状态不可用，重新读取后再试
query_too_complex_title = 内容检索词超过 { $limit } 个，减少后重新搜索
query_degraded_property_index = 属性索引未开启；含属性条件的查询不会返回结果
result_content_match = 内容
row_loading = 正在加载该段结果
row_not_loaded = 尚未加载的结果

tray_show = 显示 Cairn
tray_search = 搜索
tray_settings = 设置
tray_check_updates = 检查更新
tray_exit = 退出

menu_content_search_retry = 重建内容索引
index_enable_action = 开启内容搜索
index_status_retry = 重试
empty_content_scope_line = 没有匹配的文件或文件夹；内容搜索会跳过系统与开发工具文件夹

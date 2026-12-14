setup_subtitle = 安装程序
uninstall_subtitle = 卸载程序
window_close = 关闭

location_title = 安装位置
install_summary = 为这台电脑上的所有用户安装，需要 100 MB 可用空间。
action_browse = 浏览
error_browse = 无法打开文件夹选择器，请直接输入路径。
error_maintenance = 操作未完成，请关闭窗口后重试。

progress_title = 正在安装 Cairn
progress_removing_old = 正在移除旧版本
progress_preparing = 正在准备安装
progress_copying = 正在复制文件
progress_service = 正在注册后台服务
progress_finishing = 正在完成安装
progress_do_not_close = 安装完成前请勿关闭此窗口。
progress_do_not_close_uninstall = 卸载完成前请勿关闭此窗口。
progress_percent = { $percent }%

finish_title = Cairn 已安装
finish_body = 首次建立文件索引可能需要几分钟。
finish_restart = 重启电脑以完成安装。

uninstall_missing_title = 未安装 Cairn
uninstall_missing_body = 无需卸载。

error_uninstall_title = 卸载未完成
error_uninstall_msi_unknown = Cairn 尚未卸载。请重试。
error_uninstall_msi_cancelled = 已取消卸载，Cairn 仍保留在这台电脑上。
error_uninstall_msi_busy = 另一个安装或卸载程序正在运行。完成后再试。
error_uninstall_not_installed = 未找到 Cairn 的安装记录。
error_uninstall_msi_platform = 当前版本的 Windows 不支持此卸载程序。请使用兼容的 Cairn 安装程序卸载。
error_uninstall_msi_fatal = Windows 安装程序无法卸载 Cairn。请重试。
error_uninstall_msi_invalid = Windows 安装程序无法读取安装数据。移除剩余文件也会删除 Cairn 设置和注册表项。此操作无法撤销。
error_uninstall_cleanup_failed = 部分 Cairn 文件未移除。

error_title = 安装未完成
error_msi_unknown = 部分安装步骤未完成。请重试。
error_no_payload = 安装包缺少必要文件。重新下载 CairnSetup.exe。
error_staging = 无法创建临时文件。关闭安装程序后重试。
error_uninstall_staging = 卸载程序无法准备临时文件。关闭此窗口后重试。
error_msi_cancelled = 安装已取消。
error_msi_busy = 另一个安装程序正在运行。完成后再试。
error_msi_invalid = 安装包不完整或已损坏。重新下载 CairnSetup.exe。
error_msi_cleanup_failed = 清理未完成。
error_msi_platform = 此安装包不支持当前版本的 Windows。请下载兼容的安装程序。
error_msi_fatal = Windows 安装程序无法安装 Cairn。请重试。
error_legacy_failed = 先在“设置 > 应用”中卸载旧版本，然后重试。
error_not_installed = 未找到 Cairn 的安装记录。
error_launch = 无法启动 Cairn。请从“开始”菜单打开。
error_open_log = 无法打开日志文件，请重试。

maintenance_installed = 版本 { $version }
maintenance_newer = 已安装较新版本 { $version }。

uninstall_title = 卸载 Cairn
uninstall_body = 将为所有用户卸载 Cairn、命令行工具和后台服务，并删除索引、设置和注册表项。
uninstall_progress_title = 正在卸载 Cairn
uninstall_progress_working = 正在移除 Cairn 文件和设置
uninstall_restart = 重启电脑以完成卸载。
uninstall_done_title = 卸载完成
uninstall_done_body = 已从这台电脑移除 Cairn。
uninstall_files_removed_title = Cairn 文件已移除
uninstall_record_remaining = Windows 仍保留安装记录，可能影响下次安装。重新安装 Cairn 后再卸载，即可清除记录。
uninstall_cleanup_incomplete = 部分 Cairn 数据未移除。

path_empty = 输入安装路径。
path_not_absolute = 输入完整的本地路径，例如 C:\Program Files\Cairn。
path_network = 无法安装到网络位置。选择本地文件夹。
path_root = 选择驱动器中的子文件夹。
path_outside_program_files = 选择 Program Files 下的文件夹。
path_system = 无法直接安装到 Windows 或 Program Files 根目录。请选择子文件夹。
path_file = 此路径指向文件。请选择文件夹。
path_invalid = 路径包含 Windows 不允许的字符。从文件夹名称中移除“< > : " / \ | ? *”字符。

action_install = 安装
action_close = 关闭
action_cancel = 取消
action_retry = 重试
action_uninstall = 卸载
action_remove_remaining = 移除剩余文件
action_open_app = 打开 Cairn
action_finish = 完成
action_view_log = 查看日志
log_viewer_title = 安装日志

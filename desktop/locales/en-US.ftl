sidebar_locations = Locations
sidebar_recycle_bin = Recycle Bin
volume_offline_title = Drive { $drive } is offline
volume_offline_body = Reconnect the drive to resume automatic syncing.
volume_snapshot_title = Drive { $drive } is in snapshot mode
volume_snapshot_body = The change journal is unavailable. Cairn will scan this drive periodically.
volume_rebuilding_title = Index rebuild interrupted on drive { $drive }
volume_rebuilding_body = The scan couldn't finish. The service will try again automatically.

menu_settings = Settings

result_list_label = Search results
toggle_case_label = Match case
toggle_whole_word_label = Whole word
toggle_match_path_label = Match file path
toggle_regex_label = Regular expression
toggle_pinyin_label = Pinyin matching
toggle_pinyin_glyph = Pin
filter_all = All files
filter_audio = Audio
filter_doc = Documents
filter_exe = Executables
filter_image = Images
filter_video = Videos
filter_zip = Archives
filter_folder = Folders

col_name = Name
col_path = Location
col_original_location = Original location
col_size = Size
col_modified = Date modified
col_deleted = Date deleted
col_created = Date created
col_length = Duration
col_author = Author
col_tags = Tags
col_dimensions = Dimensions
col_framerate = Frame rate
col_ext = Extension

query_undo = Undo
query_redo = Redo
query_copy = Copy
query_cut = Cut
query_paste = Paste
edit_select_all = Select all
query_clear = Clear search
status_selected_count = { $count ->
    [one] { $count_text } item selected
   *[other] { $count_text } items selected
}
selection_limit_title = Selection limit reached
selection_limit_message = Selected the first { $count_text } items.
reveal_limit_title = No folders opened
reveal_limit_message = Items in { $count } folders. Open up to { $limit } at once.
status_objects_count = { $count ->
    [one] { $count_text } item
   *[other] { $count_text } items
}

search_placeholder = Search files or folders
recycle_bin_filter_placeholder = Search the Recycle Bin
recycle_bin_filter_label = Search the Recycle Bin
search_box_label = Search files or folders

ctx_open = Open
ctx_rename = Rename
ctx_open_path = Open containing folder
ctx_search_in_dir = Search in this folder
ctx_copy_path = Copy full path
ctx_copy_original_location = Copy original location
ctx_copy_name = Copy file name
ctx_delete = Delete
sort_reverse = Reverse order
ctx_restore_all = Restore all items
ctx_empty_recycle_bin = Empty Recycle Bin
recycle_bin_empty_confirm_title = Empty Recycle Bin?
recycle_bin_empty_confirm_description = This permanently deletes everything in the Recycle Bin. You can't undo this.
recycle_bin_empty_confirm_action = Empty bin
tab_close = Close tab
tab_closed = Tab closed
tab_reopen = Reopen
scope_all = All locations
ctx_restore = Restore
ctx_delete_permanently = Delete permanently
ctx_properties = Properties
rename_failed_title = Rename failed
file_action_failed_title = Could not complete the file operation
file_open_invalid = This location is invalid and could not be opened.
file_open_missing = This item could not be found. It may have been moved or deleted.
file_open_access_denied = Access denied. Check the item's permissions and try again.
file_open_failed = Windows couldn't open this item. Try again.
rename_error_empty = Enter a name.
rename_error_unchanged = The name is unchanged.
rename_error_invalid_char = Remove “{ $char }” from the name.
rename_error_control_char = Remove control characters from the name.
rename_error_trailing_dot_or_space = Remove the final period or space.
rename_error_reserved = Windows reserves this name. Choose a different name.
rename_error_too_long = The name is too long. Shorten it and try again.
rename_error_target_exists = An item with this name already exists here. Choose another name.
rename_error_access_denied = Access denied. Check the item's permissions and try again.
rename_error_read_only = The item is read-only. Clear the read-only attribute and try again.
rename_error_path_too_long = The path is too long. Shorten it and try again.
rename_error_shell = Windows couldn't rename this item. Try again.
delete_confirm_title = Delete “{ $name }”?
delete_confirm_title_many = Delete { $count } items?
delete_confirm_description = You can restore this item from the Recycle Bin.
delete_confirm_description_many = These items can be restored from the Recycle Bin.
delete_confirm_action = Delete
delete_confirm_cancel = Cancel
recycle_bin_delete_confirm_title = Delete “{ $name }” permanently?
recycle_bin_delete_confirm_title_many = Delete { $count } items permanently?
recycle_bin_delete_confirm_description = You can't restore this item after deletion.
recycle_bin_delete_confirm_description_many = You can't restore these items after deletion.
recycle_bin_delete_confirm_action = Delete
recycle_bin_restore_all_confirm_title = Restore all items?
recycle_bin_restore_all_confirm_description = All items will return to their original locations.
recycle_bin_restore_all_confirm_action = Restore all
service_unreachable_title = Can’t connect to the background service
search_failed_title = Search failed
live_refresh_paused = Live updates paused. Refresh results to reconnect.
service_not_running_title = Start the background service to search
service_timeout_title = The background service isn't responding
service_config_conflict_title = Settings changed. Refresh and save again
service_not_installed_title = The service is missing. Run Cairn Setup again
service_incompatible_title = Incompatible service version. Reinstall the latest version of Cairn
service_unauthorized_title = Access denied. Use an authorized account
service_retry_button = Reconnect
service_start_failed = Couldn’t start the background service
service_start_button = Start service

settings_section_about = About and updates
journal_dialog_title = Index journal
settings_theme_label = Interface theme
settings_theme_system = Follow system
settings_theme_light = Light
settings_theme_dark = Dark
settings_zoom_label = Zoom
settings_zoom_compact = Compact
settings_zoom_standard = Standard
settings_zoom_relaxed = Relaxed
settings_language_label = Display language
settings_language_system = Follow system
settings_language_zh_cn = Chinese (Simplified)
settings_language_en_us = English
settings_close_tray = Hide in system tray
settings_close_exit = Exit Cairn
settings_exclude_ignore = Exclude & ignore
settings_ignore_punctuation = Ignore punctuation
settings_ignore_whitespace = Ignore whitespace
settings_ignore_diacritics = Ignore diacritics
settings_add_folder_source = Add folder source
settings_folder_picker_title = Choose a folder to index
settings_source_kind_folder = Folder source
settings_index = Indexing
index_read_failed = Couldn’t load index settings
index_settings_loading = Loading index settings
index_settings_saving = Saving index settings
index_change_failed = Couldn’t change index settings
index_clear_failed = Couldn’t clear the content index
settings_content_index = Content index
menu_clear_content_index = Clear content index
settings_property_index = Property index
settings_journal_filter_all = All
settings_journal_keyword_label = Filter index journal
settings_journal_no_match = No matching entries. Try a different filter
settings_about_repo_button = Open project page
about_project_failed = Could not open the project page
menu_download_update = Download update
menu_restart_to_install = Restart to install
update_checking = Checking for updates
update_available = Update available
update_downloading = Downloading
update_ready = Update ready
update_ready_short = Ready
update_install_cancelled = Install canceled
update_installing = Starting the installer
update_view = View update
update_retry = Check again
update_up_to_date_title = Cairn is up to date
update_check_failed_title = Update check failed
update_check_failed_body = Check your connection, then try again.
update_verify_failed_title = Verification failed
update_verify_failed_body = The checksum doesn't match. Download the installer again.
update_download_failed_title = Download failed
update_download_failed_body = Check your connection, then try again.
update_install_failed_title = Installer failed to start
update_install_failed_body = Download the update and try again.
update_success_title = Cairn updated
update_interrupted_title = Update interrupted
update_interrupted_body = Check for updates and try again.
tab_new = New tab
scope_select = Choose search scope
scope_manage = Manage folder sources
sidebar_toggle = Show or hide sidebar
nav_back = Back
nav_forward = Forward
nav_back_unavailable = No previous location
nav_forward_unavailable = No next location
empty_index_empty_title = The index is empty. Check whether the scan has finished
recycle_bin_empty_title = The Recycle Bin is empty
recycle_bin_no_matches_title = No matches. Clear the search to see all items
recycle_bin_restore_failed = Could not restore the selection
recycle_bin_delete_failed = Could not permanently delete the selection
recycle_bin_empty_failed = Could not empty the Recycle Bin
recycle_bin_unavailable_title = Can't read the Recycle Bin. Check permissions and try again
status_objects_summary = { $count ->
    [one] { $count_text } item { $size }
   *[other] { $count_text } items { $size }
}
status_refresh = Refresh
toast_dismiss = Dismiss notification
bin_error_access_denied = Access denied. Check the item's permissions and try again.
bin_error_read_only = The original location is read-only. Clear the read-only attribute and try again.
bin_error_conflict = There's already an item with this name at the original location. Rename it and try again.
bin_error_missing_item = This item is no longer in the Recycle Bin. Refresh the list.
bin_error_original_location = The original location is unavailable. Reconnect the drive and try again.
bin_error_path_too_long = The original path is too long. Shorten it and try again.
bin_error_path_too_deep = The original folder is nested too deeply. Reduce the number of subfolders and try again.
bin_error_no_items = No items are available. Refresh the list and try again.
bin_error_generic = Windows couldn't complete the operation. Try again.
bin_error_items = { $items }: { $reason }
bin_error_more_items = , and { $count } more
bin_list_separator = { ", " }
empty_no_matches = No matches. Try another keyword or path
hotkey_unavailable_title = Ctrl+Alt+Space is unavailable
hotkey_unavailable_message = Open Cairn from the system tray.
empty_content_disabled_title = Turn on content search to find text in files
empty_content_backfilling_title = Content search will be available after indexing
empty_content_error_title = Content search is unavailable. You can still search by name
empty_content_unreadable_title = Can't read the content search status
query_too_complex_title = Use up to { $limit } terms when searching file contents
query_degraded_property_index = Property searches require indexing
result_content_match = Content
tray_show = Show Cairn
tray_search = Search
tray_settings = Settings
tray_check_updates = Check for updates
tray_exit = Exit

index_status_retry = Retry
empty_content_scope_line = No matches. Content search skips system and developer tool folders

index_clear = Clear content index?

index_clear_confirm_action = Clear

index_clear_description = This turns off content search. Turn it back on to rebuild the index.

menu_index_journal_open = Index journal

settings_autostart = Start with Windows

settings_close_action = On close

toast_rescan_failed_title = Could not start index rescan

toast_rescan_started_title = Index rescan started

toggle_exclude_hidden_label = Exclude hidden files

toggle_exclude_system_label = Exclude system files

tray_theme_cycle = Switch theme
tray_language_cycle = Switch language
tray_close_cycle = Switch close behavior
tray_about = About Cairn

journal_dialog_record_toggle = Record index changes
journal_dialog_disable_hint = Turning off recording clears the log

journal_dialog_status_summary = Entries: { $count } ({ $size })

journal_dialog_refresh = Refresh
journal_dialog_busy = Wait for the journal to finish updating

journal_dialog_col_kind = Type

journal_dialog_empty_off = Turn on recording to see new index changes here.

journal_dialog_empty = No index changes recorded yet

journal_kind_created = Created

journal_kind_modified = Modified

journal_kind_renamed = Renamed

journal_kind_deleted = Deleted

journal_kind_attribute_changed = Attributes

journal_kind_overflow_rescan = Rescan

source_state_synced = Synced

source_state_catching_up = Syncing

source_state_rebuilding = Rebuilding

source_state_offline = Offline

source_state_snapshot_mode = Snapshot mode

folder_sources_path_label = Folder path

folder_sources_add = Add

folder_sources_remove = Remove

folder_sources_rescan = Rescan

folder_sources_empty = Enter a path or choose a folder to index
folder_sources_busy = Wait for the current folder action to finish

tab_scroll_left = Scroll tabs left
tab_scroll_right = Scroll tabs right
tab_scroll_left_unavailable = Already at the first tab
tab_scroll_right_unavailable = Already at the last tab

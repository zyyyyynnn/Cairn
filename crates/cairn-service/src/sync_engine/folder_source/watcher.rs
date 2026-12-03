// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Win32 `ReadDirectoryChangesW` watcher and notification-buffer decoding.

use super::{FOLDER_CHANGE_BUFFER_CAP, FolderWatchEvent};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

pub(crate) struct FolderWatcherHandle {
    #[cfg(windows)]
    stop_event: usize,
    join: Option<JoinHandle<()>>,
}

impl FolderWatcherHandle {
    pub(crate) fn is_finished(&self) -> bool {
        self.join
            .as_ref()
            .is_some_and(std::thread::JoinHandle::is_finished)
    }
}

impl Drop for FolderWatcherHandle {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.stop_event != 0 {
            use windows::Win32::Foundation::{CloseHandle, HANDLE};
            use windows::Win32::System::Threading::SetEvent;
            // SAFETY: stop_event is an owned Win32 event handle created by CreateEventW.
            unsafe {
                let handle = HANDLE(self.stop_event as *mut core::ffi::c_void);
                let _ = SetEvent(handle);
                if let Some(join) = self.join.take() {
                    let _ = join.join();
                }
                let _ = CloseHandle(handle);
            }
            self.stop_event = 0;
            return;
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[cfg(windows)]
pub(crate) fn spawn_folder_watcher(
    root_path: PathBuf,
    on_events: impl Fn(Vec<FolderWatchEvent>) + Send + 'static,
) -> Option<FolderWatcherHandle> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{
        CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_EVENT, WAIT_OBJECT_0,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
        FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_CREATION, FILE_NOTIFY_CHANGE_DIR_NAME,
        FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
    };
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows::Win32::System::Threading::{
        CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects,
    };
    use windows::core::PCWSTR;

    let wide_dir: Vec<u16> = root_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: wide_dir is null-terminated; flags request async ReadDirectoryChangesW handle.
    let dir_handle = unsafe {
        CreateFileW(
            PCWSTR(wide_dir.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            None,
        )
    }
    .ok()?;
    if dir_handle == INVALID_HANDLE_VALUE || dir_handle.is_invalid() {
        return None;
    }

    // SAFETY: manual-reset Win32 event closed on FolderWatcherHandle::drop.
    let Ok(stop_event) = (unsafe { CreateEventW(None, true, false, None) }) else {
        // SAFETY: dir_handle was opened above and is no longer used.
        unsafe {
            let _ = CloseHandle(dir_handle);
        }
        return None;
    };
    // SAFETY: auto-reset overlapped IO completion event owned by watcher thread.
    let Ok(io_event) = (unsafe { CreateEventW(None, false, false, None) }) else {
        // SAFETY: both handles were opened above and are no longer used.
        unsafe {
            let _ = CloseHandle(stop_event);
            let _ = CloseHandle(dir_handle);
        }
        return None;
    };

    let dir_raw = dir_handle.0 as usize;
    let stop_raw = stop_event.0 as usize;
    let io_raw = io_event.0 as usize;
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<bool>(1);

    let join = std::thread::Builder::new()
        .name("cairn-folder-watch".to_string())
        .spawn(move || {
            let dir_h = HANDLE(dir_raw as *mut core::ffi::c_void);
            let stop_h = HANDLE(stop_raw as *mut core::ffi::c_void);
            let io_h = HANDLE(io_raw as *mut core::ffi::c_void);
            let mut ready_tx = Some(ready_tx);
            let mut buffer = vec![0u8; 64 * 1024];
            let filter = FILE_NOTIFY_CHANGE_FILE_NAME
                | FILE_NOTIFY_CHANGE_DIR_NAME
                | FILE_NOTIFY_CHANGE_ATTRIBUTES
                | FILE_NOTIFY_CHANGE_SIZE
                | FILE_NOTIFY_CHANGE_LAST_WRITE
                | FILE_NOTIFY_CHANGE_CREATION;

            loop {
                let mut overlapped = OVERLAPPED {
                    hEvent: io_h,
                    ..Default::default()
                };
                // SAFETY: dir_h and buffer remain valid until CancelIoEx/GetOverlappedResult completes.
                let issued = unsafe {
                    ReadDirectoryChangesW(
                        dir_h,
                        buffer.as_mut_ptr().cast(),
                        buffer.len() as u32,
                        true,
                        filter,
                        None,
                        Some(&mut overlapped),
                        None,
                    )
                };
                if issued.is_err() {
                    if let Some(tx) = ready_tx.take() {
                        let _ = tx.send(false);
                    }
                    break;
                }
                if let Some(tx) = ready_tx.take() {
                    let _ = tx.send(true);
                }

                let waits = [stop_h, io_h];
                // SAFETY: Both event handles stay valid until the loop exits before FolderWatcherHandle closes stop_h.
                let wait = unsafe { WaitForMultipleObjects(&waits, false, INFINITE) };
                if wait == WAIT_OBJECT_0 {
                    // SAFETY: `stop_h` signaled stop; cancel pending overlapped I/O on `dir_h` before closing.
                    unsafe {
                        let _ = CancelIoEx(dir_h, Some(&overlapped));
                        let mut cancelled_bytes = 0u32;
                        let _ = GetOverlappedResult(dir_h, &overlapped, &mut cancelled_bytes, true);
                    }
                    break;
                }
                if wait != WAIT_EVENT(WAIT_OBJECT_0.0 + 1) {
                    on_events(vec![FolderWatchEvent::WatchFailed]);
                    break;
                }

                let mut bytes_returned = 0u32;
                // SAFETY: overlapped signaled completion on io_h.
                let completed =
                    unsafe { GetOverlappedResult(dir_h, &overlapped, &mut bytes_returned, true) };
                if completed.is_err() {
                    on_events(vec![FolderWatchEvent::WatchFailed]);
                    break;
                }
                if bytes_returned == 0 {
                    on_events(vec![FolderWatchEvent::Overflow]);
                    continue;
                }

                let events = parse_notify_buffer(&root_path, &buffer[..bytes_returned as usize]);
                if !events.is_empty() {
                    on_events(events);
                }
            }

            // SAFETY: Close directory handle and IO completion event owned by this thread.
            unsafe {
                let _ = CloseHandle(io_h);
                let _ = CloseHandle(dir_h);
            }
        })
        .ok();

    let Some(join_handle) = join else {
        // SAFETY: Clean up created handles when thread spawn fails.
        unsafe {
            let _ = CloseHandle(io_event);
            let _ = CloseHandle(stop_event);
            let _ = CloseHandle(dir_handle);
        }
        return None;
    };

    if !ready_rx.recv().unwrap_or(false) {
        // SAFETY: First ReadDirectoryChangesW failed before entering WaitForMultipleObjects.
        unsafe {
            let _ = SetEvent(stop_event);
        }
        let _ = join_handle.join();
        // SAFETY: watcher thread has exited; close `stop_event` owned by startup cleanup.
        unsafe {
            let _ = CloseHandle(stop_event);
        }
        return None;
    }

    Some(FolderWatcherHandle {
        stop_event: stop_raw,
        join: Some(join_handle),
    })
}

#[cfg(windows)]
pub(super) fn parse_notify_buffer(root: &Path, buf: &[u8]) -> Vec<FolderWatchEvent> {
    use windows::Win32::Storage::FileSystem::{
        FILE_ACTION, FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_REMOVED,
        FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME,
    };

    const FILE_NOTIFY_HEADER_BYTES: usize = 12;

    let mut events = Vec::new();
    let mut offset = 0usize;
    let mut pending_old: Option<PathBuf> = None;

    while offset + FILE_NOTIFY_HEADER_BYTES <= buf.len() {
        let next_entry_offset =
            u32::from_le_bytes(buf[offset..offset + 4].try_into().expect("4-byte header")) as usize;
        let action = FILE_ACTION(u32::from_le_bytes(
            buf[offset + 4..offset + 8]
                .try_into()
                .expect("4-byte header"),
        ));
        let name_bytes = u32::from_le_bytes(
            buf[offset + 8..offset + 12]
                .try_into()
                .expect("4-byte header"),
        ) as usize;
        let name_offset = offset + FILE_NOTIFY_HEADER_BYTES;
        if name_offset + name_bytes > buf.len() || !name_bytes.is_multiple_of(2) {
            events.push(FolderWatchEvent::Overflow);
            break;
        }
        let u16s: Vec<u16> = buf[name_offset..name_offset + name_bytes]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect();
        let rel = String::from_utf16_lossy(&u16s);
        let full_path = root.join(rel);

        match action {
            FILE_ACTION_ADDED => events.push(FolderWatchEvent::Added(full_path)),
            FILE_ACTION_REMOVED => events.push(FolderWatchEvent::Removed(full_path)),
            FILE_ACTION_MODIFIED => events.push(FolderWatchEvent::Modified(full_path)),
            FILE_ACTION_RENAMED_OLD_NAME => pending_old = Some(full_path),
            FILE_ACTION_RENAMED_NEW_NAME => {
                if let Some(old_path) = pending_old.take() {
                    events.push(FolderWatchEvent::Renamed {
                        old_path,
                        new_path: full_path,
                    });
                } else {
                    events.push(FolderWatchEvent::Added(full_path));
                }
            }
            _ => {}
        }

        if events.len() > FOLDER_CHANGE_BUFFER_CAP {
            return vec![FolderWatchEvent::Overflow];
        }
        if next_entry_offset == 0 {
            break;
        }
        let next = offset + next_entry_offset;
        if next <= offset {
            break;
        }
        offset = next;
    }

    if let Some(old_path) = pending_old.take() {
        events.push(FolderWatchEvent::Removed(old_path));
    }

    events
}

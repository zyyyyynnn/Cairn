// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Atomic file replacement shared by settings, downloads, and index persistence. Replacement
//! uses the standard rename (this crate forbids unsafe code); callers sync file content before
//! committing, so a crash can at worst roll back to the previous file rather than tear it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_STAGE_ATTEMPTS: usize = 64;
const MAX_REPLACE_ATTEMPTS: usize = 20;

static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

#[cfg(windows)]
fn is_transient_replace_error(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(5 | 32))
}

#[cfg(not(windows))]
fn is_transient_replace_error(_error: &io::Error) -> bool {
    false
}

pub fn atomic_replace_file(src: &Path, dst: &Path) -> io::Result<()> {
    for attempt in 0..MAX_REPLACE_ATTEMPTS {
        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(error) => {
                let transient = is_transient_replace_error(&error)
                    && !fs::symlink_metadata(dst).is_ok_and(|meta| meta.is_dir());
                if !transient || attempt + 1 == MAX_REPLACE_ATTEMPTS {
                    return Err(error);
                }
                if attempt < 4 {
                    std::thread::yield_now();
                } else {
                    let delay_ms = (((attempt - 3) as u64) * 5).min(50);
                    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                }
            }
        }
    }
    unreachable!("loop returns on final attempt")
}

pub fn atomic_write_bytes(target: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_bytes_prepared(target, bytes, |_| Ok(()))
}

/// Writes `bytes` to a staged file, runs `prepare` on the staged path, then commits atomically.
/// `prepare` runs after the staged content is synced; it must not modify the staged content
/// (or must sync again afterwards) for the commit guarantee to hold.
pub fn atomic_write_bytes_prepared<F>(target: &Path, bytes: &[u8], prepare: F) -> io::Result<()>
where
    F: FnOnce(&Path) -> io::Result<()>,
{
    let parent = match target.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent)?;
    let stem = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("cairn");
    let (stage, mut file) = StagedFile::create(parent, stem)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    prepare(stage.path())?;
    stage.commit(target)
}

pub struct StagedFile {
    path: PathBuf,
    committed: bool,
}

impl StagedFile {
    pub fn create(parent: &Path, stem: &str) -> io::Result<(Self, File)> {
        for _ in 0..MAX_STAGE_ATTEMPTS {
            let seq = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!("{stem}.{}.{seq}.tmp", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => {
                    return Ok((
                        Self {
                            path,
                            committed: false,
                        },
                        file,
                    ));
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no free staged file name",
        ))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn commit(mut self, destination: &Path) -> io::Result<()> {
        atomic_replace_file(&self.path, destination)?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::StagedFile;
    use std::io::Write as _;

    #[test]
    fn a_committed_stage_replaces_the_destination_and_keeps_no_temp() {
        let dir = tempfile::tempdir().expect("temp dir");
        let destination = dir.path().join("settings.toml");
        std::fs::write(&destination, "old").expect("seed destination");

        let (staged, mut file) = StagedFile::create(dir.path(), "settings.toml").expect("stage");
        file.write_all(b"new").expect("write stage");
        file.sync_all().expect("sync stage");
        drop(file);
        staged.commit(&destination).expect("commit stage");

        assert_eq!(
            std::fs::read_to_string(&destination).expect("read destination"),
            "new"
        );
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .expect("list dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(
            names,
            ["settings.toml"],
            "a committed stage leaves only the destination"
        );
    }

    #[test]
    fn an_uncommitted_stage_removes_itself_and_spares_the_destination() {
        let dir = tempfile::tempdir().expect("temp dir");
        let destination = dir.path().join("CairnSetup.exe");
        std::fs::write(&destination, "installed").expect("seed destination");

        let (staged, mut file) = StagedFile::create(dir.path(), "CairnSetup.exe").expect("stage");
        file.write_all(b"partial download").expect("write stage");
        drop(file);
        drop(staged);

        assert_eq!(
            std::fs::read_to_string(&destination).expect("read destination"),
            "installed"
        );
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .expect("list dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(
            names,
            ["CairnSetup.exe"],
            "an abandoned stage removes its temp file"
        );
    }
}

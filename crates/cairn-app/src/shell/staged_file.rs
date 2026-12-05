// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! A sibling temp file staged for atomic replacement.
//!
//! Settings and update downloads both write a unique `<name>.<pid>.<seq>.tmp` next to their
//! destination, finish it, then replace the destination in one `MoveFileExW`. A stage that never
//! reaches [`StagedFile::commit`] removes itself on drop, so a failed write, hash mismatch or
//! cancelled download leaves the destination and its directory untouched.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_STAGE_ATTEMPTS: usize = 64;

static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

pub(crate) struct StagedFile {
    path: PathBuf,
    committed: bool,
}

impl StagedFile {
    pub(crate) fn create(parent: &Path, stem: &str) -> io::Result<(Self, File)> {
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

    pub(crate) fn commit(mut self, destination: &Path) -> io::Result<()> {
        crate::shell::os::atomic_replace_file(&self.path, destination)?;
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

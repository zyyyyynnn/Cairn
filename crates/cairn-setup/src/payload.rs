// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! The installer payload appended to `CairnSetup.exe`.
//!
//! The file is one executable on the release page: the GPUI setup front end, followed by the
//! MSI and a fixed footer. The footer is deliberately small and self-describing so the setup binary
//! can find its engine without a second file or a self-extraction directory format.

use std::fs::File;
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
#[cfg(all(windows, feature = "gui"))]
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
#[cfg(feature = "gui")]
use std::path::PathBuf;

#[cfg(all(windows, feature = "gui"))]
use sha2::{Digest, Sha256};
#[cfg(all(windows, feature = "gui"))]
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

const MAGIC: &[u8; 8] = b"CAIRNMSI";
const FOOTER_LEN: u64 = 24;
const MAX_PAYLOAD: u64 = 512 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum PayloadError {
    #[error("the executable has no Cairn MSI payload")]
    Missing,
    #[error("the Cairn MSI payload footer is damaged")]
    CorruptFooter,
    #[error("the Cairn MSI payload is larger than this setup accepts")]
    TooLarge,
    #[error("the executable already carries a Cairn MSI payload")]
    AlreadyEmbedded,
    #[error("refusing to embed an empty Cairn MSI")]
    EmptyInput,
    #[error("the Cairn MSI payload checksum does not match")]
    Checksum,
    #[error("the setup file does not match the verified download")]
    SetupHash,
    #[error("I/O while handling the Cairn MSI payload: {0}")]
    Io(#[from] std::io::Error),
}

#[cfg(feature = "gui")]
impl PayloadError {
    pub(crate) fn error_key(&self) -> &'static str {
        match self {
            Self::Missing | Self::TooLarge | Self::AlreadyEmbedded | Self::EmptyInput => {
                "error_no_payload"
            }
            Self::CorruptFooter | Self::Checksum | Self::SetupHash => "error_msi_invalid",
            Self::Io(_) => "error_msi_fatal",
        }
    }
}

/// Appends `msi` to `exe` and writes the footer. The executable must not already carry a payload.
pub fn append_payload(exe: &Path, msi: &Path) -> Result<(), PayloadError> {
    if has_payload(exe)? {
        return Err(PayloadError::AlreadyEmbedded);
    }
    let msi_bytes = std::fs::read(msi)?;
    if msi_bytes.is_empty() {
        return Err(PayloadError::EmptyInput);
    }
    if msi_bytes.len() as u64 > MAX_PAYLOAD {
        return Err(PayloadError::TooLarge);
    }
    let checksum = crc32fast::hash(&msi_bytes);

    let mut file = OpenOptions::new().append(true).open(exe)?;
    file.write_all(&msi_bytes)?;
    file.write_all(&(msi_bytes.len() as u64).to_le_bytes())?;
    file.write_all(&checksum.to_le_bytes())?;
    file.write_all(&[0u8; 4])?;
    file.write_all(MAGIC)?;
    file.sync_all()?;
    Ok(())
}

/// Returns whether the file ends with a plausible payload footer.
pub fn has_payload(exe: &Path) -> Result<bool, PayloadError> {
    let mut file = File::open(exe)?;
    let len = file.metadata()?.len();
    if len < FOOTER_LEN {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(len - FOOTER_LEN))?;
    let mut footer = [0u8; FOOTER_LEN as usize];
    file.read_exact(&mut footer)?;
    Ok(&footer[16..24] == MAGIC)
}

/// Extracts the payload into `destination`, verifying its length and checksum.
pub fn extract_payload(exe: &Path, destination: &Path) -> Result<(), PayloadError> {
    let mut file = File::open(exe)?;
    extract_payload_from(&mut file, destination)
}

/// Opens this executable with write and delete denied, verifies the hash the updater already
/// checked, then extracts the payload from that same handle. The handle stays open for the whole
/// read, so a same-user process cannot swap the file between verification and extraction.
#[cfg(all(windows, feature = "gui"))]
pub fn extract_payload_locked(
    expected_sha256: Option<&str>,
    destination: &Path,
) -> Result<(), PayloadError> {
    let current = std::env::current_exe()?;
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(current)?;
    if let Some(expected) = expected_sha256 {
        let actual = sha256_file(&mut file)?;
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(PayloadError::SetupHash);
        }
    }
    extract_payload_from(&mut file, destination)
}

#[cfg(feature = "gui")]
pub(crate) fn msi_for_this_build(
    expected_sha256: Option<&str>,
) -> Result<(PathBuf, PathBuf), PayloadError> {
    let payload_dir = crate::platform::create_payload_dir().map_err(PayloadError::Io)?;
    let msi = payload_dir.join("cairn.msi");

    let prepared = (|| -> Result<(), PayloadError> {
        #[cfg(debug_assertions)]
        if expected_sha256.is_none()
            && let Some(path) = std::env::var_os("CAIRN_SETUP_MSI_PATH")
        {
            let path = PathBuf::from(path);
            if path.is_file() {
                std::fs::copy(&path, &msi).map_err(PayloadError::Io)?;
                return Ok(());
            }
        }

        extract_payload_locked(expected_sha256, &msi)?;
        Ok(())
    })();

    if let Err(error) = prepared {
        let _ = std::fs::remove_dir_all(&payload_dir);
        return Err(error);
    }
    Ok((msi, payload_dir))
}

#[cfg(all(windows, feature = "gui"))]
fn sha256_file(file: &mut File) -> Result<String, PayloadError> {
    file.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(cairn_protocol::encode_lower_hex(&hasher.finalize()))
}

fn extract_payload_from(file: &mut File, destination: &Path) -> Result<(), PayloadError> {
    let file_len = file.metadata()?.len();
    if file_len < FOOTER_LEN {
        return Err(PayloadError::Missing);
    }
    file.seek(SeekFrom::Start(file_len - FOOTER_LEN))?;
    let mut footer = [0u8; FOOTER_LEN as usize];
    file.read_exact(&mut footer)?;
    if &footer[16..24] != MAGIC {
        return Err(PayloadError::Missing);
    }
    let length = u64::from_le_bytes(footer[0..8].try_into().expect("eight-byte length"));
    let expected_crc = u32::from_le_bytes(footer[8..12].try_into().expect("four-byte CRC"));
    if length == 0 || length > MAX_PAYLOAD || length > file_len - FOOTER_LEN {
        return Err(PayloadError::CorruptFooter);
    }

    file.seek(SeekFrom::Start(file_len - FOOTER_LEN - length))?;
    let mut reader = file.take(length);
    let mut writer = File::create(destination)?;
    let mut hasher = crc32fast::Hasher::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut copied = 0u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        writer.write_all(&buffer[..read])?;
        copied += read as u64;
    }
    writer.sync_all()?;
    if copied != length {
        return Err(PayloadError::CorruptFooter);
    }
    if hasher.finalize() != expected_crc {
        return Err(PayloadError::Checksum);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{PayloadError, append_payload, extract_payload, has_payload};
    #[cfg(all(windows, feature = "gui"))]
    use super::{extract_payload_locked, sha256_file};

    fn fixture() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("CairnSetup.exe");
        let msi = dir.path().join("cairn.msi");
        std::fs::write(&exe, b"MZ fake setup executable").expect("exe");
        std::fs::write(&msi, b"MSI payload bytes").expect("msi");
        (dir, exe, msi)
    }

    #[test]
    fn a_payload_round_trips_byte_for_byte() {
        let (dir, exe, msi) = fixture();
        append_payload(&exe, &msi).expect("append");
        assert!(has_payload(&exe).expect("probe"));

        let extracted = dir.path().join("extracted.msi");
        extract_payload(&exe, &extracted).expect("extract");
        assert_eq!(
            std::fs::read(&extracted).expect("read extracted"),
            std::fs::read(&msi).expect("read source")
        );
    }

    #[test]
    fn embedding_an_empty_msi_fails_with_the_write_side_error() {
        let (_dir, exe, msi) = fixture();
        std::fs::write(&msi, b"").expect("empty msi");
        assert!(matches!(
            append_payload(&exe, &msi),
            Err(PayloadError::EmptyInput)
        ));
    }

    #[test]
    fn an_executable_without_a_footer_is_not_mistaken_for_a_payload() {
        let (dir, exe, _) = fixture();
        assert!(!has_payload(&exe).expect("probe"));
        let extracted = dir.path().join("out.msi");
        assert!(matches!(
            extract_payload(&exe, &extracted),
            Err(PayloadError::Missing)
        ));
    }

    #[test]
    fn a_corrupt_payload_fails_its_checksum() {
        let (dir, exe, msi) = fixture();
        append_payload(&exe, &msi).expect("append");
        let mut bytes = std::fs::read(&exe).expect("read exe");
        let payload_start = bytes.len() - 24 - b"MSI payload bytes".len();
        bytes[payload_start] ^= 0xff;
        std::fs::write(&exe, bytes).expect("write corrupt exe");

        let extracted = dir.path().join("out.msi");
        assert!(matches!(
            extract_payload(&exe, &extracted),
            Err(PayloadError::Checksum)
        ));
    }

    #[cfg(all(windows, feature = "gui"))]
    #[test]
    fn the_setup_hash_helper_reads_the_whole_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("blob");
        std::fs::write(&path, b"abc").expect("blob");
        let mut file = std::fs::File::open(&path).expect("open");
        assert_eq!(
            sha256_file(&mut file).expect("hash"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[cfg(all(windows, feature = "gui"))]
    #[test]
    fn a_wrong_setup_hash_is_rejected_before_extraction() {
        let dir = tempfile::tempdir().expect("tempdir");
        let out = dir.path().join("out.msi");
        let wrong = "0".repeat(64);
        assert!(matches!(
            extract_payload_locked(Some(&wrong), &out),
            Err(PayloadError::SetupHash)
        ));
    }

    #[test]
    fn a_second_append_is_refused() {
        let (_dir, exe, msi) = fixture();
        append_payload(&exe, &msi).expect("first append");
        assert!(matches!(
            append_payload(&exe, &msi),
            Err(PayloadError::AlreadyEmbedded)
        ));
    }
}

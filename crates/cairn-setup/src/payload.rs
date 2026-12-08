// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! The installer payload appended to `CairnSetup.exe`.
//!
//! The file is one executable on the release page: the GPUI setup front end, followed by the
//! MSI and a fixed footer. The footer is deliberately small and self-describing so the setup binary
//! can find its engine without a second file or a self-extraction directory format. Locked
//! extraction opens this executable with write and delete denied, verifies the expected hash,
//! then extracts from that same open handle, so a same-user process cannot swap the file
//! between verification and extraction.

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
    #[error("refusing to embed a payload in a signed executable")]
    AlreadySigned,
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
            Self::CorruptFooter | Self::Checksum | Self::SetupHash | Self::AlreadySigned => {
                "error_msi_invalid"
            }
            Self::Io(_) => "error_msi_fatal",
        }
    }
}

/// Appends `msi` to `exe` and writes the footer. The executable must not already carry a payload.
pub fn append_payload(exe: &Path, msi: &Path) -> Result<(), PayloadError> {
    if has_payload(exe)? {
        return Err(PayloadError::AlreadyEmbedded);
    }
    {
        let mut file = File::open(exe)?;
        let len = file.metadata()?.len();
        if logical_end(&mut file, len)?.signed {
            return Err(PayloadError::AlreadySigned);
        }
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

pub(crate) fn has_payload(exe: &Path) -> Result<bool, PayloadError> {
    let logical_len = logical_end_at(exe)?;
    if logical_len < FOOTER_LEN {
        return Ok(false);
    }
    let mut file = File::open(exe)?;
    file.seek(SeekFrom::Start(logical_len - FOOTER_LEN))?;
    let mut footer = [0u8; FOOTER_LEN as usize];
    file.read_exact(&mut footer)?;
    Ok(&footer[16..24] == MAGIC)
}

fn logical_end_at(exe: &Path) -> Result<u64, PayloadError> {
    let mut file = File::open(exe)?;
    let len = file.metadata()?.len();
    Ok(logical_end(&mut file, len)?.offset)
}

/// Extracts the payload into `destination`, verifying its length and checksum.
pub fn extract_payload(exe: &Path, destination: &Path) -> Result<(), PayloadError> {
    let mut file = File::open(exe)?;
    extract_payload_from(&mut file, destination)
}

#[cfg(all(windows, feature = "gui"))]
pub(crate) fn extract_payload_locked(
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
    let mut cleanup = crate::fs_cleanup::CleanupGuard::new(payload_dir.clone());
    let msi = payload_dir.join(crate::identity::MSI_ARTIFACT_NAME);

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
        return Err(error);
    }
    cleanup.disarm();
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
    Ok(crate::identity::encode_lower_hex(&hasher.finalize()))
}

struct LogicalEnd {
    offset: u64,
    signed: bool,
}

fn read_exact_at(file: &mut File, offset: u64, buffer: &mut [u8]) -> Result<(), PayloadError> {
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(buffer)?;
    Ok(())
}

fn corrupt() -> PayloadError {
    PayloadError::CorruptFooter
}

fn logical_end(file: &mut File, file_len: u64) -> Result<LogicalEnd, PayloadError> {
    let unsigned = LogicalEnd {
        offset: file_len,
        signed: false,
    };
    if file_len < 64 {
        return Ok(unsigned);
    }
    let mut dos = [0u8; 64];
    read_exact_at(file, 0, &mut dos)?;
    if &dos[0..2] != b"MZ" {
        return Ok(unsigned);
    }
    let pe_offset = u64::from(u32::from_le_bytes(
        dos[60..64].try_into().map_err(|_| corrupt())?,
    ));
    if pe_offset < 64 {
        return Err(corrupt());
    }
    let Some(pe_end) = pe_offset.checked_add(24).filter(|end| *end <= file_len) else {
        return Ok(unsigned);
    };
    let mut pe = [0u8; 24];
    read_exact_at(file, pe_offset, &mut pe)?;
    if &pe[0..4] != b"PE\0\0" {
        return Err(corrupt());
    }
    let optional_size = u64::from(u16::from_le_bytes(
        pe[20..22].try_into().map_err(|_| corrupt())?,
    ));
    let optional_start = pe_end;
    let optional_end = optional_start
        .checked_add(optional_size)
        .filter(|end| *end <= file_len)
        .ok_or_else(corrupt)?;
    if optional_size < 2 {
        return Err(corrupt());
    }
    let mut magic_bytes = [0u8; 2];
    read_exact_at(file, optional_start, &mut magic_bytes)?;
    let magic = u16::from_le_bytes(magic_bytes);
    let (rva_count_offset, directories_offset) = match magic {
        0x010b => (92_u64, 96_u64),
        0x020b => (108_u64, 112_u64),
        _ => return Err(corrupt()),
    };
    if optional_size < rva_count_offset + 4 {
        return Err(corrupt());
    }
    let mut count_bytes = [0u8; 4];
    read_exact_at(file, optional_start + rva_count_offset, &mut count_bytes)?;
    let rva_count = u32::from_le_bytes(count_bytes);
    if rva_count <= 4 {
        return Ok(unsigned);
    }
    let certificate_offset_in_optional = directories_offset + 4 * 8;
    if optional_size < certificate_offset_in_optional + 8 {
        return Err(corrupt());
    }
    let mut entry = [0u8; 8];
    read_exact_at(
        file,
        optional_start + certificate_offset_in_optional,
        &mut entry,
    )?;
    let certificate_offset = u64::from(u32::from_le_bytes(
        entry[0..4].try_into().map_err(|_| corrupt())?,
    ));
    let certificate_size = u64::from(u32::from_le_bytes(
        entry[4..8].try_into().map_err(|_| corrupt())?,
    ));
    if certificate_offset == 0 && certificate_size == 0 {
        return Ok(unsigned);
    }
    if certificate_offset == 0 || certificate_size == 0 {
        return Err(corrupt());
    }
    if certificate_offset % 8 != 0 || certificate_size % 8 != 0 {
        return Err(corrupt());
    }
    if certificate_offset
        .checked_add(certificate_size)
        .is_none_or(|end| end > file_len)
    {
        return Err(corrupt());
    }
    if certificate_offset.checked_add(certificate_size) != Some(file_len) {
        return Err(corrupt());
    }
    if certificate_offset < optional_end || certificate_offset < FOOTER_LEN {
        return Err(corrupt());
    }
    let section_count = u64::from(u16::from_le_bytes(
        pe[6..8].try_into().map_err(|_| corrupt())?,
    ));
    let sections_end_limit = optional_end
        .checked_add(section_count.checked_mul(40).ok_or_else(corrupt)?)
        .ok_or_else(corrupt)?;
    if sections_end_limit > file_len {
        return Err(corrupt());
    }
    let mut sections_end = optional_end;
    for index in 0..section_count {
        let header_offset = optional_end + index * 40;
        let mut header = [0u8; 40];
        read_exact_at(file, header_offset, &mut header)?;
        let raw_size = u64::from(u32::from_le_bytes(
            header[16..20].try_into().map_err(|_| corrupt())?,
        ));
        let raw_pointer = u64::from(u32::from_le_bytes(
            header[20..24].try_into().map_err(|_| corrupt())?,
        ));
        if raw_size > 0 {
            sections_end = sections_end.max(raw_pointer.checked_add(raw_size).ok_or_else(corrupt)?);
        }
    }
    if certificate_offset < sections_end {
        return Err(corrupt());
    }
    let mut certificate_header = [0u8; 8];
    read_exact_at(file, certificate_offset, &mut certificate_header)?;
    let certificate_length = u64::from(u32::from_le_bytes(
        certificate_header[0..4].try_into().map_err(|_| corrupt())?,
    ));
    let certificate_revision =
        u16::from_le_bytes(certificate_header[4..6].try_into().map_err(|_| corrupt())?);
    let certificate_type =
        u16::from_le_bytes(certificate_header[6..8].try_into().map_err(|_| corrupt())?);
    if !(8..=certificate_size).contains(&certificate_length)
        || certificate_revision != 0x0200
        || certificate_type != 0x0002
    {
        return Err(corrupt());
    }
    let mut offset = certificate_offset;
    for pad in 0..=7_u64 {
        let Some(footer_end) = certificate_offset.checked_sub(pad) else {
            break;
        };
        if footer_end < FOOTER_LEN {
            break;
        }
        let mut footer = [0u8; 24];
        read_exact_at(file, footer_end - FOOTER_LEN, &mut footer)?;
        if &footer[16..24] != MAGIC {
            continue;
        }
        let mut padding_ok = true;
        if pad > 0 {
            let mut padding = [0u8; 7];
            read_exact_at(file, footer_end, &mut padding[..pad as usize])?;
            padding_ok = padding[..pad as usize].iter().all(|byte| *byte == 0);
        }
        if padding_ok {
            offset = footer_end;
            break;
        }
    }
    Ok(LogicalEnd {
        offset,
        signed: true,
    })
}

fn extract_payload_from(file: &mut File, destination: &Path) -> Result<(), PayloadError> {
    let file_len = file.metadata()?.len();
    let logical_len = logical_end(file, file_len)?.offset;
    if logical_len < FOOTER_LEN {
        return Err(PayloadError::Missing);
    }
    file.seek(SeekFrom::Start(logical_len - FOOTER_LEN))?;
    let mut footer = [0u8; FOOTER_LEN as usize];
    file.read_exact(&mut footer)?;
    if &footer[16..24] != MAGIC {
        return Err(PayloadError::Missing);
    }
    let length = u64::from_le_bytes(footer[0..8].try_into().expect("eight-byte length"));
    let expected_crc = u32::from_le_bytes(footer[8..12].try_into().expect("four-byte CRC"));
    if length == 0 || length > MAX_PAYLOAD || length > logical_len - FOOTER_LEN {
        return Err(PayloadError::CorruptFooter);
    }

    let temporary = destination.with_file_name(format!(
        "{}.extract-tmp-{}",
        destination
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("payload"),
        std::process::id()
    ));
    let mut cleanup = crate::fs_cleanup::CleanupGuard::new(temporary.clone());
    let outcome = (|| {
        file.seek(SeekFrom::Start(logical_len - FOOTER_LEN - length))?;
        let mut reader = file.take(length);
        let mut writer = File::create(&temporary)?;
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
        drop(writer);
        if copied != length {
            return Err(PayloadError::CorruptFooter);
        }
        if hasher.finalize() != expected_crc {
            return Err(PayloadError::Checksum);
        }
        Ok(())
    })();
    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    if outcome.is_err() {
        return outcome;
    }
    cleanup.disarm();
    if destination.exists() {
        crate::fs_cleanup::remove_dir_tree_safe(parent, destination)?;
    }
    std::fs::rename(&temporary, destination)?;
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

    fn pe_fixture(certificate_offset: u32, certificate_size: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; 328];
        bytes[0..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
        bytes[64..68].copy_from_slice(b"PE\0\0");
        bytes[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        bytes[84..86].copy_from_slice(&240u16.to_le_bytes());
        bytes[88..90].copy_from_slice(&0x020bu16.to_le_bytes());
        bytes[196..200].copy_from_slice(&16u32.to_le_bytes());
        bytes[232..236].copy_from_slice(&certificate_offset.to_le_bytes());
        bytes[236..240].copy_from_slice(&certificate_size.to_le_bytes());
        bytes
    }

    fn patch_certificate_entry(exe: &std::path::Path, offset: u32, size: u32) {
        use std::io::{Seek, SeekFrom, Write};
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(exe)
            .expect("open exe for patch");
        file.seek(SeekFrom::Start(232)).expect("seek entry");
        file.write_all(&offset.to_le_bytes()).expect("write offset");
        file.write_all(&size.to_le_bytes()).expect("write size");
    }

    fn certificate_tail() -> [u8; 16] {
        let mut tail = [0u8; 16];
        tail[0..4].copy_from_slice(&16u32.to_le_bytes());
        tail[4..6].copy_from_slice(&0x0200u16.to_le_bytes());
        tail[6..8].copy_from_slice(&0x0002u16.to_le_bytes());
        tail[8..16].copy_from_slice(b"CERTCERT");
        tail
    }

    fn signed_payload_fixture() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        signed_payload_fixture_with_padding(0)
    }

    fn signed_payload_fixture_with_padding(
        padding: u64,
    ) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("CairnSetup.exe");
        let msi = dir.path().join("cairn.msi");
        std::fs::write(&exe, pe_fixture(0, 0)).expect("write pe");
        let msi_bytes = vec![b'x'; (16 + (8 - padding) % 8) as usize];
        std::fs::write(&msi, &msi_bytes).expect("write msi");
        append_payload(&exe, &msi).expect("append");
        let logical_len = std::fs::metadata(&exe).expect("metadata").len();
        assert_eq!(
            logical_len % 8,
            (8 - padding) % 8,
            "padding must align the certificate offset"
        );
        patch_certificate_entry(&exe, (logical_len + padding) as u32, 16);
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&exe)
            .expect("open exe for certificate");
        file.write_all(&vec![0u8; padding as usize])
            .expect("write alignment padding");
        file.write_all(&certificate_tail())
            .expect("write certificate tail");
        (dir, exe, msi)
    }

    #[test]
    fn a_certificate_tail_is_excluded_from_the_logical_end() {
        let (dir, exe, msi) = signed_payload_fixture();
        assert!(has_payload(&exe).expect("probe signed exe"));
        let extracted = dir.path().join("extracted.msi");
        extract_payload(&exe, &extracted).expect("extract from signed exe");
        assert_eq!(
            std::fs::read(&extracted).expect("read extracted"),
            std::fs::read(&msi).expect("read source")
        );
    }

    #[test]
    fn a_certificate_tail_after_alignment_padding_still_extracts() {
        for padding in 1..=7u64 {
            let (dir, exe, msi) = signed_payload_fixture_with_padding(padding);
            assert!(has_payload(&exe).expect("probe padded signed exe"));
            let extracted = dir.path().join("extracted.msi");
            extract_payload(&exe, &extracted).expect("extract padded signed exe");
            assert_eq!(
                std::fs::read(&extracted).expect("read extracted"),
                std::fs::read(&msi).expect("read source")
            );
        }
    }

    #[test]
    fn an_unsigned_pe_round_trips_through_the_logical_end() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("CairnSetup.exe");
        let msi = dir.path().join("cairn.msi");
        std::fs::write(&exe, pe_fixture(0, 0)).expect("write pe");
        std::fs::write(&msi, b"MSI payload data").expect("write msi");
        append_payload(&exe, &msi).expect("append");
        let extracted = dir.path().join("extracted.msi");
        extract_payload(&exe, &extracted).expect("extract");
        assert_eq!(
            std::fs::read(&extracted).expect("read extracted"),
            b"MSI payload data".to_vec()
        );
    }

    #[test]
    fn appending_to_a_signed_executable_without_a_payload_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("CairnSetup.exe");
        let msi = dir.path().join("cairn.msi");
        std::fs::write(&exe, pe_fixture(328, 16)).expect("write signed pe");
        {
            use std::io::Write as _;
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&exe)
                .expect("open exe");
            file.write_all(&certificate_tail()).expect("write tail");
        }
        std::fs::write(&msi, b"MSI payload data").expect("write msi");
        let before = std::fs::read(&exe).expect("read before");
        assert!(matches!(
            append_payload(&exe, &msi),
            Err(PayloadError::AlreadySigned)
        ));
        assert_eq!(
            std::fs::read(&exe).expect("read after"),
            before,
            "a refused append must not modify the signed executable"
        );
    }

    #[test]
    fn appending_again_to_a_signed_outer_keeps_the_already_embedded_error() {
        let (_dir, exe, msi) = signed_payload_fixture();
        assert!(matches!(
            append_payload(&exe, &msi),
            Err(PayloadError::AlreadyEmbedded)
        ));
    }

    #[test]
    fn a_misaligned_certificate_offset_is_corrupt() {
        let (_dir, exe, _) = signed_payload_fixture();
        patch_certificate_entry(&exe, 369, 16);
        let extracted = exe.with_extension("out.msi");
        assert!(matches!(
            extract_payload(&exe, &extracted),
            Err(PayloadError::CorruptFooter)
        ));
        assert!(matches!(
            has_payload(&exe),
            Err(PayloadError::CorruptFooter)
        ));
    }

    #[test]
    fn a_certificate_extending_past_the_file_end_is_corrupt() {
        let (_dir, exe, _) = signed_payload_fixture();
        patch_certificate_entry(&exe, 368, 8000);
        let extracted = exe.with_extension("out.msi");
        assert!(matches!(
            extract_payload(&exe, &extracted),
            Err(PayloadError::CorruptFooter)
        ));
    }

    #[test]
    fn a_pe32_signed_outer_round_trips_through_the_logical_end() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("CairnSetup.exe");
        let msi = dir.path().join("cairn.msi");
        let mut bytes = pe_fixture(0, 0);
        bytes[88..90].copy_from_slice(&0x010bu16.to_le_bytes());
        bytes[180..184].copy_from_slice(&16u32.to_le_bytes());
        std::fs::write(&exe, bytes).expect("write pe32");
        std::fs::write(&msi, b"MSI payload data").expect("write msi");
        append_payload(&exe, &msi).expect("append");
        let logical_len = std::fs::metadata(&exe).expect("metadata").len();
        {
            use std::io::{Seek, SeekFrom, Write as _};
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .open(&exe)
                .expect("open exe for patch");
            file.seek(SeekFrom::Start(216)).expect("seek entry");
            file.write_all(&(logical_len as u32).to_le_bytes())
                .expect("write offset");
            file.write_all(&16u32.to_le_bytes()).expect("write size");
            file.seek(SeekFrom::End(0)).expect("seek end");
            file.write_all(&certificate_tail())
                .expect("write certificate tail");
        }
        let extracted = dir.path().join("extracted.msi");
        extract_payload(&exe, &extracted).expect("extract from pe32 signed exe");
        assert_eq!(
            std::fs::read(&extracted).expect("read extracted"),
            b"MSI payload data".to_vec()
        );
    }

    #[test]
    fn a_bad_certificate_header_is_corrupt() {
        let (_dir, exe, _) = signed_payload_fixture();
        {
            use std::io::{Seek, SeekFrom, Write as _};
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .open(&exe)
                .expect("open exe for patch");
            file.seek(SeekFrom::Start(368)).expect("seek certificate");
            file.write_all(&[0u8; 4]).expect("zero certificate length");
        }
        let extracted = exe.with_extension("out.msi");
        assert!(matches!(
            extract_payload(&exe, &extracted),
            Err(PayloadError::CorruptFooter)
        ));
    }

    #[test]
    fn nonzero_alignment_padding_hides_the_footer() {
        let (_dir, exe, _) = signed_payload_fixture_with_padding(3);
        {
            use std::io::{Seek, SeekFrom, Write as _};
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&exe)
                .expect("open exe for patch");
            file.seek(SeekFrom::Start(232)).expect("seek entry");
            let mut raw = [0u8; 4];
            std::io::Read::read_exact(&mut file, &mut raw).expect("read entry");
            let certificate_offset = u32::from_le_bytes(raw) as u64;
            file.seek(SeekFrom::Start(certificate_offset - 2))
                .expect("seek padding");
            file.write_all(&[0xff]).expect("corrupt padding");
        }
        let extracted = exe.with_extension("out.msi");
        assert!(matches!(
            extract_payload(&exe, &extracted),
            Err(PayloadError::Missing)
        ));
    }

    #[test]
    fn a_damaged_pe_header_is_corrupt_instead_of_a_guessed_end() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("CairnSetup.exe");
        let mut bytes = vec![0u8; 64];
        bytes[0..2].copy_from_slice(b"MZ");
        std::fs::write(&exe, bytes).expect("write damaged pe");
        let extracted = dir.path().join("out.msi");
        assert!(matches!(
            extract_payload(&exe, &extracted),
            Err(PayloadError::CorruptFooter)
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

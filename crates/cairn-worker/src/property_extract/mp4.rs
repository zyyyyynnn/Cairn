// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;

const MAX_MP4_TOP_LEVEL_BOXES: usize = 4096;
const MAX_MP4_TOTAL_ATOMS: usize = 16_384;

struct Mp4BoxInfo {
    kind: [u8; 4],
    size: u64,
    header_len: u64,
    truncated: bool,
}

pub(super) struct Mp4Box<'a> {
    pub(super) kind: &'a [u8],
    pub(super) body: &'a [u8],
    pub(super) truncated: bool,
}

pub(super) struct Mp4BoxIter<'a> {
    bytes: &'a [u8],
    pos: usize,
    limit: usize,
}

fn parse_mp4_box_header(header: &[u8], remaining: u64) -> Option<Mp4BoxInfo> {
    if header.len() < 8 {
        return None;
    }
    let size32 = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
    let (size, header_len) = match size32 {
        0 => (remaining, 8u64),
        1 => {
            if header.len() < 16 {
                return None;
            }
            let ext = u64::from_be_bytes(header[8..16].try_into().ok()?);
            (ext, 16u64)
        }
        n => (u64::from(n), 8u64),
    };
    if size < header_len {
        return None;
    }
    let mut kind = [0u8; 4];
    kind.copy_from_slice(&header[4..8]);
    Some(Mp4BoxInfo {
        kind,
        size,
        header_len,
        truncated: false,
    })
}

impl<'a> Mp4BoxIter<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            pos: 0,
            limit: bytes.len(),
        }
    }

    fn next_info(&mut self) -> Option<Mp4BoxInfo> {
        let start = self.pos;
        if start >= self.limit || start >= self.bytes.len() {
            return None;
        }
        let remaining = (self.limit - start) as u64;
        let mut info = parse_mp4_box_header(&self.bytes[start..self.limit], remaining)?;
        info.truncated = info.size > remaining;
        info.size = info.size.min(remaining);
        self.pos = start.checked_add(usize::try_from(info.size).ok()?)?;
        Some(info)
    }
}

impl<'a> Iterator for Mp4BoxIter<'a> {
    type Item = Mp4Box<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let start = self.pos;
        let info = self.next_info()?;
        let body_start = start.checked_add(info.header_len as usize)?;
        let body_end = start.checked_add(info.size as usize)?;
        if body_end > self.bytes.len() {
            return None;
        }
        Some(Mp4Box {
            kind: &self.bytes[start + 4..start + 8],
            body: &self.bytes[body_start..body_end],
            truncated: info.truncated,
        })
    }
}

pub(super) fn parse_mp4_file(
    path: &Path,
) -> Result<Option<RecordPropertyData>, PropertyExtractFailure> {
    let mut file = open_no_follow(path).map_err(|err| open_failure(&err))?;
    let file_len = file.metadata().map_err(|err| read_failure(&err))?.len();
    let mut pos = 0u64;
    let mut top_level_boxes = 0usize;

    while pos < file_len {
        top_level_boxes += 1;
        if top_level_boxes > MAX_MP4_TOP_LEVEL_BOXES {
            return Err(corrupt_failure(
                "corrupt mp4 container: too many top-level boxes",
            ));
        }
        if file_len - pos < 8 {
            return Err(corrupt_failure(
                "corrupt mp4 container: truncated box header",
            ));
        }
        file.seek(SeekFrom::Start(pos))
            .map_err(|err| read_failure(&err))?;
        let mut header = [0u8; 16];
        file.read_exact(&mut header[..8])
            .map_err(|err| read_failure(&err))?;
        let size32 = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let remaining = file_len - pos;
        let header_bytes = if size32 == 1 {
            if remaining < 16 {
                return Err(corrupt_failure(
                    "corrupt mp4 container: truncated box header",
                ));
            }
            file.read_exact(&mut header[8..16])
                .map_err(|err| read_failure(&err))?;
            16
        } else {
            8
        };
        let Some(info) = parse_mp4_box_header(&header[..header_bytes], remaining) else {
            return Err(corrupt_failure("corrupt mp4 container: invalid box size"));
        };
        if info.size > remaining {
            return Err(corrupt_failure("corrupt mp4 container: invalid box size"));
        }
        if &info.kind == b"moov" {
            let capped = info.size.min(MAX_CONTAINER_READ_BYTES as u64) as usize;
            file.seek(SeekFrom::Start(pos))
                .map_err(|err| read_failure(&err))?;
            let mut buf = vec![0u8; capped];
            file.read_exact(&mut buf)
                .map_err(|err| read_failure(&err))?;
            return Ok(parse_mp4_moov(&buf));
        }
        pos = pos
            .checked_add(info.size)
            .ok_or_else(|| corrupt_failure("corrupt mp4 container: invalid box size"))?;
    }
    Err(corrupt_failure("corrupt mp4 container: missing moov box"))
}

pub(super) fn parse_mp4_moov(bytes: &[u8]) -> Option<RecordPropertyData> {
    let mut out = RecordPropertyData::default();
    let mut walker = Mp4Walker {
        out: &mut out,
        remaining_atoms: MAX_MP4_TOTAL_ATOMS,
    };
    walker.walk(bytes, 0);
    (!out.is_empty()).then_some(out)
}

struct Mp4Walker<'a> {
    out: &'a mut RecordPropertyData,
    remaining_atoms: usize,
}

impl Mp4Walker<'_> {
    fn spend_atom(&mut self) -> bool {
        if self.remaining_atoms == 0 {
            return false;
        }
        self.remaining_atoms -= 1;
        true
    }

    fn walk(&mut self, bytes: &[u8], depth: usize) {
        if depth >= MAX_MP4_BOX_DEPTH {
            return;
        }
        for bx in Mp4BoxIter::new(bytes) {
            if !self.spend_atom() {
                return;
            }
            match bx.kind {
                b"moov" | b"udta" | b"ilst" => self.walk(bx.body, depth + 1),
                b"meta" if bx.body.len() > 4 => self.walk(&bx.body[4..], depth + 1),
                b"trak" => self.walk_trak(bx.body, depth + 1),
                b"mvhd" => parse_mp4_mvhd(bx.body, self.out),
                b"\xa9ART" | b"aART" if self.out.author.is_none() => {
                    self.out.author = self.extract_ilst_text(bx.body);
                }
                b"\xa9gen" | b"keyw" | b"\xa9cmt" if self.out.tags.is_none() => {
                    self.out.tags = self.extract_ilst_text(bx.body);
                }
                _ => {}
            }
        }
    }
    fn walk_trak(&mut self, trak: &[u8], base_depth: usize) {
        let mut dims = None;
        let mut timescale = None;
        let mut sample_delta = None;
        let mut is_video = false;

        let mut stack = vec![(trak, base_depth)];
        let mut atoms_seen = 0usize;
        while let Some((slice, depth)) = stack.pop() {
            if depth >= MAX_MP4_BOX_DEPTH {
                continue;
            }
            for bx in Mp4BoxIter::new(slice) {
                atoms_seen += 1;
                if atoms_seen > MAX_MP4_TRAK_ATOMS || !self.spend_atom() {
                    return;
                }
                match bx.kind {
                    b"mdia" | b"minf" | b"stbl" => stack.push((bx.body, depth + 1)),
                    b"tkhd" => {
                        if let Some(&ver) = bx.body.first() {
                            let off = if ver == 1 { 88 } else { 76 };
                            if let (Some(w), Some(h)) =
                                (read_u32_be(bx.body, off), read_u32_be(bx.body, off + 4))
                            {
                                let px_w = w >> 16;
                                let px_h = h >> 16;
                                if px_w > 0 && px_h > 0 {
                                    dims = Some((px_w, px_h));
                                }
                            }
                        }
                    }
                    b"hdlr" if bx.body.len() >= 12 && &bx.body[8..12] == b"vide" => {
                        is_video = true;
                    }
                    b"mdhd" => {
                        if let Some(&ver) = bx.body.first() {
                            let off = if ver == 1 { 20 } else { 12 };
                            timescale = read_u32_be(bx.body, off).filter(|t| *t > 0);
                        }
                    }
                    b"stts" if bx.body.len() >= 16 => {
                        let entries = read_u32_be(bx.body, 4).unwrap_or(0);
                        if entries >= 1 {
                            sample_delta = read_u32_be(bx.body, 12).filter(|d| *d > 0);
                        }
                    }
                    _ => {}
                }
            }
        }

        if (is_video || sample_delta.is_some()) && self.out.dimensions.is_none() {
            self.out.dimensions = dims;
        }
        if (is_video || self.out.dimensions.is_some())
            && let (Some(ts), Some(delta)) = (timescale, sample_delta)
        {
            let mfps = (u64::from(ts) * 1000 + u64::from(delta) / 2) / u64::from(delta);
            if mfps > 0 && self.out.framerate_mfps.is_none() {
                self.out.framerate_mfps = u32::try_from(mfps).ok();
            }
        }
    }
    fn extract_ilst_text(&mut self, atom: &[u8]) -> Option<String> {
        for bx in Mp4BoxIter::new(atom) {
            if !self.spend_atom() {
                return None;
            }
            if bx.kind == b"data" && !bx.truncated && bx.body.len() > 8 {
                let text = String::from_utf8_lossy(&bx.body[8..]);
                return clean_opt_text(&text);
            }
        }
        None
    }
}

fn parse_mp4_mvhd(body: &[u8], out: &mut RecordPropertyData) {
    let Some(&version) = body.first() else {
        return;
    };
    let (timescale, duration) = if version == 0 && body.len() >= 20 {
        (
            read_u32_be(body, 12).unwrap_or(0),
            u64::from(read_u32_be(body, 16).unwrap_or(0)),
        )
    } else if version == 1 && body.len() >= 32 {
        (
            read_u32_be(body, 20).unwrap_or(0),
            u64::from_be_bytes(body[24..32].try_into().unwrap_or([0; 8])),
        )
    } else {
        return;
    };
    if timescale > 0 && duration > 0 && out.length_ms.is_none() {
        out.length_ms = Some(duration.saturating_mul(1000) / u64::from(timescale));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(size32: u32, kind: &[u8; 4], ext_size: Option<u64>) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&size32.to_be_bytes());
        bytes.extend_from_slice(kind);
        if let Some(ext) = ext_size {
            bytes.extend_from_slice(&ext.to_be_bytes());
        }
        bytes
    }

    #[test]
    fn pure_box_header_handles_zero_extended_and_oversized_sizes() {
        let zero = header(0, b"free", None);
        let info = parse_mp4_box_header(&zero, 100).expect("zero size spans remaining");
        assert_eq!(info.size, 100);
        assert_eq!(info.header_len, 8);

        let ext = header(1, b"moov", Some(24));
        let info = parse_mp4_box_header(&ext, 100).expect("extended size fits");
        assert_eq!(info.size, 24);
        assert_eq!(info.header_len, 16);

        let oversized = header(1, b"moov", Some(u64::MAX));
        let info = parse_mp4_box_header(&oversized, 100).expect("declared size is reported");
        assert_eq!(info.size, u64::MAX);

        let tiny = header(4, b"free", None);
        assert!(parse_mp4_box_header(&tiny, 100).is_none());
        assert!(parse_mp4_box_header(&zero[..4], 100).is_none());
    }

    #[test]
    fn whole_tree_atom_budget_stops_before_late_mvhd() {
        let mut bytes = Vec::new();
        for _ in 0..(MAX_MP4_TOTAL_ATOMS + 8) {
            bytes.extend_from_slice(&8u32.to_be_bytes());
            bytes.extend_from_slice(b"free");
        }
        bytes.extend_from_slice(&28u32.to_be_bytes());
        bytes.extend_from_slice(b"mvhd");
        bytes.extend_from_slice(&[0u8; 12]);
        bytes.extend_from_slice(&1000u32.to_be_bytes());
        bytes.extend_from_slice(&5000u32.to_be_bytes());
        assert_eq!(parse_mp4_moov(&bytes), None);
    }

    #[test]
    fn truncated_moov_still_yields_mvhd_before_the_cap() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&4096u32.to_be_bytes());
        bytes.extend_from_slice(b"moov");
        bytes.extend_from_slice(&28u32.to_be_bytes());
        bytes.extend_from_slice(b"mvhd");
        bytes.extend_from_slice(&[0u8; 12]);
        bytes.extend_from_slice(&1000u32.to_be_bytes());
        bytes.extend_from_slice(&5000u32.to_be_bytes());
        let parsed = parse_mp4_moov(&bytes).expect("mvhd inside a truncated moov is still parsed");
        assert_eq!(parsed.length_ms, Some(5000));
    }

    #[test]
    fn top_level_box_budget_rejects_a_file_before_moov() {
        let mut bytes = Vec::new();
        for _ in 0..(MAX_MP4_TOP_LEVEL_BOXES + 2) {
            bytes.extend_from_slice(&8u32.to_be_bytes());
            bytes.extend_from_slice(b"free");
        }
        bytes.extend_from_slice(&16u32.to_be_bytes());
        bytes.extend_from_slice(b"moov");
        bytes.extend_from_slice(&[0u8; 8]);
        let temp = tempfile::tempdir().expect("temp dir");
        let path = temp.path().join("many-boxes.mp4");
        std::fs::write(&path, &bytes).expect("write fixture");
        let result = parse_mp4_file(&path).expect_err("too many top-level boxes");
        assert!(
            result.message.contains("too many top-level boxes"),
            "{}",
            result.message
        );
    }

    #[test]
    fn ilst_text_extraction_spends_global_atom_budget() {
        let mut art_body = Vec::new();
        for _ in 0..(MAX_MP4_TOTAL_ATOMS + 8) {
            art_body.extend_from_slice(&8u32.to_be_bytes());
            art_body.extend_from_slice(b"free");
        }
        let text = b"Late Author";
        let data_size = (8 + 8 + text.len()) as u32;
        art_body.extend_from_slice(&data_size.to_be_bytes());
        art_body.extend_from_slice(b"data");
        art_body.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0]);
        art_body.extend_from_slice(text);

        let mut bytes = Vec::new();
        let art_size = (8 + art_body.len()) as u32;
        bytes.extend_from_slice(&art_size.to_be_bytes());
        bytes.extend_from_slice(b"\xa9ART");
        bytes.extend_from_slice(&art_body);

        assert_eq!(parse_mp4_moov(&bytes), None);
    }

    #[test]
    fn truncated_ilst_data_leaf_box_is_skipped() {
        let mut art_body = Vec::new();
        art_body.extend_from_slice(&64u32.to_be_bytes());
        art_body.extend_from_slice(b"data");
        art_body.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0]);
        art_body.extend_from_slice(&[b'A', 0xE4, 0xB8]);

        let mut bytes = Vec::new();
        let art_size = (8 + art_body.len()) as u32;
        bytes.extend_from_slice(&art_size.to_be_bytes());
        bytes.extend_from_slice(b"\xa9ART");
        bytes.extend_from_slice(&art_body);

        assert_eq!(parse_mp4_moov(&bytes), None);
    }
}

// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

use super::*;

struct Mp4BoxInfo {
    kind: [u8; 4],
    size: u64,
    header_len: u64,
}

pub(super) struct Mp4Box<'a> {
    pub(super) kind: &'a [u8],
    pub(super) body: &'a [u8],
}

pub(super) struct Mp4BoxIter<'a> {
    bytes: &'a [u8],
    pos: usize,
    limit: usize,
}

impl<'a> Mp4BoxIter<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            pos: 0,
            limit: bytes.len(),
        }
    }

    fn with_limit(bytes: &'a [u8], limit: usize) -> Self {
        Self {
            bytes,
            pos: 0,
            limit,
        }
    }

    fn next_info(&mut self) -> Option<Mp4BoxInfo> {
        let start = self.pos;
        if start
            .checked_add(8)
            .is_none_or(|end| end > self.bytes.len() || end > self.limit)
        {
            return None;
        }
        let size32 = read_u32_be(self.bytes, start)?;
        let remaining = (self.limit - start) as u64;
        let (size, header_len) = match size32 {
            0 => (remaining, 8),
            1 => {
                if start
                    .checked_add(16)
                    .is_none_or(|end| end > self.bytes.len() || end > self.limit)
                {
                    return None;
                }
                let ext = u64::from_be_bytes(self.bytes[start + 8..start + 16].try_into().ok()?);
                (ext, 16)
            }
            n => (u64::from(n), 8),
        };
        if size < header_len || size > remaining {
            return None;
        }
        let mut kind = [0u8; 4];
        kind.copy_from_slice(&self.bytes[start + 4..start + 8]);
        self.pos = start.checked_add(usize::try_from(size).ok()?)?;
        Some(Mp4BoxInfo {
            kind,
            size,
            header_len,
        })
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
        })
    }
}

pub(super) fn parse_mp4_file(
    path: &Path,
) -> Result<Option<RecordPropertyData>, PropertyExtractFailure> {
    let mut file = open_no_follow(path).map_err(|err| open_failure(&err))?;
    let file_len = file.metadata().map_err(|err| read_failure(&err))?.len();
    let mut pos = 0u64;

    while pos < file_len {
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
        let remaining = (file_len - pos) as usize;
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
        let mut iter = Mp4BoxIter::with_limit(&header[..header_bytes], remaining);
        let Some(info) = iter.next_info() else {
            return Err(corrupt_failure("corrupt mp4 container: invalid box size"));
        };
        if &info.kind == b"moov" {
            let capped = info.size.min(MAX_CONTAINER_READ_BYTES as u64) as usize;
            file.seek(SeekFrom::Start(pos))
                .map_err(|err| read_failure(&err))?;
            let mut buf = vec![0u8; capped];
            file.read_exact(&mut buf)
                .map_err(|err| read_failure(&err))?;
            return Ok(parse_mp4_moov(&buf));
        }
        pos += info.size;
    }
    Err(corrupt_failure("corrupt mp4 container: missing moov box"))
}

pub(super) fn parse_mp4_moov(bytes: &[u8]) -> Option<RecordPropertyData> {
    let mut out = RecordPropertyData::default();
    walk_mp4_atoms(bytes, &mut out, 0);
    (!out.is_empty()).then_some(out)
}

fn walk_mp4_atoms(bytes: &[u8], out: &mut RecordPropertyData, depth: usize) {
    if depth >= MAX_MP4_BOX_DEPTH {
        return;
    }
    for bx in Mp4BoxIter::new(bytes) {
        match bx.kind {
            b"moov" | b"udta" | b"ilst" => walk_mp4_atoms(bx.body, out, depth + 1),
            b"meta" if bx.body.len() > 4 => walk_mp4_atoms(&bx.body[4..], out, depth + 1),
            b"trak" => parse_mp4_trak(bx.body, out, depth + 1),
            b"mvhd" => parse_mp4_mvhd(bx.body, out),
            b"\xa9ART" | b"aART" if out.author.is_none() => {
                out.author = extract_mp4_ilst_text(bx.body);
            }
            b"\xa9gen" | b"keyw" | b"\xa9cmt" if out.tags.is_none() => {
                out.tags = extract_mp4_ilst_text(bx.body);
            }
            _ => {}
        }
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

fn parse_mp4_trak(trak: &[u8], out: &mut RecordPropertyData, base_depth: usize) {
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
            if atoms_seen > MAX_MP4_TRAK_ATOMS {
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

    if (is_video || sample_delta.is_some()) && out.dimensions.is_none() {
        out.dimensions = dims;
    }
    if (is_video || out.dimensions.is_some())
        && let (Some(ts), Some(delta)) = (timescale, sample_delta)
    {
        let mfps = (u64::from(ts) * 1000 + u64::from(delta) / 2) / u64::from(delta);
        if mfps > 0 && out.framerate_mfps.is_none() {
            out.framerate_mfps = u32::try_from(mfps).ok();
        }
    }
}

fn extract_mp4_ilst_text(atom: &[u8]) -> Option<String> {
    for bx in Mp4BoxIter::new(atom) {
        if bx.kind == b"data" && bx.body.len() > 8 {
            let text = String::from_utf8_lossy(&bx.body[8..]);
            return clean_opt_text(&text);
        }
    }
    None
}

//! Clean-room parser for VOCALOID3 `.ddi` (Database Index) files.
//!
//! Verified against real `IA.ddi`, `IA_ROCKS.ddi`, and `IA_Alpha_TypeC_trial.ddi`
//! voicebank indices with exact byte-for-byte EOF consumption.

use std::fs;
use std::path::Path;
use v3_core::V3Error;

/// A phonetic group declared inside the `PHG2` sub-chunk of `PHDC`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhonemeGroup {
    pub name: String,
    pub members: Vec<(i32, String)>,
}

/// Parsed phoneme dictionary from the `PHDC` header chunk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhoneticDictionary {
    pub flags: u32,
    pub phonemes: Vec<String>,
    pub groups: Vec<PhonemeGroup>,
}

/// Metadata attached to leaf phonetic unit parts (`ARTp`, `ARTx`, `STAp`, `NATp`, `NRLp`, `NTNp`, `VIBp`).
#[derive(Debug, Clone, PartialEq)]
pub struct UnitPartMeta {
    pub pitch_or_param: f64,
    pub flags_u16: u16,
    pub base_f32: f32,
    pub extra_f32: [f32; 4],
    pub frame_offsets: Vec<u64>,
    pub snd_sample_rate: u32,
    pub snd_channels: u16,
    pub snd_sample_count: u32,
    /// Start offset of raw 16-bit residual/unvoiced PCM samples in `.ddb`.
    pub snd_pcm_offset: u64,
    /// Frame-0 aligned offset of residual PCM in `.ddb` (typically `snd_pcm_offset + 2048` for ARTp).
    pub snd_aligned_offset: u64,
    /// Boundary frame segments `(start_frame, end_frame, aux_start, aux_end)` for `ARTp`/`ARTx`.
    pub segments: Vec<[u32; 4]>,
}

/// A single node in the hierarchical `.ddi` chunk tree.
#[derive(Debug, Clone, PartialEq)]
pub struct DdiChunk {
    pub tag: [u8; 4],
    pub name: String,
    pub ddb_offset: u64,
    pub size: u32,
    pub is_dir: bool,
    pub is_lazy: bool,
    pub part_meta: Option<UnitPartMeta>,
    pub children: Vec<DdiChunk>,
}

impl DdiChunk {
    pub fn tag_str(&self) -> String {
        self.tag
            .iter()
            .map(|&b| if (0x20..=0x7e).contains(&b) { char::from(b) } else { '?' })
            .collect()
    }
}

/// Summary statistics for a parsed `.ddi` database index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DdiStats {
    pub total_chunks: usize,
    pub articulation_parts: usize,
    pub stationary_parts: usize,
    pub note_parts: usize,
    pub vibrato_parts: usize,
    pub timbre_models: usize,
    pub total_frame_refs: usize,
}

/// Complete parsed `.ddi` file.
#[derive(Debug, Clone, PartialEq)]
pub struct DdiFile {
    pub db_version: u32,
    pub signature: String,
    pub dictionary: PhoneticDictionary,
    pub root: DdiChunk,
    pub bytes_consumed: usize,
    pub total_bytes: usize,
}

impl DdiFile {
    /// Load and parse a `.ddi` file from disk.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, V3Error> {
        let data = fs::read(path)?;
        Self::parse(&data)
    }

    /// Parse a `.ddi` byte buffer from byte 0 to EOF.
    pub fn parse(data: &[u8]) -> Result<Self, V3Error> {
        let mut cur = Cursor::new(data);
        let mut dictionary = PhoneticDictionary::default();
        let mut signature = String::new();
        let root = read_chunk(&mut cur, true, 0, &mut dictionary, &mut signature)?;
        Ok(Self {
            db_version: cur.db_version,
            signature,
            dictionary,
            root,
            bytes_consumed: cur.pos,
            total_bytes: data.len(),
        })
    }

    /// Collect node and acoustic frame-reference counts across the entire index tree.
    pub fn stats(&self) -> DdiStats {
        let mut st = DdiStats::default();
        collect_stats(&self.root, &mut st);
        st
    }

    /// Find all unit parts (`ARTp`, `ARTx`, `STAp`, etc.) whose full path matches `query`.
    pub fn find_parts_matching(&self, query: &str) -> Vec<(String, &DdiChunk)> {
        let mut out = Vec::new();
        let mut path = Vec::new();
        find_parts_rec(&self.root, query, &mut path, &mut out);
        out
    }

    /// Return all `STAp` pitch-layer chunks for a stationary phoneme (e.g. `"a"`, `"i"`, `"M"`, `"e"`, `"o"`, `"N\\"`).
    pub fn find_stationary_parts(&self, phoneme: &str) -> Vec<&DdiChunk> {
        let Some(dbv) = self.root.children.iter().find(|c| &c.tag == b"DBV ") else {
            return Vec::new();
        };
        let Some(sta_arr) = dbv.children.iter().find(|c| c.name == "stationary") else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for grp in &sta_arr.children {
            for ph in &grp.children {
                if ph.name == phoneme {
                    for part in &ph.children {
                        if &part.tag == b"STAp"
                            && part
                                .part_meta
                                .as_ref()
                                .is_some_and(|m| !m.frame_offsets.is_empty())
                        {
                            out.push(part);
                        }
                    }
                }
            }
        }
        out
    }

    /// Return all `ARTp`/`ARTx` pitch-layer chunks for a diphone transition `(left -> right)`.
    pub fn find_articulation_parts(&self, left: &str, right: &str) -> Vec<&DdiChunk> {
        let Some(dbv) = self.root.children.iter().find(|c| &c.tag == b"DBV ") else {
            return Vec::new();
        };
        let Some(art_arr) = dbv.children.iter().find(|c| c.name == "articulation") else {
            return Vec::new();
        };
        let Some(left_node) = art_arr.children.iter().find(|c| c.name == left) else {
            return Vec::new();
        };
        let Some(right_node) = left_node.children.iter().find(|c| c.name == right) else {
            return Vec::new();
        };
        right_node
            .children
            .iter()
            .filter(|part| {
                (&part.tag == b"ARTp" || &part.tag == b"ARTx")
                    && part
                        .part_meta
                        .as_ref()
                        .is_some_and(|m| !m.frame_offsets.is_empty())
            })
            .collect()
    }
}

fn collect_stats(node: &DdiChunk, st: &mut DdiStats) {
    st.total_chunks += 1;
    match &node.tag {
        b"ARTp" | b"ARTx" => st.articulation_parts += 1,
        b"STAp" => st.stationary_parts += 1,
        b"NATp" | b"NRLp" | b"NTNp" => st.note_parts += 1,
        b"VIBp" => st.vibrato_parts += 1,
        b"TMM " => st.timbre_models += 1,
        _ => {}
    }
    if let Some(meta) = &node.part_meta {
        st.total_frame_refs += meta.frame_offsets.len();
    }
    for child in &node.children {
        collect_stats(child, st);
    }
}

fn find_parts_rec<'a>(
    node: &'a DdiChunk,
    query: &str,
    path: &mut Vec<String>,
    out: &mut Vec<(String, &'a DdiChunk)>,
) {
    let seg = if node.name.is_empty() {
        node.tag_str().trim().to_string()
    } else {
        node.name.clone()
    };
    path.push(seg);

    if let Some(meta) = &node.part_meta
        && !meta.frame_offsets.is_empty()
    {
        let joined = path.join("/");
        if joined.contains(query) {
            out.push((joined, node));
        }
    }

    for child in &node.children {
        find_parts_rec(child, query, path, out);
    }
    path.pop();
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
    db_version: u32,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            db_version: 2,
        }
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], V3Error> {
        let end = self.pos.checked_add(n).ok_or_else(|| {
            V3Error::InvalidFormat(format!("offset overflow at 0x{:x}", self.pos))
        })?;
        if end > self.data.len() {
            return Err(V3Error::InvalidFormat(format!(
                "unexpected EOF at 0x{:x} (need {} bytes, len 0x{:x})",
                self.pos,
                n,
                self.data.len()
            )));
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn skip(&mut self, n: usize) -> Result<(), V3Error> {
        let _ = self.read_bytes(n)?;
        Ok(())
    }

    fn u16(&mut self) -> Result<u16, V3Error> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, V3Error> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i32(&mut self) -> Result<i32, V3Error> {
        let b = self.read_bytes(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, V3Error> {
        let b = self.read_bytes(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn f32(&mut self) -> Result<f32, V3Error> {
        let b = self.read_bytes(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn f64(&mut self) -> Result<f64, V3Error> {
        let b = self.read_bytes(8)?;
        Ok(f64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn fourcc(&mut self) -> Result<[u8; 4], V3Error> {
        let b = self.read_bytes(4)?;
        Ok([b[0], b[1], b[2], b[3]])
    }

    fn lstr(&mut self) -> Result<String, V3Error> {
        let len = self.i32()?;
        if len <= 0 {
            return Ok(String::new());
        }
        let bytes = self.read_bytes(len as usize)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
}

fn parse_phdc(data: &[u8]) -> Result<PhoneticDictionary, V3Error> {
    let mut cur = Cursor::new(data);
    let tag = cur.fourcc()?;
    if &tag != b"PHDC" {
        return Err(V3Error::InvalidFormat(format!(
            "expected PHDC header, got {:?}",
            tag
        )));
    }
    let _size = cur.u32()?;
    let flags = cur.u32()?;
    let count = cur.u32()? as usize;

    let mut phonemes = Vec::with_capacity(count);
    for _ in 0..count {
        let raw_sym = cur.read_bytes(18)?;
        let nul = raw_sym.iter().position(|&b| b == 0).unwrap_or(raw_sym.len());
        phonemes.push(String::from_utf8_lossy(&raw_sym[..nul]).into_owned());
        // Skip id/flags + has_env1 + has_env2 + trailing byte (4 + 4 + 4 + 1 = 13 bytes)
        cur.skip(13)?;
    }

    // Parse PHG2 groups if present (bit 2 in flags, or scan within PHDC slice)
    let mut groups = Vec::new();
    if let Some(rel) = find_subslice(&data[cur.pos..], b"PHG2") {
        cur.pos += rel;
        let _phg2 = cur.fourcc()?;
        let _phg2_size = cur.u32()?;
        let num_groups = cur.u32()? as usize;
        for _ in 0..num_groups {
            let group_name = cur.lstr()?;
            let member_count = cur.u32()? as usize;
            let mut members = Vec::with_capacity(member_count);
            for _ in 0..member_count {
                let ph_id = cur.i32()?;
                let sym = cur.lstr()?;
                members.push((ph_id, sym));
            }
            let gflags = cur.u32()?;
            if (gflags & 1) != 0 {
                // Skip embedded ENV chunk (8-byte header + size)
                let env_start = cur.pos;
                let _etag = cur.fourcc()?;
                let esize = cur.u32()? as usize;
                cur.pos = env_start + esize;
            }
            groups.push(PhonemeGroup {
                name: group_name,
                members,
            });
        }
    }

    Ok(PhoneticDictionary {
        flags,
        phonemes,
        groups,
    })
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn read_chunk(
    cur: &mut Cursor<'_>,
    is_ddi: bool,
    depth: usize,
    dictionary: &mut PhoneticDictionary,
    signature: &mut String,
) -> Result<DdiChunk, V3Error> {
    let start_pos = cur.pos;
    let ddb_offset = if is_ddi { cur.u64()? } else { 0 };
    let tag = cur.fourcc()?;
    let size = cur.u32()?;

    // Leaf chunks (direct CChunk subclasses, not CChunkArray containers)
    if matches!(
        &tag,
        b"PHDC"
            | b"PHG2"
            | b"ENV "
            | b"FRM "
            | b"FRM2"
            | b"SND "
            | b"RESO"
            | b"SMS2"
            | b"GEN "
            | b"GTRK"
            | b"RGN "
            | b"CODB"
            | b"HMM "
            | b"VIs "
    ) {
        if !is_ddi {
            let end = start_pos + (size as usize);
            if &tag == b"PHDC" && end <= cur.data.len() {
                *dictionary = parse_phdc(&cur.data[start_pos..end])?;
            }
            cur.pos = end;
            return Ok(DdiChunk {
                tag,
                name: String::new(),
                ddb_offset,
                size,
                is_dir: false,
                is_lazy: false,
                part_meta: None,
                children: Vec::new(),
            });
        }

        let mut children = Vec::new();
        match &tag {
            b"VIs " => {
                let flags = cur.u32()?;
                for (bit, sz) in [
                    (0x0001, 4),
                    (0x0002, 1),
                    (0x0004, 8),
                    (0x0008, 8),
                    (0x0010, 4),
                    (0x0020, 4),
                    (0x0040, 4),
                    (0x0080, 4),
                    (0x0100, 4),
                    (0x0200, 4),
                    (0x0400, 4),
                    (0x0800, 4),
                    (0x1000, 4),
                ] {
                    if (flags & bit) != 0 {
                        cur.skip(sz)?;
                    }
                }
                if (flags & 0x2000) != 0 {
                    children.push(read_chunk(cur, true, depth + 1, dictionary, signature)?);
                }
            }
            b"ENV " => {
                let _eflags = cur.u32()?;
                let elen = cur.u32()? as usize;
                cur.skip(12 + elen)?;
            }
            _ => {
                return Err(V3Error::InvalidFormat(format!(
                    "unhandled DDI leaf chunk {:?} at 0x{:x}",
                    tag, start_pos
                )));
            }
        }

        let name = if depth == 0 {
            String::new()
        } else {
            cur.lstr()?
        };
        return Ok(DdiChunk {
            tag,
            name,
            ddb_offset,
            size,
            is_dir: false,
            is_lazy: false,
            part_meta: None,
            children,
        });
    }

    // Container chunks (CChunkArray subclasses)
    let is_dir = cur.u32()? != 0;
    let is_lazy = cur.u32()? != 0;
    let mut part_meta: Option<UnitPartMeta> = None;

    match &tag {
        b"DBSe" | b"DBS " => {
            cur.db_version = cur.u32()?;
            // Embedded PHDC uses non-DDI (8-byte) header
            let _phdc = read_chunk(cur, false, depth + 1, dictionary, signature)?;
            let sig_bytes = cur.read_bytes(260)?;
            let nul = sig_bytes
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(sig_bytes.len());
            *signature = String::from_utf8_lossy(&sig_bytes[..nul]).into_owned();
        }
        b"ART " => {
            let _art_id = cur.u32()?;
        }
        b"ARTu" => {
            cur.skip(20)?; // 5 * u32
        }
        b"STAu" => {
            cur.skip(12)?; // 3 * u32
        }
        b"NATu" | b"NRLu" | b"NTNu" | b"VIBu" => {
            let _phu_id = cur.u32()?;
        }
        b"ARTp" | b"ARTx" | b"NATp" | b"NRLp" | b"NTNp" | b"STAp" | b"VIBp" => {
            let pitch_or_param = cur.f64()?;
            let flags_u16 = cur.u16()?;
            let base_f32 = cur.f32()?;
            let extra_f32 = [cur.f32()?, cur.f32()?, cur.f32()?, cur.f32()?];
            if &tag == b"STAp" {
                let _ = cur.u32()?;
            } else if &tag == b"NTNp" {
                cur.skip(12)?;
            } else if &tag == b"VIBp" {
                let vflags = cur.u32()?;
                for bit in [1u32, 2, 4, 8] {
                    if (vflags & bit) != 0 {
                        let _ = cur.u32()?;
                    }
                }
                let _vis = read_chunk(cur, true, depth + 1, dictionary, signature)?;
            }
            part_meta = Some(UnitPartMeta {
                pitch_or_param,
                flags_u16,
                base_f32,
                extra_f32,
                frame_offsets: Vec::new(),
                snd_sample_rate: 0,
                snd_channels: 0,
                snd_sample_count: 0,
                snd_pcm_offset: 0,
                snd_aligned_offset: 0,
                segments: Vec::new(),
            });
        }
        b"TMM " => {
            let _ = cur.u32()?;
        }
        b"TMF " => {
            cur.skip(8)?;
            let _frm = read_chunk(cur, true, depth + 1, dictionary, signature)?;
        }
        b"DBV " | b"ARR " | b"STA " | b"NAT " | b"NRL " | b"NTN " | b"VIB " | b"TDB " => {}
        _ => {
            return Err(V3Error::InvalidFormat(format!(
                "unknown DDI container chunk {:?} at 0x{:x}",
                tag, start_pos
            )));
        }
    }

    let child_count = cur.u32()? as usize;
    let mut children = Vec::with_capacity(child_count);
    if is_lazy {
        for _ in 0..child_count {
            let c_off = cur.u64()?;
            let c_tag = cur.fourcc()?;
            let c_sz = cur.u32()?;
            let c_name = cur.lstr()?;
            children.push(DdiChunk {
                tag: c_tag,
                name: c_name,
                ddb_offset: c_off,
                size: c_sz,
                is_dir: false,
                is_lazy: true,
                part_meta: None,
                children: Vec::new(),
            });
        }
    } else {
        for _ in 0..child_count {
            children.push(read_chunk(cur, true, depth + 1, dictionary, signature)?);
        }
    }

    // Post-children metadata (vfunc4) carrying `.ddb` frame & residual PCM offsets!
    match &tag {
        b"ARTp" | b"ARTx" => {
            if cur.db_version > 2 {
                let n_frames = cur.u32()? as usize;
                let mut frame_offsets = Vec::with_capacity(n_frames);
                for _ in 0..n_frames {
                    frame_offsets.push(cur.u64()?);
                }
                let snd_sr = cur.u32()?;
                let snd_ch = cur.u16()?;
                let snd_samples = cur.u32()?;
                let snd_pcm_off = cur.u64()?;
                let snd_aligned_off = cur.u64()?;
                let n_segs = cur.u32()? as usize;
                let mut segments = Vec::with_capacity(n_segs);
                for _ in 0..n_segs {
                    segments.push([cur.u32()?, cur.u32()?, cur.u32()?, cur.u32()?]);
                }
                if let Some(meta) = part_meta.as_mut() {
                    meta.frame_offsets = frame_offsets;
                    meta.snd_sample_rate = snd_sr;
                    meta.snd_channels = snd_ch;
                    meta.snd_sample_count = snd_samples;
                    meta.snd_pcm_offset = snd_pcm_off;
                    meta.snd_aligned_offset = snd_aligned_off;
                    meta.segments = segments;
                }
            } else {
                let _ = cur.u32()?;
                let n_frames = cur.u32()? as usize;
                let mut frame_offsets = Vec::with_capacity(n_frames);
                for _ in 0..n_frames {
                    frame_offsets.push(cur.u64()?);
                }
                let snd_sr = cur.u32()?;
                let snd_ch = cur.u16()?;
                let snd_samples = cur.u32()?;
                let snd_aligned_off = cur.u64()?;
                cur.skip(16)?;
                if &tag == b"ARTx" {
                    cur.skip(8)?;
                }
                if let Some(meta) = part_meta.as_mut() {
                    meta.frame_offsets = frame_offsets;
                    meta.snd_sample_rate = snd_sr;
                    meta.snd_channels = snd_ch;
                    meta.snd_sample_count = snd_samples;
                    meta.snd_pcm_offset = snd_aligned_off;
                    meta.snd_aligned_offset = snd_aligned_off;
                }
            }
        }
        b"STAp" | b"NATp" | b"NRLp" | b"NTNp" | b"VIBp" => {
            let _ = cur.u32()?;
            let n_frames = cur.u32()? as usize;
            let mut frame_offsets = Vec::with_capacity(n_frames);
            for _ in 0..n_frames {
                frame_offsets.push(cur.u64()?);
            }
            let snd_sr = cur.u32()?;
            let snd_ch = cur.u16()?;
            let snd_samples = cur.u32()?;
            let snd_pcm_off = cur.u64()?;
            cur.skip(16)?;
            if let Some(meta) = part_meta.as_mut() {
                meta.frame_offsets = frame_offsets;
                meta.snd_sample_rate = snd_sr;
                meta.snd_channels = snd_ch;
                meta.snd_sample_count = snd_samples;
                meta.snd_pcm_offset = snd_pcm_off;
                meta.snd_aligned_offset = snd_pcm_off;
            }
        }
        _ => {}
    }

    // Trailing name (vfunc5) omitted only on root chunk at EOF
    let name = if depth == 0 && cur.pos >= cur.data.len() {
        String::new()
    } else {
        cur.lstr()?
    };

    Ok(DdiChunk {
        tag,
        name,
        ddb_offset,
        size,
        is_dir,
        is_lazy,
        part_meta,
        children,
    })
}

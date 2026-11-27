//! Clean-room VSQ3/VSQ4 sequence representation and XML codec.
//!
//! Replaces the project-loading responsibilities of Yamaha `Vsq3.dll` + `xerces-c_3_1.dll`.

use std::fs;
use std::path::Path;
use v3_core::{ControlPoint, NoteEvent, TempoEvent, Tick, TimeSignature, V3Error};

/// Detected VSQX schema dialect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VsqxVersion {
    Vsq3,
    Vsq4,
}

/// Singer entry from the `<vVoiceTable>` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceEntry {
    pub bank_select: u8,
    pub program_change: u8,
    pub comp_id: String,
    pub name: String,
}

/// A single vocal musical part inside a VS track.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MusicalPart {
    pub pos_tick: Tick,
    pub play_time: Tick,
    pub name: String,
    pub notes: Vec<NoteEvent>,
    pub controls: Vec<ControlPoint>,
}

/// A vocal track containing one or more musical parts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VsTrack {
    pub track_no: u32,
    pub name: String,
    pub parts: Vec<MusicalPart>,
}

/// Parsed VOCALOID3/4 sequence project.
#[derive(Debug, Clone, PartialEq)]
pub struct VsqxProject {
    pub version: VsqxVersion,
    pub resolution: u32,
    pub pre_measure: u32,
    pub voices: Vec<VoiceEntry>,
    pub tempos: Vec<TempoEvent>,
    pub time_signatures: Vec<TimeSignature>,
    pub tracks: Vec<VsTrack>,
}

/// Lightweight structural summary returned by [`inspect_vsqx_file`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VsqxSummary {
    pub version: VsqxVersion,
    pub byte_len: usize,
    pub has_master_track: bool,
    pub vs_track_tags: usize,
    pub musical_part_tags: usize,
    pub note_tags: usize,
}

/// Inspect a `.vsqx` file without requiring a full XML DOM implementation yet.
///
/// Phase 1 replaces this with a strict XML parser validated against `vsq3.xsd`/`vsq4.xsd`.
pub fn inspect_vsqx_file(path: impl AsRef<Path>) -> Result<VsqxSummary, V3Error> {
    let raw = fs::read_to_string(path)?;
    let version = if raw.contains("<vsq4") {
        VsqxVersion::Vsq4
    } else if raw.contains("<vsq3") {
        VsqxVersion::Vsq3
    } else {
        return Err(V3Error::InvalidFormat(
            "expected <vsq3> or <vsq4> root element".into(),
        ));
    };

    let (part_tag, note_tag) = match version {
        VsqxVersion::Vsq3 => ("<musicalPart>", "<note>"),
        VsqxVersion::Vsq4 => ("<vsPart>", "<note>"),
    };

    Ok(VsqxSummary {
        version,
        byte_len: raw.len(),
        has_master_track: raw.contains("<masterTrack>"),
        vs_track_tags: raw.matches("<vsTrack>").count(),
        musical_part_tags: raw.matches(part_tag).count(),
        note_tags: raw.matches(note_tag).count(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_vsq3_root() {
        let dir = std::env::temp_dir();
        let path = dir.join("v3_vsqx_smoke.vsqx");
        fs::write(
            &path,
            "<vsq3><masterTrack></masterTrack><vsTrack><musicalPart><note></note></musicalPart></vsTrack></vsq3>",
        )
        .unwrap();
        let summary = inspect_vsqx_file(&path).unwrap();
        let _ = fs::remove_file(&path);
        assert_eq!(summary.version, VsqxVersion::Vsq3);
        assert_eq!(summary.vs_track_tags, 1);
        assert_eq!(summary.musical_part_tags, 1);
        assert_eq!(summary.note_tags, 1);
    }
}

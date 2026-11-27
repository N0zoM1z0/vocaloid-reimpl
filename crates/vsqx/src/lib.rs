//! Clean-room VSQ3/VSQ4 sequence representation and XML codec.
//!
//! Replaces the project-loading responsibilities of Yamaha `Vsq3.dll` + `xerces-c_3_1.dll`.

pub mod xml;

use std::fs;
use std::path::Path;
use v3_core::{
    ControlKind, ControlPoint, DEFAULT_TICKS_PER_BEAT, MidiNote, NoteEvent, NoteStyle, TempoEvent,
    Tick, TimeSignature, V3Error,
};
use xml::{XmlElement, parse_xml};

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

/// Mixer strip for a vocal track (`<vsUnit>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VsMixerUnit {
    pub track_no: u32,
    pub in_gain: i32,
    pub pan: u8, // 0 = hard left, 64 = center, 127 = hard right
    pub vol: i32,
    pub mute: bool,
    pub solo: bool,
}

/// Singer switch event inside a musical part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SingerEvent {
    pub tick: Tick,
    pub bank_select: u8,
    pub program_change: u8,
}

/// A single vocal musical part inside a VS track.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MusicalPart {
    pub pos_tick: Tick,
    pub play_time: Tick,
    pub name: String,
    pub singers: Vec<SingerEvent>,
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
    pub seq_name: String,
    pub resolution: u32,
    pub pre_measure: u32,
    pub voices: Vec<VoiceEntry>,
    pub mixer_units: Vec<VsMixerUnit>,
    pub tempos: Vec<TempoEvent>,
    pub time_signatures: Vec<TimeSignature>,
    pub tracks: Vec<VsTrack>,
}

impl VsqxProject {
    /// Load and parse a `.vsqx` file (VSQ3 or VSQ4) from disk.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, V3Error> {
        let raw = fs::read_to_string(path)?;
        Self::parse_str(&raw)
    }

    /// Parse a VSQ3 or VSQ4 XML document string.
    pub fn parse_str(input: &str) -> Result<Self, V3Error> {
        let root = parse_xml(input)?;
        let version = match root.name.as_str() {
            "vsq3" => VsqxVersion::Vsq3,
            "vsq4" => VsqxVersion::Vsq4,
            other => {
                return Err(V3Error::InvalidFormat(format!(
                    "expected <vsq3> or <vsq4> root element, got <{other}>"
                )));
            }
        };

        let mut voices = Vec::new();
        if let Some(vt) = root.child("vVoiceTable") {
            for v in vt.children_named("vVoice") {
                voices.push(VoiceEntry {
                    bank_select: parse_u8(v.child_text_any(&["vBS", "bs"])).unwrap_or(0),
                    program_change: parse_u8(v.child_text_any(&["vPC", "pc"])).unwrap_or(0),
                    comp_id: v
                        .child_text_any(&["compID", "id"])
                        .unwrap_or("")
                        .to_string(),
                    name: v
                        .child_text_any(&["vVoiceName", "name"])
                        .unwrap_or("")
                        .to_string(),
                });
            }
        }

        let mut mixer_units = Vec::new();
        if let Some(mx) = root.child("mixer") {
            for u in mx.children_named("vsUnit") {
                mixer_units.push(VsMixerUnit {
                    track_no: parse_u32(u.child_text_any(&["vsTrackNo", "tNo"])).unwrap_or(0),
                    in_gain: parse_i32(u.child_text_any(&["inGain", "iGin"])).unwrap_or(0),
                    pan: parse_u8(u.child_text("pan")).unwrap_or(64),
                    vol: parse_i32(u.child_text("vol")).unwrap_or(0),
                    mute: parse_i32(u.child_text("mute")).unwrap_or(0) != 0,
                    solo: parse_i32(u.child_text("solo")).unwrap_or(0) != 0,
                });
            }
        }

        let mut seq_name = String::new();
        let mut resolution = DEFAULT_TICKS_PER_BEAT;
        let mut pre_measure = 1u32;
        let mut tempos = Vec::new();
        let mut time_signatures = Vec::new();

        if let Some(mt) = root.child("masterTrack") {
            seq_name = mt.child_text("seqName").unwrap_or("").to_string();
            resolution = parse_u32(mt.child_text("resolution")).unwrap_or(DEFAULT_TICKS_PER_BEAT);
            pre_measure = parse_u32(mt.child_text("preMeasure")).unwrap_or(1);

            for ts in mt.children_named("timeSig") {
                time_signatures.push(TimeSignature {
                    bar: parse_u32(ts.child_text_any(&["posMes", "m"])).unwrap_or(0),
                    numerator: parse_u8(ts.child_text_any(&["nume", "nu"])).unwrap_or(4),
                    denominator: parse_u8(ts.child_text_any(&["denomi", "de"])).unwrap_or(4),
                });
            }

            for tp in mt.children_named("tempo") {
                let tick = parse_i64(tp.child_text_any(&["posTick", "t"])).unwrap_or(0);
                // VSQX stores BPM scaled by 100 (e.g., 12000 = 120.00 BPM).
                let raw_bpm = parse_f64(tp.child_text_any(&["bpm", "v"])).unwrap_or(12000.0);
                tempos.push(TempoEvent {
                    tick,
                    bpm: raw_bpm / 100.0,
                });
            }
        }

        if tempos.is_empty() {
            tempos.push(TempoEvent {
                tick: 0,
                bpm: 120.0,
            });
        }
        tempos.sort_by_key(|t| t.tick);

        let mut tracks = Vec::new();
        for tr in root.children_named("vsTrack") {
            let track_no = parse_u32(tr.child_text_any(&["vsTrackNo", "tNo"])).unwrap_or(0);
            let name = tr
                .child_text_any(&["trackName", "name"])
                .unwrap_or("")
                .to_string();
            let part_tag = match version {
                VsqxVersion::Vsq3 => "musicalPart",
                VsqxVersion::Vsq4 => "vsPart",
            };
            let mut parts = Vec::new();
            for p in tr.children_named(part_tag) {
                parts.push(parse_musical_part(p));
            }
            tracks.push(VsTrack {
                track_no,
                name,
                parts,
            });
        }

        Ok(Self {
            version,
            seq_name,
            resolution,
            pre_measure,
            voices,
            mixer_units,
            tempos,
            time_signatures,
            tracks,
        })
    }

    pub fn total_parts(&self) -> usize {
        self.tracks.iter().map(|t| t.parts.len()).sum()
    }

    pub fn total_notes(&self) -> usize {
        self.tracks
            .iter()
            .flat_map(|t| t.parts.iter())
            .map(|p| p.notes.len())
            .sum()
    }

    pub fn total_controls(&self) -> usize {
        self.tracks
            .iter()
            .flat_map(|t| t.parts.iter())
            .map(|p| p.controls.len())
            .sum()
    }
}

fn parse_musical_part(el: &XmlElement) -> MusicalPart {
    let pos_tick = parse_i64(el.child_text_any(&["posTick", "t"])).unwrap_or(0);
    let play_time = parse_i64(el.child_text("playTime")).unwrap_or(0);
    let name = el
        .child_text_any(&["partName", "name"])
        .unwrap_or("")
        .to_string();

    let mut singers = Vec::new();
    for s in el.children_named("singer") {
        singers.push(SingerEvent {
            tick: parse_i64(s.child_text_any(&["posTick", "t"])).unwrap_or(0),
            bank_select: parse_u8(s.child_text_any(&["vBS", "bs"])).unwrap_or(0),
            program_change: parse_u8(s.child_text_any(&["vPC", "pc"])).unwrap_or(0),
        });
    }

    let mut controls = Vec::new();
    // VSQ3 uses <mCtrl><posTick>..<attr id="DYN">..</mCtrl>
    for mc in el.children_named("mCtrl") {
        let tick = parse_i64(mc.child_text("posTick")).unwrap_or(0);
        if let Some(attr) = mc.child("attr")
            && let Some(kind) = attr.attr("id").and_then(parse_control_kind)
            && let Ok(val) = attr.text.parse::<i32>()
        {
            controls.push(ControlPoint {
                tick,
                kind,
                value: val,
            });
        }
    }
    // VSQ4 uses <cc><t>..</t><v id="D">..</v></cc>
    for cc in el.children_named("cc") {
        let tick = parse_i64(cc.child_text("t")).unwrap_or(0);
        if let Some(v) = cc.child("v")
            && let Some(kind) = v.attr("id").and_then(parse_control_kind)
            && let Ok(val) = v.text.parse::<i32>()
        {
            controls.push(ControlPoint {
                tick,
                kind,
                value: val,
            });
        }
    }
    controls.sort_by_key(|c| c.tick);

    let mut notes = Vec::new();
    for n in el.children_named("note") {
        let tick = parse_i64(n.child_text_any(&["posTick", "t"])).unwrap_or(0);
        let duration = parse_i64(n.child_text_any(&["durTick", "dur"])).unwrap_or(0);
        let note_num = parse_u8(n.child_text_any(&["noteNum", "n"])).unwrap_or(60);
        let velocity = parse_u8(n.child_text_any(&["velocity", "v"])).unwrap_or(64);
        let lyric = n.child_text_any(&["lyric", "y"]).unwrap_or("").to_string();
        let ph_el = n.child("phnms").or_else(|| n.child("p"));
        let phonemes = ph_el.map(|e| e.text.clone()).unwrap_or_default();
        let phoneme_locked = ph_el.and_then(|e| e.attr("lock")) == Some("1");
        let style = n
            .child("noteStyle")
            .or_else(|| n.child("nStyle"))
            .map(parse_note_style)
            .unwrap_or_default();
        notes.push(NoteEvent {
            tick,
            duration,
            note: MidiNote(note_num),
            velocity,
            lyric,
            phonemes,
            phoneme_locked,
            style,
        });
    }
    notes.sort_by_key(|n| n.tick);

    MusicalPart {
        pos_tick,
        play_time,
        name,
        singers,
        notes,
        controls,
    }
}

fn parse_note_style(el: &XmlElement) -> NoteStyle {
    let mut st = NoteStyle::default();
    for attr in el.children_named("attr").chain(el.children_named("v")) {
        let Some(id) = attr.attr("id") else {
            continue;
        };
        let Ok(val) = attr.text.trim().parse::<u8>() else {
            continue;
        };
        match id {
            "accent" => st.accent = val,
            "decay" => st.decay = val,
            "opening" => st.opening = val,
            "bendDep" => st.bend_dep = val.min(100),
            "bendLen" => st.bend_len = val.min(100),
            "risePort" => st.rise_port = val != 0,
            "fallPort" => st.fall_port = val != 0,
            "vibLen" => st.vib_len = val,
            "vibType" => st.vib_type = val,
            _ => {}
        }
    }
    for seq in el.children_named("seqAttr") {
        let Some(id) = seq.attr("id") else {
            continue;
        };
        let mut pts = Vec::new();
        for elem in seq.children_named("elem") {
            let pos = parse_u32(elem.child_text("posNrm")).unwrap_or(0);
            let val = parse_u8(elem.child_text("elv")).unwrap_or(64);
            pts.push((pos, val));
        }
        pts.sort_by_key(|&(p, _)| p);
        match id {
            "vibDep" => st.vib_dep = pts,
            "vibRate" => st.vib_rate = pts,
            _ => {}
        }
    }
    st
}

fn parse_control_kind(id: &str) -> Option<ControlKind> {
    match id {
        "DYN" | "D" => Some(ControlKind::Dyn),
        "BRE" | "B" => Some(ControlKind::Bre),
        "BRI" | "R" => Some(ControlKind::Bri),
        "CLE" | "C" => Some(ControlKind::Cle),
        "OPE" | "O" => Some(ControlKind::Ope),
        "GEN" | "G" => Some(ControlKind::Gen),
        "POR" | "T" => Some(ControlKind::Por),
        "PBS" | "S" => Some(ControlKind::Pbs),
        "PIT" | "P" => Some(ControlKind::Pit),
        _ => None,
    }
}

fn parse_u8(s: Option<&str>) -> Option<u8> {
    s?.trim().parse::<u8>().ok()
}

fn parse_u32(s: Option<&str>) -> Option<u32> {
    s?.trim().parse::<u32>().ok()
}

fn parse_i32(s: Option<&str>) -> Option<i32> {
    s?.trim().parse::<i32>().ok()
}

fn parse_i64(s: Option<&str>) -> Option<i64> {
    s?.trim().parse::<i64>().ok()
}

fn parse_f64(s: Option<&str>) -> Option<f64> {
    s?.trim().parse::<f64>().ok()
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

/// Inspect a `.vsqx` file using the full XML parser.
pub fn inspect_vsqx_file(path: impl AsRef<Path>) -> Result<VsqxSummary, V3Error> {
    let raw = fs::read_to_string(path)?;
    let proj = VsqxProject::parse_str(&raw)?;
    Ok(VsqxSummary {
        version: proj.version,
        byte_len: raw.len(),
        has_master_track: !proj.tempos.is_empty(),
        vs_track_tags: proj.tracks.len(),
        musical_part_tags: proj.total_parts(),
        note_tags: proj.total_notes(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vsq3_notes_tempos_and_controls() {
        let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
        <vsq3>
          <vVoiceTable>
            <vVoice><vBS>0</vBS><vPC>0</vPC><compID><![CDATA[BLRGDDR4M3WM2LC6]]></compID><vVoiceName><![CDATA[IA]]></vVoiceName></vVoice>
          </vVoiceTable>
          <masterTrack>
            <seqName><![CDATA[Test Song]]></seqName>
            <resolution>480</resolution>
            <preMeasure>1</preMeasure>
            <tempo><posTick>0</posTick><bpm>12800</bpm></tempo>
          </masterTrack>
          <vsTrack>
            <vsTrackNo>0</vsTrackNo>
            <trackName><![CDATA[Lead]]></trackName>
            <musicalPart>
              <posTick>1920</posTick>
              <playTime>960</playTime>
              <partName><![CDATA[Verse]]></partName>
              <mCtrl><posTick>0</posTick><attr id="DYN">80</attr></mCtrl>
              <mCtrl><posTick>240</posTick><attr id="PIT">1024</attr></mCtrl>
              <note><posTick>0</posTick><durTick>480</durTick><noteNum>64</noteNum><velocity>70</velocity><lyric><![CDATA[ら]]></lyric><phnms lock="1"><![CDATA[4 a]]></phnms></note>
            </musicalPart>
          </vsTrack>
        </vsq3>"#;

        let proj = VsqxProject::parse_str(doc).unwrap();
        assert_eq!(proj.version, VsqxVersion::Vsq3);
        assert_eq!(proj.seq_name, "Test Song");
        assert!((proj.tempos[0].bpm - 128.0).abs() < 1e-6);
        assert_eq!(proj.voices[0].name, "IA");
        assert_eq!(proj.tracks.len(), 1);
        let part = &proj.tracks[0].parts[0];
        assert_eq!(part.pos_tick, 1920);
        assert_eq!(part.notes.len(), 1);
        assert_eq!(part.notes[0].phonemes, "4 a");
        assert!(part.notes[0].phoneme_locked);
        assert_eq!(part.controls.len(), 2);
        assert_eq!(part.controls[0].kind, ControlKind::Dyn);
        assert_eq!(part.controls[1].kind, ControlKind::Pit);
    }
}

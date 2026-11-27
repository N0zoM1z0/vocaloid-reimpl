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

    /// Serialize this project as a clean, VOCALOID3 Editor-compatible VSQ3 XML document (`<vsq3>`).
    pub fn to_vsq3_xml(&self) -> String {
        use std::fmt::Write;

        let mut out = String::with_capacity(4096);
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\"?>\n");
        out.push_str(
            "<vsq3 xmlns=\"http://www.yamaha.co.jp/vocaloid/schema/vsq3/\" \
             xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
             xsi:schemaLocation=\"http://www.yamaha.co.jp/vocaloid/schema/vsq3/ vsq3.xsd\">\n",
        );
        out.push_str("  <vender><![CDATA[Yamaha corporation]]></vender>\n");
        out.push_str("  <version><![CDATA[3.0.0.11]]></version>\n");

        // <vVoiceTable>
        out.push_str("  <vVoiceTable>\n");
        if self.voices.is_empty() {
            out.push_str("    <vVoice>\n");
            out.push_str("      <vBS>0</vBS>\n");
            out.push_str("      <vPC>0</vPC>\n");
            out.push_str("      <compID><![CDATA[BDREB7P2KTWKYDC5]]></compID>\n");
            out.push_str("      <vVoiceName><![CDATA[IA_ROCKS]]></vVoiceName>\n");
            out.push_str("      <vVoiceParam><bre>0</bre><bri>0</bri><cle>0</cle><gen>0</gen><ope>0</ope></vVoiceParam>\n");
            out.push_str("    </vVoice>\n");
        } else {
            for v in &self.voices {
                out.push_str("    <vVoice>\n");
                let _ = writeln!(out, "      <vBS>{}</vBS>", v.bank_select);
                let _ = writeln!(out, "      <vPC>{}</vPC>", v.program_change);
                let _ = writeln!(out, "      <compID>{}</compID>", wrap_cdata(&v.comp_id));
                let _ = writeln!(out, "      <vVoiceName>{}</vVoiceName>", wrap_cdata(&v.name));
                out.push_str("      <vVoiceParam><bre>0</bre><bri>0</bri><cle>0</cle><gen>0</gen><ope>0</ope></vVoiceParam>\n");
                out.push_str("    </vVoice>\n");
            }
        }
        out.push_str("  </vVoiceTable>\n");

        // <mixer>
        out.push_str("  <mixer>\n");
        out.push_str("    <masterUnit><outDev>0</outDev><retLevel>0</retLevel><vol>0</vol></masterUnit>\n");
        if self.mixer_units.is_empty() {
            for tr in &self.tracks {
                let _ = writeln!(
                    out,
                    "    <vsUnit><vsTrackNo>{}</vsTrackNo><inGain>0</inGain><sendLevel>-898</sendLevel><sendEnable>0</sendEnable><mute>0</mute><solo>0</solo><pan>64</pan><vol>0</vol></vsUnit>",
                    tr.track_no
                );
            }
        } else {
            for u in &self.mixer_units {
                let _ = writeln!(
                    out,
                    "    <vsUnit><vsTrackNo>{}</vsTrackNo><inGain>{}</inGain><sendLevel>-898</sendLevel><sendEnable>0</sendEnable><mute>{}</mute><solo>{}</solo><pan>{}</pan><vol>{}</vol></vsUnit>",
                    u.track_no,
                    u.in_gain,
                    i32::from(u.mute),
                    i32::from(u.solo),
                    u.pan,
                    u.vol
                );
            }
        }
        out.push_str("    <seUnit><inGain>0</inGain><sendLevel>-898</sendLevel><sendEnable>0</sendEnable><mute>0</mute><solo>0</solo><pan>64</pan><vol>0</vol></seUnit>\n");
        out.push_str("    <karaokeUnit><inGain>0</inGain><mute>0</mute><solo>0</solo><vol>-129</vol></karaokeUnit>\n");
        out.push_str("  </mixer>\n");

        // <masterTrack>
        out.push_str("  <masterTrack>\n");
        let _ = writeln!(out, "    <seqName>{}</seqName>", wrap_cdata(&self.seq_name));
        out.push_str("    <comment><![CDATA[Exported by vocaloid-reimpl]]></comment>\n");
        let _ = writeln!(out, "    <resolution>{}</resolution>", self.resolution);
        let _ = writeln!(out, "    <preMeasure>{}</preMeasure>", self.pre_measure);
        if self.time_signatures.is_empty() {
            out.push_str("    <timeSig><posMes>0</posMes><nume>4</nume><denomi>4</denomi></timeSig>\n");
        } else {
            for ts in &self.time_signatures {
                let _ = writeln!(
                    out,
                    "    <timeSig><posMes>{}</posMes><nume>{}</nume><denomi>{}</denomi></timeSig>",
                    ts.bar, ts.numerator, ts.denominator
                );
            }
        }
        if self.tempos.is_empty() {
            out.push_str("    <tempo><posTick>0</posTick><bpm>12000</bpm></tempo>\n");
        } else {
            for tp in &self.tempos {
                let _ = writeln!(
                    out,
                    "    <tempo><posTick>{}</posTick><bpm>{}</bpm></tempo>",
                    tp.tick,
                    (tp.bpm * 100.0).round() as i64
                );
            }
        }
        out.push_str("  </masterTrack>\n");

        // <vsTrack>
        for tr in &self.tracks {
            out.push_str("  <vsTrack>\n");
            let _ = writeln!(out, "    <vsTrackNo>{}</vsTrackNo>", tr.track_no);
            let _ = writeln!(out, "    <trackName>{}</trackName>", wrap_cdata(&tr.name));
            out.push_str("    <comment><![CDATA[]]></comment>\n");
            for part in &tr.parts {
                out.push_str("    <musicalPart>\n");
                let _ = writeln!(out, "      <posTick>{}</posTick>", part.pos_tick);
                let _ = writeln!(out, "      <playTime>{}</playTime>", part.play_time);
                let _ = writeln!(out, "      <partName>{}</partName>", wrap_cdata(&part.name));
                out.push_str("      <comment><![CDATA[]]></comment>\n");
                out.push_str("      <stylePlugin><stylePluginID><![CDATA[ACA9C502-A04B-42b5-B2EB-5CEA36D16FCE]]></stylePluginID><stylePluginName><![CDATA[VOCALOID2 Compatible Style]]></stylePluginName><version><![CDATA[3.0.0.1]]></version></stylePlugin>\n");
                out.push_str("      <partStyle><attr id=\"accent\">50</attr><attr id=\"bendDep\">8</attr><attr id=\"bendLen\">0</attr><attr id=\"decay\">50</attr><attr id=\"fallPort\">0</attr><attr id=\"opening\">127</attr><attr id=\"risePort\">0</attr></partStyle>\n");
                if part.singers.is_empty() {
                    out.push_str("      <singer><posTick>0</posTick><vBS>0</vBS><vPC>0</vPC></singer>\n");
                } else {
                    for s in &part.singers {
                        let _ = writeln!(
                            out,
                            "      <singer><posTick>{}</posTick><vBS>{}</vBS><vPC>{}</vPC></singer>",
                            s.tick, s.bank_select, s.program_change
                        );
                    }
                }
                for c in &part.controls {
                    let _ = writeln!(
                        out,
                        "      <mCtrl><posTick>{}</posTick><attr id=\"{}\">{}</attr></mCtrl>",
                        c.tick,
                        control_kind_vsq3_id(c.kind),
                        c.value
                    );
                }
                for n in &part.notes {
                    let lock_attr = if n.phoneme_locked { " lock=\"1\"" } else { "" };
                    out.push_str("      <note>\n");
                    let _ = writeln!(out, "        <posTick>{}</posTick>", n.tick);
                    let _ = writeln!(out, "        <durTick>{}</durTick>", n.duration);
                    let _ = writeln!(out, "        <noteNum>{}</noteNum>", n.note.0);
                    let _ = writeln!(out, "        <velocity>{}</velocity>", n.velocity);
                    let _ = writeln!(out, "        <lyric>{}</lyric>", wrap_cdata(&n.lyric));
                    let _ = writeln!(
                        out,
                        "        <phnms{lock_attr}>{}</phnms>",
                        wrap_cdata(&n.phonemes)
                    );
                    out.push_str("        <noteStyle>\n");
                    let _ = writeln!(out, "          <attr id=\"accent\">{}</attr>", n.style.accent);
                    let _ = writeln!(out, "          <attr id=\"bendDep\">{}</attr>", n.style.bend_dep);
                    let _ = writeln!(out, "          <attr id=\"bendLen\">{}</attr>", n.style.bend_len);
                    let _ = writeln!(out, "          <attr id=\"decay\">{}</attr>", n.style.decay);
                    let _ = writeln!(
                        out,
                        "          <attr id=\"fallPort\">{}</attr>",
                        u8::from(n.style.fall_port)
                    );
                    let _ = writeln!(out, "          <attr id=\"opening\">{}</attr>", n.style.opening);
                    let _ = writeln!(
                        out,
                        "          <attr id=\"risePort\">{}</attr>",
                        u8::from(n.style.rise_port)
                    );
                    let _ = writeln!(out, "          <attr id=\"vibLen\">{}</attr>", n.style.vib_len);
                    let _ = writeln!(out, "          <attr id=\"vibType\">{}</attr>", n.style.vib_type);
                    if !n.style.vib_dep.is_empty() {
                        out.push_str("          <seqAttr id=\"vibDep\">\n");
                        for &(pos, val) in &n.style.vib_dep {
                            let _ = writeln!(
                                out,
                                "            <elem><posNrm>{pos}</posNrm><elv>{val}</elv></elem>"
                            );
                        }
                        out.push_str("          </seqAttr>\n");
                    }
                    if !n.style.vib_rate.is_empty() {
                        out.push_str("          <seqAttr id=\"vibRate\">\n");
                        for &(pos, val) in &n.style.vib_rate {
                            let _ = writeln!(
                                out,
                                "            <elem><posNrm>{pos}</posNrm><elv>{val}</elv></elem>"
                            );
                        }
                        out.push_str("          </seqAttr>\n");
                    }
                    out.push_str("        </noteStyle>\n");
                    out.push_str("      </note>\n");
                }
                out.push_str("    </musicalPart>\n");
            }
            out.push_str("  </vsTrack>\n");
        }

        out.push_str("  <seTrack/>\n");
        out.push_str("  <karaokeTrack/>\n");
        out.push_str("  <aux><auxID><![CDATA[AUX_VST_HOST_CHUNK_INFO]]></auxID><content><![CDATA[VlNDSwAAAAADAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=]]></content></aux>\n");
        out.push_str("</vsq3>\n");
        out
    }

    /// Write this project as a VSQ3 `.vsqx` file on disk.
    pub fn write_vsq3_file(&self, path: impl AsRef<Path>) -> Result<(), V3Error> {
        fs::write(path, self.to_vsq3_xml())?;
        Ok(())
    }
}

fn wrap_cdata(s: &str) -> String {
    // Split any literal `]]>` safely across adjacent CDATA sections.
    format!("<![CDATA[{}]]>", s.replace("]]>", "]]]]><![CDATA[>"))
}

fn control_kind_vsq3_id(kind: ControlKind) -> &'static str {
    match kind {
        ControlKind::Dyn => "DYN",
        ControlKind::Bre => "BRE",
        ControlKind::Bri => "BRI",
        ControlKind::Cle => "CLE",
        ControlKind::Ope => "OPE",
        ControlKind::Gen => "GEN",
        ControlKind::Por => "POR",
        ControlKind::Pbs => "PBS",
        ControlKind::Pit => "PIT",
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

    #[test]
    fn roundtrips_vsq3_xml_losslessly() {
        let proj = VsqxProject {
            version: VsqxVersion::Vsq3,
            seq_name: "Roundtrip Song".into(),
            resolution: 480,
            pre_measure: 1,
            voices: vec![VoiceEntry {
                bank_select: 0,
                program_change: 0,
                comp_id: "BDREB7P2KTWKYDC5".into(),
                name: "IA_ROCKS".into(),
            }],
            mixer_units: vec![VsMixerUnit {
                track_no: 0,
                in_gain: 0,
                pan: 48,
                vol: -30,
                mute: false,
                solo: false,
            }],
            tempos: vec![TempoEvent {
                tick: 0,
                bpm: 132.0,
            }],
            time_signatures: vec![TimeSignature {
                bar: 0,
                numerator: 4,
                denominator: 4,
            }],
            tracks: vec![VsTrack {
                track_no: 0,
                name: "Lead".into(),
                parts: vec![MusicalPart {
                    pos_tick: 1920,
                    play_time: 1920,
                    name: "Chorus".into(),
                    singers: vec![SingerEvent {
                        tick: 0,
                        bank_select: 0,
                        program_change: 0,
                    }],
                    notes: vec![NoteEvent {
                        tick: 0,
                        duration: 480,
                        note: MidiNote(67),
                        velocity: 84,
                        lyric: "さ".into(),
                        phonemes: "s a".into(),
                        phoneme_locked: true,
                        style: NoteStyle {
                            accent: 65,
                            decay: 40,
                            opening: 110,
                            bend_dep: 16,
                            bend_len: 12,
                            rise_port: true,
                            fall_port: false,
                            vib_len: 55,
                            vib_type: 2,
                            vib_dep: vec![(0, 40), (32768, 72)],
                            vib_rate: vec![(0, 50)],
                        },
                    }],
                    controls: vec![
                        ControlPoint {
                            tick: 0,
                            kind: ControlKind::Dyn,
                            value: 92,
                        },
                        ControlPoint {
                            tick: 240,
                            kind: ControlKind::Pit,
                            value: -512,
                        },
                    ],
                }],
            }],
        };

        let xml = proj.to_vsq3_xml();
        let parsed = VsqxProject::parse_str(&xml).unwrap();
        assert_eq!(parsed, proj);
    }
}

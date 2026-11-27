//! Native zero-dependency stdio JSON-RPC 2.0 Model Context Protocol (MCP) server.
//!
//! Launch via `v3-reimpl mcp [--voice-dir <voicedb-root>]` to expose fast, headless VOCALOID3
//! G2P, VSQX inspection/creation, single-track rendering, and multi-track stereo mix export
//! directly to Claude Desktop, Codex, Cursor, Antigravity, or any MCP host.

use crate::mini_json::{JsonValue, parse_json};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use v3_core::{
    ControlKind, ControlPoint, DEFAULT_SAMPLE_RATE, DEFAULT_TICKS_PER_BEAT, MidiNote, NoteEvent,
    NoteStyle, TempoEvent, TimeSignature, write_mono_wav_i16, write_stereo_wav_i16,
};
use v3_daisy::{compile_musical_part, compile_project_track};
use v3_dse::{
    RenderStats, TrackMixStrip, VocaloidSession, discover_voicebanks, mix_tracks_stereo_i16,
};
use v3_g2p::{JapanesePhonemizer, Phonemizer};
use v3_vsqx::{MusicalPart, SingerEvent, VoiceEntry, VsMixerUnit, VsTrack, VsqxProject, VsqxVersion};

pub fn run_mcp_server(args: &[String]) -> Result<(), String> {
    let mut default_voice_root: Option<String> = std::env::var("V3_VOICE_DIR").ok();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--voice-dir" => {
                i += 1;
                default_voice_root = args.get(i).cloned();
            }
            other => return Err(format!("unknown mcp option: {other}")),
        }
        i += 1;
    }

    let mut session = VocaloidSession::new(DEFAULT_SAMPLE_RATE);
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line in stdin.lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req = match parse_json(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = jsonrpc_error(JsonValue::Null, -32700, &format!("parse error: {e}"));
                writeln!(out, "{}", err_resp.to_json_string()).map_err(|e| e.to_string())?;
                out.flush().map_err(|e| e.to_string())?;
                continue;
            }
        };

        let id = req.get("id").cloned();
        let method = req.get_str("method").unwrap_or("");
        let params = req.get("params");

        // Notifications have no `id` and must not receive a JSON-RPC response.
        if id.is_none() || method.starts_with("notifications/") {
            continue;
        }
        let id = id.unwrap_or(JsonValue::Null);

        let resp = match method {
            "initialize" => {
                let proto = params
                    .and_then(|p| p.get_str("protocolVersion"))
                    .unwrap_or("2024-11-05");
                jsonrpc_ok(
                    id,
                    JsonValue::obj(vec![
                        ("protocolVersion", JsonValue::Str(proto.to_string())),
                        (
                            "capabilities",
                            JsonValue::obj(vec![("tools", JsonValue::obj(vec![]))]),
                        ),
                        (
                            "serverInfo",
                            JsonValue::obj(vec![
                                ("name", JsonValue::Str("vocaloid-reimpl".into())),
                                ("version", JsonValue::Str(env!("CARGO_PKG_VERSION").into())),
                            ]),
                        ),
                    ]),
                )
            }
            "ping" => jsonrpc_ok(id, JsonValue::obj(vec![])),
            "tools/list" => jsonrpc_ok(id, JsonValue::obj(vec![("tools", tools_schema())])),
            "tools/call" => {
                let tool_name = params.and_then(|p| p.get_str("name")).unwrap_or("");
                let tool_args = params.and_then(|p| p.get("arguments"));
                match dispatch_tool(
                    tool_name,
                    tool_args,
                    default_voice_root.as_deref(),
                    &mut session,
                ) {
                    Ok(payload) => jsonrpc_ok(
                        id,
                        JsonValue::obj(vec![
                            (
                                "content",
                                JsonValue::Arr(vec![JsonValue::obj(vec![
                                    ("type", JsonValue::Str("text".into())),
                                    ("text", JsonValue::Str(payload.to_json_string())),
                                ])]),
                            ),
                            ("isError", JsonValue::Bool(false)),
                        ]),
                    ),
                    Err(msg) => jsonrpc_ok(
                        id,
                        JsonValue::obj(vec![
                            (
                                "content",
                                JsonValue::Arr(vec![JsonValue::obj(vec![
                                    ("type", JsonValue::Str("text".into())),
                                    ("text", JsonValue::Str(msg)),
                                ])]),
                            ),
                            ("isError", JsonValue::Bool(true)),
                        ]),
                    ),
                }
            }
            other => jsonrpc_error(id, -32601, &format!("method not found: {other}")),
        };

        writeln!(out, "{}", resp.to_json_string()).map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn jsonrpc_ok(id: JsonValue, result: JsonValue) -> JsonValue {
    JsonValue::obj(vec![
        ("jsonrpc", JsonValue::Str("2.0".into())),
        ("id", id),
        ("result", result),
    ])
}

fn jsonrpc_error(id: JsonValue, code: i32, message: &str) -> JsonValue {
    JsonValue::obj(vec![
        ("jsonrpc", JsonValue::Str("2.0".into())),
        ("id", id),
        (
            "error",
            JsonValue::obj(vec![
                ("code", JsonValue::Num(f64::from(code))),
                ("message", JsonValue::Str(message.into())),
            ]),
        ),
    ])
}

fn schema_prop(ty: &str, desc: &str) -> JsonValue {
    JsonValue::obj(vec![
        ("type", JsonValue::Str(ty.into())),
        ("description", JsonValue::Str(desc.into())),
    ])
}

fn tool_def(name: &str, desc: &str, props: Vec<(&str, JsonValue)>, required: &[&str]) -> JsonValue {
    JsonValue::obj(vec![
        ("name", JsonValue::Str(name.into())),
        ("description", JsonValue::Str(desc.into())),
        (
            "inputSchema",
            JsonValue::obj(vec![
                ("type", JsonValue::Str("object".into())),
                ("properties", JsonValue::obj(props)),
                (
                    "required",
                    JsonValue::Arr(
                        required
                            .iter()
                            .map(|s| JsonValue::Str((*s).into()))
                            .collect(),
                    ),
                ),
            ]),
        ),
    ])
}

fn tools_schema() -> JsonValue {
    JsonValue::Arr(vec![
        tool_def(
            "list_voices",
            "Discover installed local VOCALOID3 voicebanks (CompID, voice name, DDI/DDB sizes, path).",
            vec![(
                "voice_dir",
                schema_prop("string", "VoiceDB root directory to scan (optional if server started with --voice-dir)."),
            )],
            &[],
        ),
        tool_def(
            "g2p_japanese",
            "Convert Japanese hiragana, katakana, or romaji lyrics into VOCALOID3 X-SAMPA phonemes (100% g2pa3_JPN parity).",
            vec![(
                "lyrics",
                JsonValue::obj(vec![
                    ("type", JsonValue::Str("array".into())),
                    ("items", JsonValue::obj(vec![("type", JsonValue::Str("string".into()))])),
                    ("description", JsonValue::Str("List of Japanese syllable strings (e.g. [\"さ\",\"く\",\"ら\"]).".into())),
                ]),
            )],
            &["lyrics"],
        ),
        tool_def(
            "inspect_vsqx",
            "Parse a VSQ3 or VSQ4 .vsqx project and return metadata, voice table, mixer strips, tempos, and track counts.",
            vec![("vsqx_path", schema_prop("string", "Path to the .vsqx project file."))],
            &["vsqx_path"],
        ),
        tool_def(
            "render_vsqx",
            "Render a single vocal track of a .vsqx project to a 44.1 kHz 16-bit mono WAV using the native Rust SMS v6.1 engine.",
            vec![
                ("vsqx_path", schema_prop("string", "Path to input .vsqx file.")),
                ("voice_dir", schema_prop("string", "Path to voicebank CompID directory (e.g. .../BDREB7P2KTWKYDC5).")),
                ("out_wav", schema_prop("string", "Output .wav file path.")),
                ("track", schema_prop("integer", "Zero-based vocal track index (default 0).")),
                ("keep_lead_in", schema_prop("boolean", "Keep pre-measure silence for beat alignment (default true).")),
            ],
            &["vsqx_path", "out_wav"],
        ),
        tool_def(
            "render_mix",
            "Render all active vocal tracks of a multi-track .vsqx project into an equal-power panned 44.1 kHz 16-bit stereo WAV honoring <vsUnit> pan/vol/mute/solo.",
            vec![
                ("vsqx_path", schema_prop("string", "Path to input .vsqx file.")),
                ("voice_dir", schema_prop("string", "Fallback voicebank directory or VoiceDB root for auto-CompID resolution.")),
                ("out_wav", schema_prop("string", "Output stereo .wav file path.")),
                ("keep_lead_in", schema_prop("boolean", "Keep pre-measure silence (default true).")),
            ],
            &["vsqx_path", "out_wav"],
        ),
        tool_def(
            "sing_phrase",
            "Synthesize a Japanese singing phrase directly from lyrics and MIDI note numbers into a mono WAV.",
            vec![
                ("voice_dir", schema_prop("string", "Voicebank CompID directory.")),
                ("out_wav", schema_prop("string", "Output .wav path.")),
                ("lyrics", JsonValue::obj(vec![
                    ("type", JsonValue::Str("array".into())),
                    ("items", JsonValue::obj(vec![("type", JsonValue::Str("string".into()))])),
                    ("description", JsonValue::Str("Japanese lyrics per note.".into())),
                ])),
                ("notes", JsonValue::obj(vec![
                    ("type", JsonValue::Str("array".into())),
                    ("items", JsonValue::obj(vec![("type", JsonValue::Str("integer".into()))])),
                    ("description", JsonValue::Str("MIDI note numbers (0..127, 60=C4).".into())),
                ])),
                ("bpm", schema_prop("number", "Tempo in BPM (default 120).")),
            ],
            &["lyrics", "notes", "out_wav"],
        ),
        tool_def(
            "create_vsqx",
            "Create a valid VOCALOID3 Editor-compatible .vsqx file from structured notes and CC curves, optionally rendering WAV immediately.",
            vec![
                ("out_vsqx", schema_prop("string", "Output .vsqx file path.")),
                ("seq_name", schema_prop("string", "Project title (default 'Untitled').")),
                ("bpm", schema_prop("number", "Tempo in BPM (default 120).")),
                ("notes", JsonValue::obj(vec![
                    ("type", JsonValue::Str("array".into())),
                    ("description", JsonValue::Str("Array of {tick, duration, note, velocity?, lyric, phonemes?}.".into())),
                ])),
                ("controls", JsonValue::obj(vec![
                    ("type", JsonValue::Str("array".into())),
                    ("description", JsonValue::Str("Optional array of {tick, kind:'DYN'|'PIT'|..., value}.".into())),
                ])),
                ("out_wav", schema_prop("string", "Optional output .wav path to render immediately.")),
                ("voice_dir", schema_prop("string", "Optional voicebank directory when out_wav is provided.")),
            ],
            &["out_vsqx", "notes"],
        ),
    ])
}

fn resolve_voice_path(
    explicit: Option<&str>,
    default_root: Option<&str>,
) -> Result<PathBuf, String> {
    if let Some(p) = explicit {
        let pb = PathBuf::from(p);
        let found = discover_voicebanks(&pb);
        if let Some(first) = found.first() {
            return Ok(first.root_dir.clone());
        }
        return Ok(pb);
    }
    if let Some(root) = default_root {
        let found = discover_voicebanks(root);
        if let Some(first) = found.first() {
            return Ok(first.root_dir.clone());
        }
        return Ok(PathBuf::from(root));
    }
    Err("missing voice_dir argument (and server not started with --voice-dir / V3_VOICE_DIR)".into())
}

fn stats_to_json(stats: &RenderStats, out_wav: &str, voice: &str, channels: usize) -> JsonValue {
    JsonValue::obj(vec![
        ("out_wav", JsonValue::Str(out_wav.into())),
        ("voice", JsonValue::Str(voice.into())),
        ("channels", JsonValue::Num(channels as f64)),
        ("sample_rate", JsonValue::Num(f64::from(stats.sample_rate))),
        ("frames", JsonValue::Num(stats.sample_count as f64)),
        ("duration_s", JsonValue::Num((stats.duration_s * 1000.0).round() / 1000.0)),
        ("peak_dbfs", JsonValue::Num((stats.peak_dbfs * 100.0).round() / 100.0)),
        ("rms_dbfs", JsonValue::Num((stats.rms_dbfs * 100.0).round() / 100.0)),
        ("render_ms", JsonValue::Num((stats.render_ms * 10.0).round() / 10.0)),
        ("realtime_factor", JsonValue::Num((stats.realtime_factor * 10.0).round() / 10.0)),
    ])
}

fn dispatch_tool(
    name: &str,
    args: Option<&JsonValue>,
    default_voice_root: Option<&str>,
    session: &mut VocaloidSession,
) -> Result<JsonValue, String> {
    let empty = JsonValue::obj(vec![]);
    let a = args.unwrap_or(&empty);
    match name {
        "list_voices" => {
            let root = a
                .get_str("voice_dir")
                .or(default_voice_root)
                .ok_or("missing voice_dir (and no default --voice-dir configured)")?;
            let voices = discover_voicebanks(root);
            let arr = voices
                .into_iter()
                .map(|v| {
                    JsonValue::obj(vec![
                        ("voice_name", JsonValue::Str(v.voice_name)),
                        ("comp_id", JsonValue::Str(v.comp_id)),
                        ("root_dir", JsonValue::Str(v.root_dir.display().to_string())),
                        ("ddi_bytes", JsonValue::Num(v.ddi_bytes as f64)),
                        ("ddb_bytes", JsonValue::Num(v.ddb_bytes as f64)),
                    ])
                })
                .collect();
            Ok(JsonValue::obj(vec![("voices", JsonValue::Arr(arr))]))
        }
        "g2p_japanese" => {
            let lyrics = a.get_arr("lyrics").ok_or("missing lyrics array")?;
            let g2p = JapanesePhonemizer;
            let mut results = Vec::with_capacity(lyrics.len());
            for item in lyrics {
                let ly = item.as_str().ok_or("lyrics items must be strings")?;
                let ph = g2p
                    .lyric_to_phoneme(ly)
                    .unwrap_or_else(|| g2p.default_phoneme().to_string());
                results.push(JsonValue::obj(vec![
                    ("lyric", JsonValue::Str(ly.into())),
                    ("phonemes", JsonValue::Str(ph)),
                ]));
            }
            Ok(JsonValue::obj(vec![("items", JsonValue::Arr(results))]))
        }
        "inspect_vsqx" => {
            let path = a.get_str("vsqx_path").ok_or("missing vsqx_path")?;
            let proj = VsqxProject::from_file(path).map_err(|e| e.to_string())?;
            let tracks: Vec<JsonValue> = proj
                .tracks
                .iter()
                .map(|tr| {
                    let notes: usize = tr.parts.iter().map(|p| p.notes.len()).sum();
                    let ctrls: usize = tr.parts.iter().map(|p| p.controls.len()).sum();
                    JsonValue::obj(vec![
                        ("track_no", JsonValue::Num(f64::from(tr.track_no))),
                        ("name", JsonValue::Str(tr.name.clone())),
                        ("parts", JsonValue::Num(tr.parts.len() as f64)),
                        ("notes", JsonValue::Num(notes as f64)),
                        ("controls", JsonValue::Num(ctrls as f64)),
                    ])
                })
                .collect();
            let voices: Vec<JsonValue> = proj
                .voices
                .iter()
                .map(|v| {
                    JsonValue::obj(vec![
                        ("name", JsonValue::Str(v.name.clone())),
                        ("comp_id", JsonValue::Str(v.comp_id.clone())),
                        ("bs", JsonValue::Num(f64::from(v.bank_select))),
                        ("pc", JsonValue::Num(f64::from(v.program_change))),
                    ])
                })
                .collect();
            Ok(JsonValue::obj(vec![
                ("version", JsonValue::Str(format!("{:?}", proj.version))),
                ("seq_name", JsonValue::Str(proj.seq_name.clone())),
                ("resolution", JsonValue::Num(f64::from(proj.resolution))),
                ("pre_measure", JsonValue::Num(f64::from(proj.pre_measure))),
                (
                    "initial_bpm",
                    JsonValue::Num(proj.tempos.first().map(|t| t.bpm).unwrap_or(120.0)),
                ),
                ("total_notes", JsonValue::Num(proj.total_notes() as f64)),
                ("total_controls", JsonValue::Num(proj.total_controls() as f64)),
                ("voices", JsonValue::Arr(voices)),
                ("tracks", JsonValue::Arr(tracks)),
            ]))
        }
        "render_vsqx" => {
            let vsqx_path = a.get_str("vsqx_path").ok_or("missing vsqx_path")?;
            let out_wav = a.get_str("out_wav").ok_or("missing out_wav")?;
            let track = a.get_i64("track").unwrap_or(0).max(0) as usize;
            let keep_lead_in = a.get_bool("keep_lead_in").unwrap_or(true);
            let voice_path = resolve_voice_path(a.get_str("voice_dir"), default_voice_root)?;

            let proj = VsqxProject::from_file(vsqx_path).map_err(|e| e.to_string())?;
            let stream = compile_project_track(&proj, track, !keep_lead_in)
                .ok_or_else(|| format!("track {track} not found"))?;
            let (pcm, stats, vname) = session
                .render_stream_i16(&voice_path, &stream, 350.0)
                .map_err(|e| e.to_string())?;
            write_mono_wav_i16(out_wav, session.sample_rate(), &pcm).map_err(|e| e.to_string())?;
            Ok(stats_to_json(&stats, out_wav, &vname, 1))
        }
        "render_mix" => {
            let vsqx_path = a.get_str("vsqx_path").ok_or("missing vsqx_path")?;
            let out_wav = a.get_str("out_wav").ok_or("missing out_wav")?;
            let keep_lead_in = a.get_bool("keep_lead_in").unwrap_or(true);
            let root = a.get_str("voice_dir").or(default_voice_root);
            let discovered = root.map(discover_voicebanks).unwrap_or_default();
            let fallback = resolve_voice_path(a.get_str("voice_dir"), default_voice_root)?;

            let proj = VsqxProject::from_file(vsqx_path).map_err(|e| e.to_string())?;
            let t0 = std::time::Instant::now();
            let mut stems: Vec<(Vec<i16>, TrackMixStrip)> = Vec::new();
            for (idx, tr) in proj.tracks.iter().enumerate() {
                let Some(stream) = compile_project_track(&proj, idx, !keep_lead_in) else {
                    continue;
                };
                if stream.events.is_empty() {
                    continue;
                }
                let strip = proj
                    .mixer_units
                    .iter()
                    .find(|u| u.track_no == tr.track_no)
                    .map(|u| TrackMixStrip {
                        pan: u.pan,
                        vol_tenth_db: u.vol,
                        mute: u.mute,
                        solo: u.solo,
                    })
                    .unwrap_or_default();
                let tv = tr
                    .parts
                    .iter()
                    .flat_map(|p| p.singers.iter())
                    .next()
                    .and_then(|sg| {
                        proj.voices
                            .iter()
                            .find(|v| v.bank_select == sg.bank_select && v.program_change == sg.program_change)
                    })
                    .and_then(|ve| {
                        discovered
                            .iter()
                            .find(|d| d.comp_id.eq_ignore_ascii_case(&ve.comp_id))
                            .map(|d| d.root_dir.clone())
                    })
                    .unwrap_or_else(|| fallback.clone());
                let (pcm, _, _) = session
                    .render_stream_i16(&tv, &stream, 350.0)
                    .map_err(|e| e.to_string())?;
                stems.push((pcm, strip));
            }
            if stems.is_empty() {
                return Err("no non-empty vocal tracks to mix".into());
            }
            let refs: Vec<(&[i16], TrackMixStrip)> = stems
                .iter()
                .map(|(p, s)| (p.as_slice(), *s))
                .collect();
            let stereo = mix_tracks_stereo_i16(&refs);
            write_stereo_wav_i16(out_wav, session.sample_rate(), &stereo)
                .map_err(|e| e.to_string())?;
            let stats = RenderStats::from_pcm_channels_i16(
                session.sample_rate(),
                2,
                &stereo,
                t0.elapsed().as_secs_f64(),
            );
            Ok(stats_to_json(
                &stats,
                out_wav,
                &format!("{} tracks", stems.len()),
                2,
            ))
        }
        "sing_phrase" => {
            let lyrics = a.get_arr("lyrics").ok_or("missing lyrics array")?;
            let midi_arr = a.get_arr("notes").ok_or("missing notes array")?;
            let out_wav = a.get_str("out_wav").ok_or("missing out_wav")?;
            let bpm = a.get_f64("bpm").unwrap_or(120.0).clamp(30.0, 300.0);
            let voice_path = resolve_voice_path(a.get_str("voice_dir"), default_voice_root)?;

            let g2p = JapanesePhonemizer;
            let mut notes = Vec::with_capacity(lyrics.len());
            for (idx, ly_val) in lyrics.iter().enumerate() {
                let ly = ly_val.as_str().unwrap_or("あ");
                let midi = midi_arr
                    .get(idx)
                    .and_then(JsonValue::as_i64)
                    .or_else(|| midi_arr.last().and_then(JsonValue::as_i64))
                    .unwrap_or(60)
                    .clamp(0, 127) as u8;
                let ph = g2p
                    .lyric_to_phoneme(ly)
                    .unwrap_or_else(|| g2p.default_phoneme().to_string());
                notes.push(NoteEvent {
                    tick: (idx as i64) * 480,
                    duration: 460,
                    note: MidiNote(midi),
                    velocity: 76,
                    lyric: ly.into(),
                    phonemes: ph,
                    phoneme_locked: false,
                    style: NoteStyle::default(),
                });
            }
            let part = MusicalPart {
                pos_tick: 0,
                play_time: (notes.len() as i64) * 480,
                name: "mcp-phrase".into(),
                singers: vec![],
                notes,
                controls: vec![],
            };
            let stream = compile_musical_part(
                &part,
                &[TempoEvent { tick: 0, bpm }],
                DEFAULT_TICKS_PER_BEAT,
            );
            let (pcm, stats, vname) = session
                .render_stream_i16(&voice_path, &stream, 280.0)
                .map_err(|e| e.to_string())?;
            write_mono_wav_i16(out_wav, session.sample_rate(), &pcm).map_err(|e| e.to_string())?;
            Ok(stats_to_json(&stats, out_wav, &vname, 1))
        }
        "create_vsqx" => {
            let out_vsqx = a.get_str("out_vsqx").ok_or("missing out_vsqx")?;
            let seq_name = a.get_str("seq_name").unwrap_or("Untitled").to_string();
            let bpm = a.get_f64("bpm").unwrap_or(120.0).clamp(30.0, 300.0);
            let raw_notes = a.get_arr("notes").ok_or("missing notes array")?;
            let g2p = JapanesePhonemizer;
            let mut notes = Vec::with_capacity(raw_notes.len());
            let mut max_tick = 1920i64;
            for item in raw_notes {
                let tick = item.get_i64("tick").unwrap_or(0).max(0);
                let duration = item.get_i64("duration").unwrap_or(480).max(30);
                let note = item.get_i64("note").unwrap_or(60).clamp(0, 127) as u8;
                let velocity = item.get_i64("velocity").unwrap_or(64).clamp(1, 127) as u8;
                let lyric = item.get_str("lyric").unwrap_or("あ").to_string();
                let (phonemes, locked) = match item.get_str("phonemes") {
                    Some(p) if !p.trim().is_empty() => (p.to_string(), true),
                    _ => (
                        g2p.lyric_to_phoneme(&lyric)
                            .unwrap_or_else(|| g2p.default_phoneme().to_string()),
                        false,
                    ),
                };
                max_tick = max_tick.max(tick + duration + 480);
                notes.push(NoteEvent {
                    tick,
                    duration,
                    note: MidiNote(note),
                    velocity,
                    lyric,
                    phonemes,
                    phoneme_locked: locked,
                    style: NoteStyle::default(),
                });
            }
            let mut controls = Vec::new();
            if let Some(raw_ctrls) = a.get_arr("controls") {
                for item in raw_ctrls {
                    let tick = item.get_i64("tick").unwrap_or(0).max(0);
                    let value = item.get_i64("value").unwrap_or(64) as i32;
                    if let Some(kind) = item.get_str("kind").and_then(parse_ctrl_name) {
                        controls.push(ControlPoint { tick, kind, value });
                    }
                }
            }
            let proj = VsqxProject {
                version: VsqxVersion::Vsq3,
                seq_name,
                resolution: DEFAULT_TICKS_PER_BEAT,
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
                    pan: 64,
                    vol: 0,
                    mute: false,
                    solo: false,
                }],
                tempos: vec![TempoEvent { tick: 0, bpm }],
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
                        play_time: max_tick,
                        name: "Part 1".into(),
                        singers: vec![SingerEvent {
                            tick: 0,
                            bank_select: 0,
                            program_change: 0,
                        }],
                        notes,
                        controls,
                    }],
                }],
            };
            proj.write_vsq3_file(out_vsqx).map_err(|e| e.to_string())?;
            let mut resp_fields = vec![
                ("out_vsqx", JsonValue::Str(out_vsqx.into())),
                ("notes", JsonValue::Num(proj.total_notes() as f64)),
                ("controls", JsonValue::Num(proj.total_controls() as f64)),
            ];
            if let Some(out_wav) = a.get_str("out_wav") {
                let voice_path = resolve_voice_path(a.get_str("voice_dir"), default_voice_root)?;
                let stream = compile_project_track(&proj, 0, true).ok_or("empty track")?;
                let (pcm, stats, vname) = session
                    .render_stream_i16(&voice_path, &stream, 300.0)
                    .map_err(|e| e.to_string())?;
                write_mono_wav_i16(out_wav, session.sample_rate(), &pcm)
                    .map_err(|e| e.to_string())?;
                resp_fields.push(("render", stats_to_json(&stats, out_wav, &vname, 1)));
            }
            Ok(JsonValue::obj(resp_fields))
        }
        other => Err(format!("unknown tool: {other}")),
    }
}

pub fn parse_ctrl_name(s: &str) -> Option<ControlKind> {
    match s.to_ascii_uppercase().as_str() {
        "DYN" => Some(ControlKind::Dyn),
        "BRE" => Some(ControlKind::Bre),
        "BRI" => Some(ControlKind::Bri),
        "CLE" => Some(ControlKind::Cle),
        "OPE" => Some(ControlKind::Ope),
        "GEN" => Some(ControlKind::Gen),
        "POR" => Some(ControlKind::Por),
        "PBS" => Some(ControlKind::Pbs),
        "PIT" => Some(ControlKind::Pit),
        _ => None,
    }
}

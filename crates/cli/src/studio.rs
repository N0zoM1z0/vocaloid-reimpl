//! Lightweight cross-platform Studio GUI server (`v3-reimpl studio`).
//!
//! Pure-Rust stdlib HTTP/1.1 API backed by a persistent [`VocaloidSession`] + an embedded sleek
//! dark-mode HTML5 Canvas Piano Roll & CC Automation Editor (`assets/studio.html`). Zero external
//! dependencies, instant startup, works seamlessly on Linux, WSL2, macOS, and Windows browsers.

use crate::mcp::parse_ctrl_name;
use crate::mini_json::{JsonValue, parse_json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use v3_core::{
    ControlKind, ControlPoint, DEFAULT_SAMPLE_RATE, DEFAULT_TICKS_PER_BEAT, MidiNote, NoteEvent,
    NoteStyle, TempoEvent, TimeSignature, encode_wav_i16,
};
use v3_daisy::{compile_musical_part, compile_project_track};
use v3_dse::{RenderStats, TrackMixStrip, VocaloidSession, discover_voicebanks, mix_tracks_stereo_i16};
use v3_g2p::{JapanesePhonemizer, Phonemizer};
use v3_vsqx::{MusicalPart, SingerEvent, VoiceEntry, VsMixerUnit, VsTrack, VsqxProject, VsqxVersion};

const STUDIO_HTML: &str = include_str!("../assets/studio.html");
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

struct StudioState {
    session: Mutex<VocaloidSession>,
    voice_root: Option<String>,
}

pub fn run_studio_server(args: &[String]) -> Result<(), String> {
    let mut host = String::from("127.0.0.1");
    let mut port: u16 = 7860;
    let mut voice_root: Option<String> = std::env::var("V3_VOICE_DIR").ok();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--host" => {
                i += 1;
                host = args
                    .get(i)
                    .cloned()
                    .ok_or("missing value after --host")?;
            }
            "--port" => {
                i += 1;
                port = args
                    .get(i)
                    .ok_or("missing value after --port")?
                    .parse::<u16>()
                    .map_err(|e| e.to_string())?;
            }
            "--voice-dir" => {
                i += 1;
                voice_root = args.get(i).cloned();
            }
            other => return Err(format!("unknown studio option: {other}")),
        }
        i += 1;
    }

    if voice_root.is_none() {
        let default_wsl = PathBuf::from("/mnt/d/Vocaloid/VoiceDB");
        if default_wsl.is_dir() {
            voice_root = Some(default_wsl.display().to_string());
        }
    }

    let addr = format!("{host}:{port}");
    let listener = TcpListener::bind(&addr).map_err(|e| format!("bind {addr}: {e}"))?;
    let voices_found = voice_root
        .as_deref()
        .map(discover_voicebanks)
        .unwrap_or_default();

    println!("v3-reimpl Studio listening on http://{addr}");
    println!(
        "Voicebanks discovered: {} {}",
        voices_found.len(),
        voice_root
            .as_deref()
            .map(|r| format!("(root: {r})"))
            .unwrap_or_else(|| "(pass --voice-dir <path>)".into())
    );
    let _ = std::io::stdout().flush();

    let state = Arc::new(StudioState {
        session: Mutex::new(VocaloidSession::new(DEFAULT_SAMPLE_RATE)),
        voice_root,
    });

    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let st = Arc::clone(&state);
        std::thread::spawn(move || {
            let _ = handle_client(stream, &st);
        });
    }
    Ok(())
}

fn handle_client(mut stream: TcpStream, state: &StudioState) -> Result<(), String> {
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).map_err(|e| e.to_string())? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = req_line.split_whitespace().collect();
    if parts.len() < 2 {
        return write_http(&mut stream, 400, "text/plain", b"Bad Request", &[]);
    }
    let method = parts[0];
    let raw_path = parts[1];
    let path = raw_path.split('?').next().unwrap_or(raw_path);

    let mut content_len = 0usize;
    loop {
        let mut hline = String::new();
        if reader.read_line(&mut hline).map_err(|e| e.to_string())? == 0 {
            break;
        }
        let h = hline.trim();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_len = v.trim().parse::<usize>().unwrap_or(0);
        }
    }
    if content_len > MAX_BODY_BYTES {
        return write_http(&mut stream, 413, "text/plain", b"Payload Too Large", &[]);
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body).map_err(|e| e.to_string())?;
    }

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            write_http(&mut stream, 200, "text/html; charset=utf-8", STUDIO_HTML.as_bytes(), &[])
        }
        ("GET", "/api/health") => {
            let payload = JsonValue::obj(vec![
                ("ok", JsonValue::Bool(true)),
                ("engine", JsonValue::Str("vocaloid-reimpl SMS v6.1".into())),
                ("version", JsonValue::Str(env!("CARGO_PKG_VERSION").into())),
            ]);
            write_json(&mut stream, 200, &payload)
        }
        ("GET", "/api/voices") => {
            let voices = state
                .voice_root
                .as_deref()
                .map(discover_voicebanks)
                .unwrap_or_default();
            let arr = voices
                .into_iter()
                .map(|v| {
                    JsonValue::obj(vec![
                        ("voice_name", JsonValue::Str(v.voice_name)),
                        ("comp_id", JsonValue::Str(v.comp_id)),
                        ("root_dir", JsonValue::Str(v.root_dir.display().to_string())),
                        (
                            "ddb_mb",
                            JsonValue::Num(((v.ddb_bytes as f64) / (1024.0 * 1024.0) * 10.0).round() / 10.0),
                        ),
                    ])
                })
                .collect();
            write_json(
                &mut stream,
                200,
                &JsonValue::obj(vec![
                    ("voices", JsonValue::Arr(arr)),
                    (
                        "voice_root",
                        state
                            .voice_root
                            .as_ref()
                            .map(|s| JsonValue::Str(s.clone()))
                            .unwrap_or(JsonValue::Null),
                    ),
                ]),
            )
        }
        ("POST", "/api/g2p") => {
            let body_str = String::from_utf8_lossy(&body);
            let req = match parse_json(&body_str) {
                Ok(v) => v,
                Err(e) => return write_error_json(&mut stream, 400, &e),
            };
            let g2p = JapanesePhonemizer;
            let mut out = Vec::new();
            if let Some(arr) = req.get_arr("lyrics") {
                for item in arr {
                    let ly = item.as_str().unwrap_or("");
                    let ph = g2p
                        .lyric_to_phoneme(ly)
                        .unwrap_or_else(|| g2p.default_phoneme().to_string());
                    out.push(JsonValue::Str(ph));
                }
            } else if let Some(ly) = req.get_str("lyric") {
                let ph = g2p
                    .lyric_to_phoneme(ly)
                    .unwrap_or_else(|| g2p.default_phoneme().to_string());
                out.push(JsonValue::Str(ph));
            }
            write_json(
                &mut stream,
                200,
                &JsonValue::obj(vec![("phonemes", JsonValue::Arr(out))]),
            )
        }
        ("POST", "/api/vsqx/parse") => {
            let xml_str = String::from_utf8_lossy(&body);
            match VsqxProject::parse_str(&xml_str) {
                Ok(proj) => write_json(&mut stream, 200, &project_to_json(&proj)),
                Err(e) => write_error_json(&mut stream, 400, &e.to_string()),
            }
        }
        ("POST", "/api/vsqx/export") => {
            let body_str = String::from_utf8_lossy(&body);
            let req = match parse_json(&body_str) {
                Ok(v) => v,
                Err(e) => return write_error_json(&mut stream, 400, &e),
            };
            match json_to_project(&req) {
                Ok(proj) => {
                    let xml = proj.to_vsq3_xml();
                    write_http(
                        &mut stream,
                        200,
                        "application/xml; charset=utf-8",
                        xml.as_bytes(),
                        &[("Content-Disposition", "attachment; filename=\"project.vsqx\"")],
                    )
                }
                Err(e) => write_error_json(&mut stream, 400, &e),
            }
        }
        ("POST", "/api/render") => {
            let body_str = String::from_utf8_lossy(&body);
            let req = match parse_json(&body_str) {
                Ok(v) => v,
                Err(e) => return write_error_json(&mut stream, 400, &e),
            };
            match render_studio_wav(&req, state) {
                Ok((wav_bytes, stats, voice_name, channels)) => {
                    let dur = format!("{:.3}", stats.duration_s);
                    let rms = format!("{:.2}", stats.rms_dbfs);
                    let peak = format!("{:.2}", stats.peak_dbfs);
                    let ms = format!("{:.1}", stats.render_ms);
                    let rtf = format!("{:.1}", stats.realtime_factor);
                    let ch = channels.to_string();
                    write_http(
                        &mut stream,
                        200,
                        "audio/wav",
                        &wav_bytes,
                        &[
                            ("X-Voice-Name", &voice_name),
                            ("X-Duration-S", &dur),
                            ("X-Peak-Dbfs", &peak),
                            ("X-Rms-Dbfs", &rms),
                            ("X-Render-Ms", &ms),
                            ("X-Render-Rtf", &rtf),
                            ("X-Channels", &ch),
                        ],
                    )
                }
                Err(e) => write_error_json(&mut stream, 400, &e),
            }
        }
        _ => write_http(&mut stream, 404, "text/plain", b"Not Found", &[]),
    }
}

fn render_studio_wav(
    req: &JsonValue,
    state: &StudioState,
) -> Result<(Vec<u8>, RenderStats, String, usize), String> {
    let voice_dir = if let Some(v) = req.get_str("voice_dir")
        && !v.trim().is_empty()
    {
        PathBuf::from(v)
    } else if let Some(root) = state.voice_root.as_deref() {
        discover_voicebanks(root)
            .into_iter()
            .next()
            .map(|v| v.root_dir)
            .ok_or("no voicebank found under configured --voice-dir")?
    } else {
        return Err("no voicebank selected (start with --voice-dir <path>)".into());
    };

    let mix_all = req.get_bool("mix_all").unwrap_or(false);
    let proj = json_to_project(req)?;
    let mut session = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;

    if mix_all && proj.tracks.len() > 1 {
        let t0 = std::time::Instant::now();
        let mut stems = Vec::new();
        for (idx, tr) in proj.tracks.iter().enumerate() {
            let Some(stream) = compile_project_track(&proj, idx, true) else {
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
            let (pcm, _, _) = session
                .render_stream_i16(&voice_dir, &stream, 300.0)
                .map_err(|e| e.to_string())?;
            stems.push((pcm, strip));
        }
        let refs: Vec<(&[i16], TrackMixStrip)> = stems
            .iter()
            .map(|(p, s)| (p.as_slice(), *s))
            .collect();
        let stereo = mix_tracks_stereo_i16(&refs);
        let stats = RenderStats::from_pcm_channels_i16(
            session.sample_rate(),
            2,
            &stereo,
            t0.elapsed().as_secs_f64(),
        );
        let bytes = encode_wav_i16(session.sample_rate(), 2, &stereo).map_err(|e| e.to_string())?;
        return Ok((bytes, stats, format!("Stereo Mix ({} ch)", stems.len()), 2));
    }

    let track_idx = req.get_i64("track").unwrap_or(0).max(0) as usize;
    let stream = if let Some(s) = compile_project_track(&proj, track_idx, true) {
        s
    } else if let Some(part) = proj.tracks.first().and_then(|t| t.parts.first()) {
        compile_musical_part(part, &proj.tempos, proj.resolution)
    } else {
        return Err("project has no notes to render".into());
    };
    if stream.events.is_empty() {
        return Err("add at least one note before rendering".into());
    }
    let (pcm, stats, vname) = session
        .render_stream_i16(&voice_dir, &stream, 280.0)
        .map_err(|e| e.to_string())?;
    let bytes = encode_wav_i16(session.sample_rate(), 1, &pcm).map_err(|e| e.to_string())?;
    Ok((bytes, stats, vname, 1))
}

fn ctrl_kind_str(kind: ControlKind) -> &'static str {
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

fn project_to_json(proj: &VsqxProject) -> JsonValue {
    let bpm = proj.tempos.first().map(|t| t.bpm).unwrap_or(120.0);
    let tracks: Vec<JsonValue> = proj
        .tracks
        .iter()
        .map(|tr| {
            // Flatten all musical parts into track-relative ticks (shifted so first part starts at 0).
            let origin = tr.parts.iter().map(|p| p.pos_tick).min().unwrap_or(0);
            let mut notes = Vec::new();
            let mut controls = Vec::new();
            for p in &tr.parts {
                let shift = p.pos_tick - origin;
                for n in &p.notes {
                    notes.push(JsonValue::obj(vec![
                        ("tick", JsonValue::Num((n.tick + shift) as f64)),
                        ("duration", JsonValue::Num(n.duration as f64)),
                        ("note", JsonValue::Num(f64::from(n.note.0))),
                        ("velocity", JsonValue::Num(f64::from(n.velocity))),
                        ("lyric", JsonValue::Str(n.lyric.clone())),
                        ("phonemes", JsonValue::Str(n.phonemes.clone())),
                        ("accent", JsonValue::Num(f64::from(n.style.accent))),
                        ("decay", JsonValue::Num(f64::from(n.style.decay))),
                        ("opening", JsonValue::Num(f64::from(n.style.opening))),
                        ("bend_dep", JsonValue::Num(f64::from(n.style.bend_dep))),
                        ("bend_len", JsonValue::Num(f64::from(n.style.bend_len))),
                        ("vib_len", JsonValue::Num(f64::from(n.style.vib_len))),
                        ("vib_type", JsonValue::Num(f64::from(n.style.vib_type))),
                    ]));
                }
                for c in &p.controls {
                    controls.push(JsonValue::obj(vec![
                        ("tick", JsonValue::Num((c.tick + shift) as f64)),
                        ("kind", JsonValue::Str(ctrl_kind_str(c.kind).into())),
                        ("value", JsonValue::Num(f64::from(c.value))),
                    ]));
                }
            }
            let mu = proj
                .mixer_units
                .iter()
                .find(|u| u.track_no == tr.track_no)
                .copied()
                .unwrap_or(VsMixerUnit {
                    track_no: tr.track_no,
                    in_gain: 0,
                    pan: 64,
                    vol: 0,
                    mute: false,
                    solo: false,
                });
            JsonValue::obj(vec![
                ("track_no", JsonValue::Num(f64::from(tr.track_no))),
                ("name", JsonValue::Str(tr.name.clone())),
                ("pan", JsonValue::Num(f64::from(mu.pan))),
                ("vol", JsonValue::Num(f64::from(mu.vol))),
                ("mute", JsonValue::Bool(mu.mute)),
                ("solo", JsonValue::Bool(mu.solo)),
                ("notes", JsonValue::Arr(notes)),
                ("controls", JsonValue::Arr(controls)),
            ])
        })
        .collect();
    JsonValue::obj(vec![
        ("seq_name", JsonValue::Str(proj.seq_name.clone())),
        ("bpm", JsonValue::Num(bpm)),
        ("resolution", JsonValue::Num(f64::from(proj.resolution))),
        ("tracks", JsonValue::Arr(tracks)),
    ])
}

fn json_to_project(req: &JsonValue) -> Result<VsqxProject, String> {
    let seq_name = req.get_str("seq_name").unwrap_or("Studio Session").to_string();
    let bpm = req.get_f64("bpm").unwrap_or(120.0).clamp(30.0, 300.0);
    let g2p = JapanesePhonemizer;

    let parse_track = |track_no: u32, name: String, raw_notes: &[JsonValue], raw_ctrls: &[JsonValue]| -> VsTrack {
        let mut notes = Vec::with_capacity(raw_notes.len());
        let mut max_tick = 1920i64;
        for item in raw_notes {
            let tick = item.get_i64("tick").unwrap_or(0).max(0);
            let duration = item.get_i64("duration").unwrap_or(480).max(30);
            let note = item.get_i64("note").unwrap_or(60).clamp(24, 108) as u8;
            let velocity = item.get_i64("velocity").unwrap_or(72).clamp(1, 127) as u8;
            let lyric = item.get_str("lyric").unwrap_or("あ").to_string();
            let (phonemes, locked) = match item.get_str("phonemes") {
                Some(p) if !p.trim().is_empty() => (p.to_string(), true),
                _ => (
                    g2p.lyric_to_phoneme(&lyric)
                        .unwrap_or_else(|| g2p.default_phoneme().to_string()),
                    false,
                ),
            };
            let style = NoteStyle {
                accent: item.get_i64("accent").unwrap_or(50).clamp(0, 100) as u8,
                decay: item.get_i64("decay").unwrap_or(50).clamp(0, 100) as u8,
                opening: item.get_i64("opening").unwrap_or(127).clamp(0, 127) as u8,
                bend_dep: item.get_i64("bend_dep").unwrap_or(8).clamp(0, 100) as u8,
                bend_len: item.get_i64("bend_len").unwrap_or(0).clamp(0, 100) as u8,
                vib_len: item.get_i64("vib_len").unwrap_or(0).clamp(0, 100) as u8,
                vib_type: item.get_i64("vib_type").unwrap_or(1).clamp(0, 16) as u8,
                ..NoteStyle::default()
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
                style,
            });
        }
        notes.sort_by_key(|n| n.tick);
        let mut controls = Vec::with_capacity(raw_ctrls.len());
        for item in raw_ctrls {
            let tick = item.get_i64("tick").unwrap_or(0).max(0);
            let value = item.get_i64("value").unwrap_or(64) as i32;
            if let Some(kind) = item.get_str("kind").and_then(parse_ctrl_name) {
                controls.push(ControlPoint { tick, kind, value });
            }
        }
        controls.sort_by_key(|c| c.tick);
        VsTrack {
            track_no,
            name,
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
        }
    };

    let mut tracks = Vec::new();
    let mut mixer_units = Vec::new();
    if let Some(tr_arr) = req.get_arr("tracks")
        && !tr_arr.is_empty()
    {
        for (idx, tr) in tr_arr.iter().enumerate() {
            let tno = tr.get_i64("track_no").unwrap_or(idx as i64).max(0) as u32;
            let tname = tr
                .get_str("name")
                .map(str::to_string)
                .unwrap_or_else(|| format!("Track {}", idx + 1));
            let rn = tr.get_arr("notes").unwrap_or(&[]);
            let rc = tr.get_arr("controls").unwrap_or(&[]);
            tracks.push(parse_track(tno, tname, rn, rc));
            mixer_units.push(VsMixerUnit {
                track_no: tno,
                in_gain: 0,
                pan: tr.get_i64("pan").unwrap_or(64).clamp(0, 127) as u8,
                vol: tr.get_i64("vol").unwrap_or(0) as i32,
                mute: tr.get_bool("mute").unwrap_or(false),
                solo: tr.get_bool("solo").unwrap_or(false),
            });
        }
    } else {
        let rn = req.get_arr("notes").unwrap_or(&[]);
        let rc = req.get_arr("controls").unwrap_or(&[]);
        tracks.push(parse_track(0, "Lead".into(), rn, rc));
        mixer_units.push(VsMixerUnit {
            track_no: 0,
            in_gain: 0,
            pan: 64,
            vol: 0,
            mute: false,
            solo: false,
        });
    }

    Ok(VsqxProject {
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
        mixer_units,
        tempos: vec![TempoEvent { tick: 0, bpm }],
        time_signatures: vec![TimeSignature {
            bar: 0,
            numerator: 4,
            denominator: 4,
        }],
        tracks,
    })
}

fn write_json(stream: &mut TcpStream, status: u16, val: &JsonValue) -> Result<(), String> {
    let s = val.to_json_string();
    write_http(stream, status, "application/json; charset=utf-8", s.as_bytes(), &[])
}

fn write_error_json(stream: &mut TcpStream, status: u16, msg: &str) -> Result<(), String> {
    write_json(
        stream,
        status,
        &JsonValue::obj(vec![("error", JsonValue::Str(msg.into()))]),
    )
}

fn write_http(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
    extra_headers: &[(&str, &str)],
) -> Result<(), String> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let mut hdr = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        hdr.push_str(&format!("{k}: {v}\r\n"));
    }
    hdr.push_str("\r\n");
    stream.write_all(hdr.as_bytes()).map_err(|e| e.to_string())?;
    stream.write_all(body).map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())
}

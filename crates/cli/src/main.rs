//! Headless CLI entry point for `vocaloid-reimpl`.
//!
//! All synthesis logic lives in the library crates (`v3-*`) so future GUI editors,
//! DAW plugins, or MCP servers can embed the exact same pipeline.

use std::env;
use std::process::ExitCode;
use v3_core::{
    DEFAULT_SAMPLE_RATE, DEFAULT_TICKS_PER_BEAT, MidiNote, NoteEvent, NoteStyle, TempoEvent,
    write_mono_wav_i16,
};
use v3_daisy::{compile_musical_part, compile_project_track};
use v3_dbm::{
    DdbChunk, DdbReader, DdiChunk, DdiFile, ExpressionCatalog, VvdMetadata,
    discover_voicebank_bundle,
};
use v3_dse::{
    DseEngine, DseStaticConfig, RenderStats, VocaloidSession, discover_voicebanks,
};
use v3_g2p::{JapanesePhonemizer, Phonemizer};
use v3_vsqx::{MusicalPart, VsqxProject};

fn print_usage() {
    eprintln!(
        "v3-reimpl - Clean-room VOCALOID3 synthesis engine CLI\n\n\
         USAGE:\n\
           v3-reimpl info\n\
           v3-reimpl g2p <lyric> [lyric...]\n\
           v3-reimpl list-voices <voicedb-root> [--json]\n\
           v3-reimpl inspect-vsqx <project.vsqx>\n\
           v3-reimpl inspect-db <voicebank-compid-dir> [--tree] [--unit <query>]\n\
           v3-reimpl inspect-exp <expdbdir>\n\
           v3-reimpl sing --voice <dir> --phonemes \"a,i,M,e,o\" --notes \"60,62,64,65,67\" [--bpm 120] -o <out.wav>\n\
           v3-reimpl render-vsqx <project.vsqx> --voice <dir> [--track 0] [--keep-lead-in] [--json] -o <out.wav>\n\
           v3-reimpl render-smoke <output.wav>"
    );
}

fn cmd_info() {
    let g2p = JapanesePhonemizer;
    println!("vocaloid-reimpl v{}", env!("CARGO_PKG_VERSION"));
    println!("default sample rate : {} Hz", DEFAULT_SAMPLE_RATE);
    println!("default ppqn        : {}", DEFAULT_TICKS_PER_BEAT);
    println!(
        "g2p smoke ('ら')    : {}",
        g2p.lyric_to_phoneme("ら").unwrap_or_default()
    );
}

fn cmd_inspect_vsqx(path: &str) -> Result<(), String> {
    let proj = VsqxProject::from_file(path).map_err(|e| e.to_string())?;
    println!("path        : {path}");
    println!("version     : {:?}", proj.version);
    println!("seq name    : {}", proj.seq_name);
    println!(
        "timing      : resolution={} preMeasure={} tempos={} timeSigs={}",
        proj.resolution,
        proj.pre_measure,
        proj.tempos.len(),
        proj.time_signatures.len()
    );
    if let Some(t0) = proj.tempos.first() {
        println!("initial bpm : {:.2}", t0.bpm);
    }
    println!(
        "voices      : {:?}",
        proj.voices
            .iter()
            .map(|v| format!("{} ({})", v.name, v.comp_id))
            .collect::<Vec<_>>()
    );
    println!(
        "summary     : tracks={}, parts={}, notes={}, controls={}",
        proj.tracks.len(),
        proj.total_parts(),
        proj.total_notes(),
        proj.total_controls()
    );
    for tr in &proj.tracks {
        let tr_notes: usize = tr.parts.iter().map(|p| p.notes.len()).sum();
        let tr_ctrls: usize = tr.parts.iter().map(|p| p.controls.len()).sum();
        println!(
            "  track {:2}  : {:?} (parts={}, notes={}, controls={})",
            tr.track_no,
            tr.name,
            tr.parts.len(),
            tr_notes,
            tr_ctrls
        );
    }
    Ok(())
}

fn print_tree(node: &DdiChunk, depth: usize, max_depth: usize) {
    let indent = "  ".repeat(depth);
    let label = if node.name.is_empty() {
        "<unnamed>".to_string()
    } else {
        format!("{:?}", node.name)
    };
    let frames_info = node
        .part_meta
        .as_ref()
        .map(|m| format!(" frames={}", m.frame_offsets.len()))
        .unwrap_or_default();
    println!(
        "{indent}[{}] {label} (children={}{frames_info})",
        node.tag_str(),
        node.children.len()
    );
    if depth < max_depth {
        for child in &node.children {
            print_tree(child, depth + 1, max_depth);
        }
    }
}

fn cmd_inspect_db(args: &[String]) -> Result<(), String> {
    let dir = args
        .first()
        .ok_or_else(|| "missing <voicebank-compid-dir>".to_string())?;
    let mut show_tree = false;
    let mut unit_query: Option<&str> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--tree" => show_tree = true,
            "--unit" => {
                i += 1;
                unit_query = Some(
                    args.get(i)
                        .map(String::as_str)
                        .ok_or_else(|| "missing value after --unit".to_string())?,
                );
            }
            other => return Err(format!("unknown inspect-db option: {other}")),
        }
        i += 1;
    }

    let bundle = discover_voicebank_bundle(dir).map_err(|e| e.to_string())?;
    println!("root       : {}", bundle.root_dir.display());

    if let Some(vvd_path) = &bundle.vvd_path {
        let vvd = VvdMetadata::from_file(vvd_path).map_err(|e| e.to_string())?;
        println!("voice name : {}", vvd.voice_name);
        println!("voice id   : {}", vvd.voice_id);
        println!("vvd format : {} ({})", vvd.format, vvd.id);
    }

    let Some(ddi_path) = &bundle.ddi_path else {
        println!("ddi        : <not found>");
        return Ok(());
    };

    let ddi = DdiFile::from_file(ddi_path).map_err(|e| e.to_string())?;
    let stats = ddi.stats();
    println!(
        "ddi        : {} (ver={}, parsed {}/{} bytes, rem={})",
        ddi_path.display(),
        ddi.db_version,
        ddi.bytes_consumed,
        ddi.total_bytes,
        ddi.total_bytes.saturating_sub(ddi.bytes_consumed)
    );
    println!("signature  : {}", ddi.signature);
    println!(
        "dictionary : {} phonemes, {} groups",
        ddi.dictionary.phonemes.len(),
        ddi.dictionary.groups.len()
    );
    println!(
        "index tree : chunks={}, ARTp/x={}, STAp={}, note={}, VIBp={}, TMM={}, frame_refs={}",
        stats.total_chunks,
        stats.articulation_parts,
        stats.stationary_parts,
        stats.note_parts,
        stats.vibrato_parts,
        stats.timbre_models,
        stats.total_frame_refs
    );

    if show_tree {
        println!("\n--- DDI Tree (depth <= 2) ---");
        print_tree(&ddi.root, 0, 2);
    }

    if let Some(query) = unit_query {
        let matches = ddi.find_parts_matching(query);
        println!(
            "\n--- Units matching {:?} (total={}) ---",
            query,
            matches.len()
        );
        let mut ddb = match &bundle.ddb_path {
            Some(p) => Some(DdbReader::open(p).map_err(|e| e.to_string())?),
            None => None,
        };
        for (path_str, part) in matches.iter().take(5) {
            let meta = part.part_meta.as_ref().expect("part_meta present");
            println!(
                "  {} [{}] frames={} snd_samples={} first_off=0x{:x}",
                path_str,
                part.tag_str(),
                meta.frame_offsets.len(),
                meta.snd_sample_count,
                meta.frame_offsets[0]
            );
            if let Some(reader) = ddb.as_mut() {
                let mid = meta.frame_offsets[meta.frame_offsets.len() / 2];
                match reader.read_chunk_at(mid).map_err(|e| e.to_string())? {
                    DdbChunk::Frm2(frm) => {
                        let harm = frm.active_harmonics();
                        let top3: Vec<String> = harm
                            .iter()
                            .take(3)
                            .map(|(f, a, p)| format!("({f:.1}Hz, {a:.1}dB, {p:.2}rad)"))
                            .collect();
                        println!(
                            "    mid FRM2 @ 0x{mid:x}: sz={} F0={:?} Hz, active_harm={}, top3=[{}]",
                            frm.chunk_size,
                            frm.f0_hz,
                            harm.len(),
                            top3.join(", ")
                        );
                    }
                    DdbChunk::Snd(snd) => {
                        println!(
                            "    mid SND  @ 0x{mid:x}: sr={} Hz, ch={}, samples={}",
                            snd.sample_rate,
                            snd.channels,
                            snd.samples.len()
                        );
                    }
                    DdbChunk::Unknown { tag, size } => {
                        println!("    mid chunk @ 0x{mid:x}: tag={tag:?} sz={size}");
                    }
                }
            }
        }
    }

    Ok(())
}

fn cmd_inspect_exp(path: &str) -> Result<(), String> {
    let cat = ExpressionCatalog::load_from_expdbdir(path).map_err(|e| e.to_string())?;
    println!("expdb      : {path}");
    println!("exp name   : {}", cat.exp_db_name);
    println!("vibratos   : {} presets", cat.vibratos.len());
    let mut ids: Vec<u8> = cat.vibratos.keys().copied().collect();
    ids.sort_unstable();
    for id in ids.into_iter().take(6) {
        let p = &cat.vibratos[&id];
        println!(
            "  [{id:2}] {:<18} ({}) len={} depth={}->{} rate={}->{}",
            p.display_name,
            p.aic_filename,
            p.length_ticks,
            p.start_depth,
            p.end_depth,
            p.start_rate,
            p.end_rate
        );
    }
    if let Some(bin) = &cat.binary_index {
        println!(
            "expa2.ddi  : {} bytes, TMM={}, VIB={}, ENV_curves={}",
            bin.total_bytes,
            bin.timbre_model_count,
            bin.vibrato_group_count,
            bin.env_curves.len()
        );
    }
    Ok(())
}

fn cmd_sing(args: &[String]) -> Result<(), String> {
    let mut voice_dir: Option<&str> = None;
    let mut phonemes_arg: Option<&str> = None;
    let mut notes_arg: Option<&str> = None;
    let mut out_wav: Option<&str> = None;
    let mut bpm = 120.0_f64;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--voice" => {
                i += 1;
                voice_dir = args.get(i).map(String::as_str);
            }
            "--phonemes" => {
                i += 1;
                phonemes_arg = args.get(i).map(String::as_str);
            }
            "--notes" => {
                i += 1;
                notes_arg = args.get(i).map(String::as_str);
            }
            "--bpm" => {
                i += 1;
                bpm = args
                    .get(i)
                    .ok_or_else(|| "missing value after --bpm".to_string())?
                    .parse::<f64>()
                    .map_err(|e| e.to_string())?;
            }
            "-o" | "--out" => {
                i += 1;
                out_wav = args.get(i).map(String::as_str);
            }
            other => return Err(format!("unknown sing option: {other}")),
        }
        i += 1;
    }

    let voice_dir = voice_dir.ok_or("missing --voice <dir>")?;
    let out_wav = out_wav.ok_or("missing -o <out.wav>")?;
    let ph_list: Vec<&str> = phonemes_arg
        .unwrap_or("a,i,M,e,o")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let midi_list: Vec<u8> = notes_arg
        .unwrap_or("60,62,64,65,67")
        .split(',')
        .map(|s| s.trim().parse::<u8>().map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;

    let mut notes = Vec::with_capacity(ph_list.len());
    for (idx, ph) in ph_list.iter().enumerate() {
        let midi = midi_list.get(idx).copied().unwrap_or(*midi_list.last().unwrap_or(&60));
        notes.push(NoteEvent {
            tick: (idx as i64) * 480,
            duration: 460,
            note: MidiNote(midi),
            velocity: 72,
            lyric: (*ph).to_string(),
            phonemes: (*ph).to_string(),
            phoneme_locked: true,
            style: NoteStyle::default(),
        });
    }

    let part = MusicalPart {
        pos_tick: 0,
        play_time: (ph_list.len() as i64) * 480,
        name: "cli-sing".into(),
        singers: vec![],
        notes,
        controls: vec![],
    };

    let stream = compile_musical_part(
        &part,
        &[TempoEvent { tick: 0, bpm }],
        DEFAULT_TICKS_PER_BEAT,
    );

    let mut session = VocaloidSession::new(DEFAULT_SAMPLE_RATE);
    let (pcm, stats, voice_name) = session
        .render_stream_i16(voice_dir, &stream, 250.0)
        .map_err(|e| e.to_string())?;
    write_mono_wav_i16(out_wav, DEFAULT_SAMPLE_RATE, &pcm).map_err(|e| e.to_string())?;
    report_audio_stats(&voice_name, &stats, out_wav);
    Ok(())
}

fn cmd_g2p(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err("missing <lyric> [lyric...]".into());
    }
    let g2p = JapanesePhonemizer;
    for tok in args {
        let ph = g2p
            .lyric_to_phoneme(tok)
            .unwrap_or_else(|| g2p.default_phoneme().to_string());
        println!("{tok}\t{ph}");
    }
    Ok(())
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn cmd_list_voices(args: &[String]) -> Result<(), String> {
    let root = args.first().ok_or("missing <voicedb-root>")?;
    let as_json = args.iter().skip(1).any(|a| a == "--json");
    let voices = discover_voicebanks(root);
    if as_json {
        println!("[");
        for (idx, v) in voices.iter().enumerate() {
            let comma = if idx + 1 < voices.len() { "," } else { "" };
            println!(
                "  {{\"voice_name\": \"{}\", \"comp_id\": \"{}\", \"root_dir\": \"{}\", \"ddi_bytes\": {}, \"ddb_bytes\": {}}}{comma}",
                json_escape(&v.voice_name),
                json_escape(&v.comp_id),
                json_escape(&v.root_dir.display().to_string()),
                v.ddi_bytes,
                v.ddb_bytes
            );
        }
        println!("]");
    } else {
        println!("Found {} voicebank(s) under {root}:", voices.len());
        for v in &voices {
            println!(
                "  {:<18} | compID={:<18} | ddi={:>7} B | ddb={:>6.1} MiB | {}",
                v.voice_name,
                v.comp_id,
                v.ddi_bytes,
                (v.ddb_bytes as f64) / (1024.0 * 1024.0),
                v.root_dir.display()
            );
        }
    }
    Ok(())
}

fn cmd_render_vsqx(args: &[String]) -> Result<(), String> {
    let vsqx_path = args.first().ok_or("missing <project.vsqx>")?;
    let mut voice_dir: Option<&str> = None;
    let mut out_wav: Option<&str> = None;
    let mut track_idx: usize = 0;
    let mut keep_lead_in = false;
    let mut as_json = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--voice" => {
                i += 1;
                voice_dir = args.get(i).map(String::as_str);
            }
            "--track" => {
                i += 1;
                track_idx = args
                    .get(i)
                    .ok_or("missing value after --track")?
                    .parse::<usize>()
                    .map_err(|e| e.to_string())?;
            }
            "--keep-lead-in" => keep_lead_in = true,
            "--json" => as_json = true,
            "-o" | "--out" => {
                i += 1;
                out_wav = args.get(i).map(String::as_str);
            }
            other => return Err(format!("unknown render-vsqx option: {other}")),
        }
        i += 1;
    }

    let voice_dir = voice_dir.ok_or("missing --voice <dir>")?;
    let out_wav = out_wav.ok_or("missing -o <out.wav>")?;

    let proj = VsqxProject::from_file(vsqx_path).map_err(|e| e.to_string())?;
    let stream = compile_project_track(&proj, track_idx, !keep_lead_in)
        .ok_or_else(|| format!("track {track_idx} not found in {vsqx_path}"))?;

    let mut session = VocaloidSession::new(DEFAULT_SAMPLE_RATE);
    let (pcm, stats, voice_name) = session
        .render_stream_i16(voice_dir, &stream, 350.0)
        .map_err(|e| e.to_string())?;
    write_mono_wav_i16(out_wav, DEFAULT_SAMPLE_RATE, &pcm).map_err(|e| e.to_string())?;
    if as_json {
        println!(
            "{{\"project\": \"{}\", \"track\": {}, \"events\": {}, \"voice\": \"{}\", \"sample_rate\": {}, \"samples\": {}, \"duration_s\": {:.3}, \"peak_dbfs\": {:.2}, \"rms_dbfs\": {:.2}, \"render_ms\": {:.1}, \"realtime_factor\": {:.1}, \"out_wav\": \"{}\"}}",
            json_escape(&proj.seq_name),
            track_idx,
            stream.events.len(),
            json_escape(&voice_name),
            stats.sample_rate,
            stats.sample_count,
            stats.duration_s,
            stats.peak_dbfs,
            stats.rms_dbfs,
            stats.render_ms,
            stats.realtime_factor,
            json_escape(out_wav),
        );
    } else {
        println!(
            "project    : {:?} (track {}, {} events)",
            proj.seq_name,
            track_idx,
            stream.events.len()
        );
        report_audio_stats(&voice_name, &stats, out_wav);
    }
    Ok(())
}

fn report_audio_stats(voice_name: &str, stats: &RenderStats, out_wav: &str) {
    println!(
        "rendered   : voice={voice_name}, {} samples ({:.2}s), peak={:.2} dBFS, rms={:.2} dBFS, render={:.0}ms ({:.1}x RT) -> {out_wav}",
        stats.sample_count,
        stats.duration_s,
        stats.peak_dbfs,
        stats.rms_dbfs,
        stats.render_ms,
        stats.realtime_factor
    );
}

fn cmd_render_smoke(out_wav: &str) -> Result<(), String> {
    let part = MusicalPart {
        pos_tick: 0,
        play_time: 1920,
        name: "smoke".into(),
        singers: vec![],
        notes: vec![
            NoteEvent {
                tick: 0,
                duration: 480,
                note: MidiNote(60),
                velocity: 96,
                lyric: "あ".into(),
                phonemes: "a".into(),
                phoneme_locked: true,
                style: NoteStyle::default(),
            },
            NoteEvent {
                tick: 480,
                duration: 480,
                note: MidiNote(64),
                velocity: 96,
                lyric: "い".into(),
                phonemes: "i".into(),
                phoneme_locked: true,
                style: NoteStyle::default(),
            },
            NoteEvent {
                tick: 960,
                duration: 960,
                note: MidiNote(67),
                velocity: 100,
                lyric: "ら".into(),
                phonemes: "4 a".into(),
                phoneme_locked: true,
                style: NoteStyle::default(),
            },
        ],
        controls: vec![],
    };

    let stream = compile_musical_part(
        &part,
        &[TempoEvent {
            tick: 0,
            bpm: 120.0,
        }],
        DEFAULT_TICKS_PER_BEAT,
    );

    let mut engine = DseEngine::new(DseStaticConfig::default());
    engine.load_stream(stream);
    let pcm = engine.render_stream_i16(2200.0);
    write_mono_wav_i16(out_wav, DEFAULT_SAMPLE_RATE, &pcm).map_err(|e| e.to_string())?;
    let stats = RenderStats::from_pcm_i16(DEFAULT_SAMPLE_RATE, &pcm, 0.001);
    report_audio_stats("smoke-osc", &stats, out_wav);
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    let result = match args.get(1).map(String::as_str) {
        Some("info") => {
            cmd_info();
            Ok(())
        }
        Some("g2p") => cmd_g2p(&args[2..]),
        Some("list-voices") => cmd_list_voices(&args[2..]),
        Some("inspect-vsqx") => match args.get(2) {
            Some(path) => cmd_inspect_vsqx(path),
            None => Err("missing <project.vsqx>".into()),
        },
        Some("inspect-db") => cmd_inspect_db(&args[2..]),
        Some("inspect-exp") => match args.get(2) {
            Some(path) => cmd_inspect_exp(path),
            None => Err("missing <expdbdir>".into()),
        },
        Some("sing") => cmd_sing(&args[2..]),
        Some("render-vsqx") => cmd_render_vsqx(&args[2..]),
        Some("render-smoke") => match args.get(2) {
            Some(out) => cmd_render_smoke(out),
            None => Err("missing <output.wav>".into()),
        },
        _ => {
            print_usage();
            return ExitCode::from(2);
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

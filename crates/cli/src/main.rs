//! Headless CLI entry point for `vocaloid-reimpl`.
//!
//! All synthesis logic lives in the library crates (`v3-*`) so future GUI editors,
//! DAW plugins, or MCP servers can embed the exact same pipeline.

use std::env;
use std::process::ExitCode;
use v3_core::{
    DEFAULT_SAMPLE_RATE, DEFAULT_TICKS_PER_BEAT, MidiNote, NoteEvent, TempoEvent, write_mono_wav_i16,
};
use v3_daisy::compile_musical_part;
use v3_dbm::{DdbChunk, DdbReader, DdiChunk, DdiFile, VvdMetadata, discover_voicebank_bundle};
use v3_dse::{DseEngine, DseStaticConfig};
use v3_g2p::{JapanesePhonemizer, Phonemizer};
use v3_vsqx::{MusicalPart, inspect_vsqx_file};

fn print_usage() {
    eprintln!(
        "v3-reimpl - Clean-room VOCALOID3 synthesis engine CLI\n\n\
         USAGE:\n\
           v3-reimpl info\n\
           v3-reimpl inspect-vsqx <project.vsqx>\n\
           v3-reimpl inspect-db <voicebank-compid-dir> [--tree] [--unit <phoneme>]\n\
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
    let summary = inspect_vsqx_file(path).map_err(|e| e.to_string())?;
    println!("path          : {path}");
    println!("version       : {:?}", summary.version);
    println!("size          : {} bytes", summary.byte_len);
    println!("masterTrack   : {}", summary.has_master_track);
    println!("vsTrack tags  : {}", summary.vs_track_tags);
    println!("part tags     : {}", summary.musical_part_tags);
    println!("note tags     : {}", summary.note_tags);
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
        println!("\n--- Units matching {:?} (total={}) ---", query, matches.len());
        let mut ddb = match &bundle.ddb_path {
            Some(p) => Some(DdbReader::open(p).map_err(|e| e.to_string())?),
            None => None,
        };
        for (path_str, part) in matches.iter().take(5) {
            let meta = part.part_meta.as_ref().expect("part_meta present");
            println!(
                "  {} [{}] frames={} first_off=0x{:x}",
                path_str,
                part.tag_str(),
                meta.frame_offsets.len(),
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

fn cmd_render_smoke(out_wav: &str) -> Result<(), String> {
    let part = MusicalPart {
        pos_tick: 0,
        play_time: 1920,
        name: "smoke".into(),
        notes: vec![
            NoteEvent {
                tick: 0,
                duration: 480,
                note: MidiNote(60),
                velocity: 96,
                lyric: "あ".into(),
                phonemes: "a".into(),
                phoneme_locked: true,
            },
            NoteEvent {
                tick: 480,
                duration: 480,
                note: MidiNote(64),
                velocity: 96,
                lyric: "い".into(),
                phonemes: "i".into(),
                phoneme_locked: true,
            },
            NoteEvent {
                tick: 960,
                duration: 960,
                note: MidiNote(67),
                velocity: 100,
                lyric: "ら".into(),
                phonemes: "4 a".into(),
                phoneme_locked: true,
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
    println!(
        "rendered {} samples ({:.2}s) -> {out_wav}",
        pcm.len(),
        (pcm.len() as f64) / f64::from(DEFAULT_SAMPLE_RATE)
    );
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    let result = match args.get(1).map(String::as_str) {
        Some("info") => {
            cmd_info();
            Ok(())
        }
        Some("inspect-vsqx") => match args.get(2) {
            Some(path) => cmd_inspect_vsqx(path),
            None => Err("missing <project.vsqx>".into()),
        },
        Some("inspect-db") => cmd_inspect_db(&args[2..]),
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

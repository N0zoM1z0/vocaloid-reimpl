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
use v3_dbm::{FileMagic, discover_voicebank_bundle};
use v3_dse::{DseEngine, DseStaticConfig};
use v3_g2p::{JapanesePhonemizer, Phonemizer};
use v3_vsqx::{MusicalPart, inspect_vsqx_file};

fn print_usage() {
    eprintln!(
        "v3-reimpl - Clean-room VOCALOID3 synthesis engine CLI\n\n\
         USAGE:\n\
           v3-reimpl info\n\
           v3-reimpl inspect-vsqx <project.vsqx>\n\
           v3-reimpl inspect-db <voicebank-compid-dir>\n\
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

fn cmd_inspect_db(dir: &str) -> Result<(), String> {
    let bundle = discover_voicebank_bundle(dir).map_err(|e| e.to_string())?;
    println!("root : {}", bundle.root_dir.display());
    for (label, path, bytes) in [
        ("vvd", &bundle.vvd_path, bundle.vvd_bytes),
        ("ddi", &bundle.ddi_path, bundle.ddi_bytes),
        ("ddb", &bundle.ddb_path, bundle.ddb_bytes),
    ] {
        match path {
            Some(p) => {
                let magic = FileMagic::read_prefix(p, 16).map_err(|e| e.to_string())?;
                println!(
                    "{label:4} : {} ({bytes} bytes) magic={:02x?} ascii=\"{}\"",
                    p.display(),
                    magic.bytes,
                    magic.ascii_preview
                );
            }
            None => println!("{label:4} : <not found>"),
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
        Some("inspect-db") => match args.get(2) {
            Some(dir) => cmd_inspect_db(dir),
            None => Err("missing <voicebank-compid-dir>".into()),
        },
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

//! Clean-room Daisy MIDI event stream representation and score compiler.
//!
//! Mirrors the compilation responsibilities of `DSCL3.dll`
//! (`CxDaisyMidiFile::EncodeMusicalPart` -> `CDaisyMidiBuffer` + `tagSequenceTimeMap`).

pub mod nrpn;

use v3_core::{ControlKind, MidiNote, NoteStyle, TempoEvent, Tick};
use v3_g2p::{JapanesePhonemizer, Phonemizer};
use v3_vsqx::{MusicalPart, VsqxProject};

pub use nrpn::{
    DaisyNrpnDecoder, DseMidiPacket, encode_event_to_nrpn, encode_stream_to_hop_packets,
};

/// Timestamped synthesis event consumed by the DSE engine.
#[derive(Debug, Clone, PartialEq)]
pub enum DaisyEvent {
    NoteOn {
        time_ms: f64,
        duration_ms: f64,
        note: MidiNote,
        velocity: u8,
        phonemes: String,
        style: NoteStyle,
    },
    ControlChange {
        time_ms: f64,
        kind: ControlKind,
        value: i32,
    },
    SingerChange {
        time_ms: f64,
        bank_select: u8,
        program_change: u8,
    },
}

impl DaisyEvent {
    pub fn time_ms(&self) -> f64 {
        match self {
            Self::NoteOn { time_ms, .. }
            | Self::ControlChange { time_ms, .. }
            | Self::SingerChange { time_ms, .. } => *time_ms,
        }
    }
}

/// Compiled sequence of synthesis events ordered monotonically by time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DaisyStream {
    pub part_start_ms: f64,
    pub events: Vec<DaisyEvent>,
}

/// Piecewise-constant tempo integrator matching `DSCL3.dll`'s `tagSequenceTimeMap`.
#[derive(Debug, Clone)]
pub struct TempoMap {
    ticks_per_beat: u32,
    /// `(start_tick, start_ms, bpm)` sorted ascending by `start_tick`.
    segments: Vec<(Tick, f64, f64)>,
}

impl TempoMap {
    pub fn new(tempos: &[TempoEvent], ticks_per_beat: u32) -> Self {
        let mut sorted = tempos.to_vec();
        sorted.sort_by_key(|t| t.tick);
        if sorted.is_empty() || sorted[0].tick > 0 {
            let initial_bpm = sorted.first().map(|t| t.bpm).unwrap_or(120.0);
            sorted.insert(
                0,
                TempoEvent {
                    tick: 0,
                    bpm: initial_bpm,
                },
            );
        }

        let mut segments = Vec::with_capacity(sorted.len());
        let mut acc_ms = 0.0_f64;
        let mut prev_tick = 0_i64;
        let mut prev_bpm = sorted[0].bpm.max(1.0);

        for ev in sorted {
            let dt = (ev.tick - prev_tick).max(0) as f64;
            acc_ms += (dt / f64::from(ticks_per_beat)) * (60_000.0 / prev_bpm);
            let bpm = ev.bpm.max(1.0);
            segments.push((ev.tick, acc_ms, bpm));
            prev_tick = ev.tick;
            prev_bpm = bpm;
        }

        Self {
            ticks_per_beat,
            segments,
        }
    }

    /// Convert an absolute musical tick to milliseconds.
    pub fn tick_to_ms(&self, tick: Tick) -> f64 {
        let idx = self
            .segments
            .partition_point(|&(t, _, _)| t <= tick)
            .saturating_sub(1);
        let (seg_tick, seg_ms, bpm) = self.segments[idx];
        let dt = (tick - seg_tick) as f64;
        seg_ms + (dt / f64::from(self.ticks_per_beat)) * (60_000.0 / bpm)
    }
}

/// Convert musical ticks into milliseconds under a constant-BPM map.
pub fn ticks_to_ms_simple(tick: Tick, bpm: f64, ticks_per_beat: u32) -> f64 {
    let beats = (tick as f64) / f64::from(ticks_per_beat);
    beats * (60_000.0 / bpm)
}

/// Compile a single [`MusicalPart`] (with part-relative ticks shifted by `part.pos_tick`)
/// into an ordered [`DaisyStream`].
pub fn compile_musical_part(
    part: &MusicalPart,
    tempos: &[TempoEvent],
    ticks_per_beat: u32,
) -> DaisyStream {
    let tmap = TempoMap::new(tempos, ticks_per_beat);
    let part_start_ms = tmap.tick_to_ms(part.pos_tick);
    let mut events = Vec::with_capacity(part.notes.len() + part.controls.len() + part.singers.len());

    for singer in &part.singers {
        events.push(DaisyEvent::SingerChange {
            time_ms: tmap.tick_to_ms(part.pos_tick + singer.tick),
            bank_select: singer.bank_select,
            program_change: singer.program_change,
        });
    }

    let g2p = JapanesePhonemizer;
    for note in &part.notes {
        let abs_start = part.pos_tick + note.tick;
        let abs_end = abs_start + note.duration;
        let start_ms = tmap.tick_to_ms(abs_start);
        let end_ms = tmap.tick_to_ms(abs_end);
        let phonemes = if note.phonemes.trim().is_empty() {
            g2p.lyric_to_phoneme(&note.lyric)
                .unwrap_or_else(|| g2p.default_phoneme().to_string())
        } else {
            note.phonemes.clone()
        };
        events.push(DaisyEvent::NoteOn {
            time_ms: start_ms,
            duration_ms: (end_ms - start_ms).max(1.0),
            note: note.note,
            velocity: note.velocity,
            phonemes,
            style: note.style.clone(),
        });
    }

    for ctrl in &part.controls {
        events.push(DaisyEvent::ControlChange {
            time_ms: tmap.tick_to_ms(part.pos_tick + ctrl.tick),
            kind: ctrl.kind,
            value: ctrl.value,
        });
    }

    events.sort_by(|a, b| a.time_ms().total_cmp(&b.time_ms()));

    DaisyStream {
        part_start_ms,
        events,
    }
}

/// Compile all musical parts in `project.tracks[track_idx]` into one unified [`DaisyStream`].
///
/// If `trim_leading_silence` is true, shifts timestamps so the first note starts at `100 ms`.
pub fn compile_project_track(
    project: &VsqxProject,
    track_idx: usize,
    trim_leading_silence: bool,
) -> Option<DaisyStream> {
    let track = project.tracks.get(track_idx)?;
    let mut combined = Vec::new();
    for part in &track.parts {
        let mut s = compile_musical_part(part, &project.tempos, project.resolution);
        combined.append(&mut s.events);
    }
    combined.sort_by(|a, b| a.time_ms().total_cmp(&b.time_ms()));

    if trim_leading_silence
        && let Some(first_note_ms) = combined.iter().find_map(|e| match e {
            DaisyEvent::NoteOn { time_ms, .. } => Some(*time_ms),
            _ => None,
        })
        && first_note_ms > 150.0
    {
        let shift = first_note_ms - 100.0;
        for ev in &mut combined {
            match ev {
                DaisyEvent::NoteOn { time_ms, .. }
                | DaisyEvent::ControlChange { time_ms, .. }
                | DaisyEvent::SingerChange { time_ms, .. } => {
                    *time_ms = (*time_ms - shift).max(0.0);
                }
            }
        }
    }

    Some(DaisyStream {
        part_start_ms: 0.0,
        events: combined,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use v3_core::{DEFAULT_TICKS_PER_BEAT, NoteEvent};

    #[test]
    fn compiles_single_quarter_note_at_120_bpm() {
        let part = MusicalPart {
            pos_tick: 0,
            play_time: 1920,
            name: "smoke".into(),
            singers: vec![],
            notes: vec![NoteEvent {
                tick: 480,
                duration: 480,
                note: MidiNote(69),
                velocity: 64,
                lyric: "あ".into(),
                phonemes: "a".into(),
                phoneme_locked: true,
                style: NoteStyle::default(),
            }],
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
        assert_eq!(stream.events.len(), 1);
        match &stream.events[0] {
            DaisyEvent::NoteOn {
                time_ms,
                duration_ms,
                ..
            } => {
                assert!((*time_ms - 500.0).abs() < 1e-9);
                assert!((*duration_ms - 500.0).abs() < 1e-9);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn piecewise_tempo_map_integrates_tempo_change() {
        // 1 beat @ 120 BPM (500 ms) + 1 beat @ 60 BPM (1000 ms) = 1500 ms
        let tmap = TempoMap::new(
            &[
                TempoEvent {
                    tick: 0,
                    bpm: 120.0,
                },
                TempoEvent {
                    tick: 480,
                    bpm: 60.0,
                },
            ],
            480,
        );
        assert!((tmap.tick_to_ms(480) - 500.0).abs() < 1e-6);
        assert!((tmap.tick_to_ms(960) - 1500.0).abs() < 1e-6);
    }
}

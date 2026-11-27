//! Clean-room Daisy MIDI event stream representation and score compiler.
//!
//! Mirrors the compilation responsibilities of `DSCL3.dll`
//! (`CxDaisyMidiFile::EncodeMusicalPart` -> `CDaisyMidiBuffer`).

use v3_core::{ControlKind, MidiNote, TempoEvent, Tick};
use v3_vsqx::MusicalPart;

/// Timestamped synthesis event consumed by the DSE engine.
#[derive(Debug, Clone, PartialEq)]
pub enum DaisyEvent {
    NoteOn {
        time_ms: f64,
        duration_ms: f64,
        note: MidiNote,
        velocity: u8,
        phonemes: String,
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

/// Compiled sequence of synthesis events ordered monotonically by time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DaisyStream {
    pub part_start_ms: f64,
    pub events: Vec<DaisyEvent>,
}

/// Convert musical ticks into milliseconds under a constant-BPM placeholder map.
///
/// Phase 3 replaces this with the full piecewise tempo-map integrator matching
/// `DSCL3.dll`'s `tagSequenceTimeMap`.
pub fn ticks_to_ms_simple(tick: Tick, bpm: f64, ticks_per_beat: u32) -> f64 {
    let beats = (tick as f64) / f64::from(ticks_per_beat);
    beats * (60_000.0 / bpm)
}

/// Compile a [`MusicalPart`] into an ordered [`DaisyStream`].
pub fn compile_musical_part(
    part: &MusicalPart,
    tempos: &[TempoEvent],
    ticks_per_beat: u32,
) -> DaisyStream {
    let bpm = tempos.first().map(|t| t.bpm).unwrap_or(120.0);
    let part_start_ms = ticks_to_ms_simple(part.pos_tick, bpm, ticks_per_beat);
    let mut events = Vec::with_capacity(part.notes.len() + part.controls.len());

    for note in &part.notes {
        events.push(DaisyEvent::NoteOn {
            time_ms: ticks_to_ms_simple(note.tick, bpm, ticks_per_beat),
            duration_ms: ticks_to_ms_simple(note.duration, bpm, ticks_per_beat),
            note: note.note,
            velocity: note.velocity,
            phonemes: note.phonemes.clone(),
        });
    }

    for ctrl in &part.controls {
        events.push(DaisyEvent::ControlChange {
            time_ms: ticks_to_ms_simple(ctrl.tick, bpm, ticks_per_beat),
            kind: ctrl.kind,
            value: ctrl.value,
        });
    }

    events.sort_by(|a, b| {
        let ta = match a {
            DaisyEvent::NoteOn { time_ms, .. }
            | DaisyEvent::ControlChange { time_ms, .. }
            | DaisyEvent::SingerChange { time_ms, .. } => *time_ms,
        };
        let tb = match b {
            DaisyEvent::NoteOn { time_ms, .. }
            | DaisyEvent::ControlChange { time_ms, .. }
            | DaisyEvent::SingerChange { time_ms, .. } => *time_ms,
        };
        ta.total_cmp(&tb)
    });

    DaisyStream {
        part_start_ms,
        events,
    }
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
            notes: vec![NoteEvent {
                tick: 480,
                duration: 480,
                note: MidiNote(69),
                velocity: 64,
                lyric: "あ".into(),
                phonemes: "a".into(),
                phoneme_locked: true,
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
}

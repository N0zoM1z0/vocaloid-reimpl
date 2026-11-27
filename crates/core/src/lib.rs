//! Shared domain primitives for the clean-room VOCALOID3 reimplementation.

use std::fmt;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

/// Default VOCALOID3 ticks per quarter note (PPQN).
pub const DEFAULT_TICKS_PER_BEAT: u32 = 480;

/// Standard VOCALOID3 engine step size in samples (`DSEDoStepSynthesis`).
pub const DSE_FRAME_SAMPLES: usize = 256;

/// Default VOCALOID3 sample rate in Hz.
pub const DEFAULT_SAMPLE_RATE: u32 = 44_100;

/// Musical tick position relative to a track or part origin.
pub type Tick = i64;

/// MIDI note number (0..=127, where 60 = C4 / middle C).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MidiNote(pub u8);

impl MidiNote {
    /// Convert a MIDI note number to fundamental frequency in Hz (A4 = 440 Hz).
    pub fn to_hz(self) -> f64 {
        440.0 * 2.0_f64.powf((f64::from(self.0) - 69.0) / 12.0)
    }
}

/// Control curve identifier matching VOCALOID3 musical part controllers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ControlKind {
    /// Dynamics (DYN, 0..=127, default 64).
    Dyn,
    /// Breathiness (BRE, 0..=127, default 0).
    Bre,
    /// Brightness (BRI, 0..=127, default 64).
    Bri,
    /// Clearness (CLE, 0..=127, default 0).
    Cle,
    /// Opening (OPE, 0..=127, default 127).
    Ope,
    /// Gender factor (GEN, 0..=127, default 64).
    Gen,
    /// Portamento timing (POR, 0..=127, default 64).
    Por,
    /// Pitch bend sensitivity in semitones (PBS, 1..=24, default 2).
    Pbs,
    /// Pitch bend (PIT, -8192..=8191, default 0).
    Pit,
}

/// A single timed controller breakpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlPoint {
    pub tick: Tick,
    pub kind: ControlKind,
    pub value: i32,
}

/// Expressive per-note style attributes (`<noteStyle>` in VSQ3 / `<nStyle>` in VSQ4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteStyle {
    pub accent: u8,
    pub decay: u8,
    pub opening: u8,
    /// Pitch bend attack scoop depth (`0..=100`, VOCALOID3 default `8`).
    pub bend_dep: u8,
    /// Pitch bend attack scoop length as percentage of note (`0..=100`, default `0`).
    pub bend_len: u8,
    /// Enable rising portamento glide into note onset (`risePort`).
    pub rise_port: bool,
    /// Enable falling portamento glide at note offset (`fallPort`).
    pub fall_port: bool,
    /// Vibrato length as percentage of note duration (`0..=100`).
    pub vib_len: u8,
    /// Vibrato preset type (`0` = none, `1..=16` = VOCALOID vibrato presets).
    pub vib_type: u8,
    /// Normalized vibrato depth envelope `(pos_nrm_0_to_65536, value_0_to_127)`.
    pub vib_dep: Vec<(u32, u8)>,
    /// Normalized vibrato rate envelope `(pos_nrm_0_to_65536, value_0_to_127)`.
    pub vib_rate: Vec<(u32, u8)>,
}

impl Default for NoteStyle {
    fn default() -> Self {
        Self {
            accent: 50,
            decay: 50,
            opening: 127,
            bend_dep: 8,
            bend_len: 0,
            rise_port: false,
            fall_port: false,
            vib_len: 0,
            vib_type: 0,
            vib_dep: Vec::new(),
            vib_rate: Vec::new(),
        }
    }
}

/// A single vocal note event inside a musical part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteEvent {
    pub tick: Tick,
    pub duration: Tick,
    pub note: MidiNote,
    pub velocity: u8,
    pub lyric: String,
    pub phonemes: String,
    pub phoneme_locked: bool,
    pub style: NoteStyle,
}

/// A tempo change event in the master track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TempoEvent {
    pub tick: Tick,
    /// Tempo in beats per minute.
    pub bpm: f64,
}

/// A time signature event in the master track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeSignature {
    pub bar: u32,
    pub numerator: u8,
    pub denominator: u8,
}

/// Top-level clean-room error type shared across crates.
#[derive(Debug)]
pub enum V3Error {
    Io(io::Error),
    InvalidFormat(String),
    Unsupported(String),
}

impl fmt::Display for V3Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::InvalidFormat(msg) => write!(f, "invalid format: {msg}"),
            Self::Unsupported(msg) => write!(f, "unsupported: {msg}"),
        }
    }
}

impl std::error::Error for V3Error {}

impl From<io::Error> for V3Error {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// Encode 16-bit signed PCM (`num_channels` = 1 mono or 2 interleaved stereo) into RIFF/WAVE bytes.
pub fn encode_wav_i16(
    sample_rate: u32,
    num_channels: u16,
    samples: &[i16],
) -> Result<Vec<u8>, V3Error> {
    if num_channels == 0 {
        return Err(V3Error::InvalidFormat("WAV num_channels must be >= 1".into()));
    }
    let bits_per_sample: u16 = 16;
    let byte_rate: u32 = sample_rate * u32::from(num_channels) * u32::from(bits_per_sample / 8);
    let block_align: u16 = num_channels * (bits_per_sample / 8);
    let data_bytes: u32 = u32::try_from(samples.len() * 2)
        .map_err(|_| V3Error::InvalidFormat("WAV payload exceeds 4 GiB RIFF limit".into()))?;
    let riff_size: u32 = 36 + data_bytes;

    let mut buf = Vec::with_capacity(44 + samples.len() * 2);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_size.to_le_bytes());
    buf.extend_from_slice(b"WAVE");

    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&num_channels.to_le_bytes());
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&block_align.to_le_bytes());
    buf.extend_from_slice(&bits_per_sample.to_le_bytes());

    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for &sample in samples {
        buf.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(buf)
}

/// Write mono 16-bit signed PCM audio to a standard RIFF/WAVE file.
pub fn write_mono_wav_i16(
    path: impl AsRef<Path>,
    sample_rate: u32,
    samples: &[i16],
) -> Result<(), V3Error> {
    let bytes = encode_wav_i16(sample_rate, 1, samples)?;
    let mut file = File::create(path)?;
    file.write_all(&bytes)?;
    file.flush()?;
    Ok(())
}

/// Write interleaved stereo (L, R, L, R, ...) 16-bit signed PCM audio to a standard RIFF/WAVE file.
pub fn write_stereo_wav_i16(
    path: impl AsRef<Path>,
    sample_rate: u32,
    interleaved_lr: &[i16],
) -> Result<(), V3Error> {
    if !interleaved_lr.len().is_multiple_of(2) {
        return Err(V3Error::InvalidFormat(
            "stereo WAV sample buffer must have an even number of samples".into(),
        ));
    }
    let bytes = encode_wav_i16(sample_rate, 2, interleaved_lr)?;
    let mut file = File::create(path)?;
    file.write_all(&bytes)?;
    file.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn midi_a4_is_440hz() {
        let hz = MidiNote(69).to_hz();
        assert!((hz - 440.0).abs() < 1e-9);
    }

    #[test]
    fn write_wav_header_has_expected_size() {
        let dir = std::env::temp_dir();
        let path = dir.join("v3_core_smoke_test.wav");
        let samples = vec![0i16; DSE_FRAME_SAMPLES];
        write_mono_wav_i16(&path, DEFAULT_SAMPLE_RATE, &samples).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(bytes.len(), 44 + DSE_FRAME_SAMPLES * 2);
    }

    #[test]
    fn write_stereo_wav_header_has_2_channels() {
        let dir = std::env::temp_dir();
        let path = dir.join("v3_core_stereo_test.wav");
        let lr = vec![1000i16, -1000i16, 2000i16, -2000i16];
        write_stereo_wav_i16(&path, DEFAULT_SAMPLE_RATE, &lr).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(u16::from_le_bytes([bytes[22], bytes[23]]), 2);
        assert_eq!(bytes.len(), 44 + lr.len() * 2);
    }
}

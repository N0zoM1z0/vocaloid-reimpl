//! Clean-room VOCALOID3 Daisy Synthesis Engine (`DSE3.dll` + `DSE3_DFT.dll`) core.
//!
//! Designed around a pull-based 256-sample frame step model so the exact same
//! engine powers:
//! - offline CLI rendering (`v3-cli`),
//! - drop-in 32-bit Windows `DSE3.dll` compatibility (`v3-dse-ffi`), and
//! - future real-time GUI editors, DAW plugins, or MCP backends.

pub mod fft;
pub mod session;
pub mod sms;
pub mod streaming;
pub mod voice;

use std::f64::consts::TAU;
use v3_core::{DEFAULT_SAMPLE_RATE, DSE_FRAME_SAMPLES, MidiNote};
use v3_daisy::{DaisyEvent, DaisyStream};

pub use session::{
    RenderStats, TrackMixStrip, VocaloidSession, VoiceBankInfo, discover_voicebanks,
    mix_tracks_stereo_i16,
};
pub use sms::SmsSynthesizer;
pub use streaming::StreamingSmsEngine;
pub use voice::{LoadedUnit, VoiceBank};

/// Engine version token expected by `DSCL3.dll` (`CRtSynthesis::CreateDSE`).
pub const DSE_ENGINE_VERSION_TOKEN: f64 = 20_012_012.0;

/// Static engine configuration analogous to `DSESetStaticSetting`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DseStaticConfig {
    pub sample_rate: u32,
    pub frame_samples: usize,
    pub channels: u16,
}

impl Default for DseStaticConfig {
    fn default() -> Self {
        Self {
            sample_rate: DEFAULT_SAMPLE_RATE,
            frame_samples: DSE_FRAME_SAMPLES,
            channels: 1,
        }
    }
}

/// Pull-based synthesis interface designed for CLI, GUI playback, plugins, and FFI.
pub trait StepSynthesizer {
    fn sample_rate(&self) -> u32;
    fn frame_samples(&self) -> usize;
    fn reset(&mut self);
    fn render_frame(&mut self, out: &mut [f32]) -> usize;
}

/// Stateful clean-room DSE engine instance.
///
/// Currently implements a deterministic test-tone / event-envelope vertical slice
/// so the CLI, WAV pipeline, and `v3-dse-ffi` lifecycle can be exercised end-to-end
/// before Phase 2/4 voicebank spectral synthesis replaces the oscillator stage.
#[derive(Debug)]
pub struct DseEngine {
    config: DseStaticConfig,
    running: bool,
    sample_cursor: u64,
    phase: f64,
    stream: DaisyStream,
}

impl DseEngine {
    pub fn new(config: DseStaticConfig) -> Self {
        Self {
            config,
            running: false,
            sample_cursor: 0,
            phase: 0.0,
            stream: DaisyStream::default(),
        }
    }

    pub fn config(&self) -> DseStaticConfig {
        self.config
    }

    pub fn set_static_config(&mut self, config: DseStaticConfig) {
        self.config = config;
    }

    pub fn load_stream(&mut self, stream: DaisyStream) {
        self.stream = stream;
    }

    pub fn start(&mut self) {
        self.running = true;
    }

    pub fn stop(&mut self) {
        self.running = false;
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Render the currently loaded [`DaisyStream`] offline into mono 16-bit PCM.
    pub fn render_stream_i16(&mut self, total_duration_ms: f64) -> Vec<i16> {
        let total_samples = ((total_duration_ms / 1000.0) * f64::from(self.config.sample_rate))
            .ceil()
            .max(0.0) as usize;
        let frame_len = self.config.frame_samples.max(1);
        let mut frame = vec![0.0_f32; frame_len];
        let mut pcm = Vec::with_capacity(total_samples);

        self.reset();
        self.start();
        while pcm.len() < total_samples {
            let remaining = total_samples - pcm.len();
            let take = remaining.min(frame_len);
            self.render_frame(&mut frame[..take]);
            for &s in &frame[..take] {
                let clamped = s.clamp(-1.0, 1.0);
                pcm.push((clamped * f32::from(i16::MAX)).round() as i16);
            }
        }
        self.stop();
        pcm
    }

    fn active_note_at_ms(&self, t_ms: f64) -> Option<(MidiNote, f64)> {
        for ev in &self.stream.events {
            if let DaisyEvent::NoteOn {
                time_ms,
                duration_ms,
                note,
                velocity,
                ..
            } = ev
                && t_ms >= *time_ms
                && t_ms < *time_ms + *duration_ms
            {
                let amp = (f64::from(*velocity) / 127.0) * 0.25;
                return Some((*note, amp));
            }
        }
        None
    }
}

impl StepSynthesizer for DseEngine {
    fn sample_rate(&self) -> u32 {
        self.config.sample_rate
    }

    fn frame_samples(&self) -> usize {
        self.config.frame_samples
    }

    fn reset(&mut self) {
        self.sample_cursor = 0;
        self.phase = 0.0;
    }

    fn render_frame(&mut self, out: &mut [f32]) -> usize {
        if !self.running {
            out.fill(0.0);
            return out.len();
        }
        let sr = f64::from(self.config.sample_rate.max(1));
        for sample in out.iter_mut() {
            let t_ms = (self.sample_cursor as f64) * 1000.0 / sr;
            if let Some((note, amp)) = self.active_note_at_ms(t_ms) {
                let freq = note.to_hz();
                self.phase = (self.phase + TAU * freq / sr) % TAU;
                *sample = (self.phase.sin() * amp) as f32;
            } else {
                *sample = 0.0;
            }
            self.sample_cursor += 1;
        }
        out.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use v3_core::NoteStyle;

    #[test]
    fn renders_non_silent_smoke_tone() {
        let mut engine = DseEngine::new(DseStaticConfig::default());
        engine.load_stream(DaisyStream {
            part_start_ms: 0.0,
            events: vec![DaisyEvent::NoteOn {
                time_ms: 0.0,
                duration_ms: 200.0,
                note: MidiNote(69),
                velocity: 100,
                phonemes: "a".into(),
                style: NoteStyle::default(),
            }],
        });
        let pcm = engine.render_stream_i16(250.0);
        let peak = pcm.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        assert!(peak > 1000, "expected non-silent signal, got peak={peak}");
    }
}

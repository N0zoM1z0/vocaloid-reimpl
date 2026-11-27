//! High-level reusable synthesis session & voicebank discovery API.
//!
//! Provides a clean, zero-boilerplate facade over [`VoiceBank`], [`SmsSynthesizer`], and
//! [`StreamingSmsEngine`] for downstream GUI editors (`egui` / Tauri), DAW plugins (`nih-plug` /
//! CLAP), MCP servers, and CLI tools without exposing internal SMS/DDB details.

use crate::sms::SmsSynthesizer;
use crate::streaming::StreamingSmsEngine;
use crate::voice::VoiceBank;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;
use v3_core::{DEFAULT_SAMPLE_RATE, V3Error};
use v3_daisy::DaisyStream;
use v3_dbm::{VvdMetadata, discover_voicebank_bundle};

/// Summary metadata for a discovered local VOCALOID3 voicebank.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceBankInfo {
    pub comp_id: String,
    pub voice_name: String,
    pub root_dir: PathBuf,
    pub ddi_bytes: u64,
    pub ddb_bytes: u64,
}

/// Quantitative summary returned after rendering a [`DaisyStream`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderStats {
    pub sample_rate: u32,
    pub sample_count: usize,
    pub duration_s: f64,
    pub peak_dbfs: f64,
    pub rms_dbfs: f64,
    pub render_ms: f64,
    pub realtime_factor: f64,
}

impl RenderStats {
    /// Compute loudness and throughput statistics from rendered mono 16-bit PCM.
    pub fn from_pcm_i16(sample_rate: u32, pcm: &[i16], elapsed_s: f64) -> Self {
        let peak = pcm
            .iter()
            .map(|s| f64::from(s.unsigned_abs()) / 32_768.0)
            .fold(0.0_f64, f64::max);
        let rms = if pcm.is_empty() {
            0.0
        } else {
            let sum_sq: f64 = pcm
                .iter()
                .map(|&s| {
                    let v = f64::from(s) / 32_768.0;
                    v * v
                })
                .sum();
            (sum_sq / (pcm.len() as f64)).sqrt()
        };
        let duration_s = (pcm.len() as f64) / f64::from(sample_rate.max(1));
        let render_ms = elapsed_s * 1000.0;
        let realtime_factor = duration_s / elapsed_s.max(1e-6);
        Self {
            sample_rate,
            sample_count: pcm.len(),
            duration_s,
            peak_dbfs: 20.0 * peak.max(1e-12).log10(),
            rms_dbfs: 20.0 * rms.max(1e-12).log10(),
            render_ms,
            realtime_factor,
        }
    }
}

/// Recursively discover all installed VOCALOID3 voicebanks under `search_root`.
pub fn discover_voicebanks(search_root: impl AsRef<Path>) -> Vec<VoiceBankInfo> {
    let mut found = Vec::new();
    scan_voicebanks_rec(search_root.as_ref(), 4, &mut found);
    found.sort_by(|a, b| a.voice_name.cmp(&b.voice_name).then(a.comp_id.cmp(&b.comp_id)));
    found
}

fn scan_voicebanks_rec(dir: &Path, depth: usize, out: &mut Vec<VoiceBankInfo>) {
    if depth == 0 || !dir.is_dir() {
        return;
    }
    if let Ok(bundle) = discover_voicebank_bundle(dir)
        && bundle.ddi_path.is_some()
        && bundle.ddb_path.is_some()
    {
        let meta = bundle
            .vvd_path
            .as_ref()
            .and_then(|p| VvdMetadata::from_file(p).ok());
        let fallback_id = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown")
            .to_string();
        let (comp_id, voice_name) = match meta {
            Some(m) => (
                if m.voice_id.is_empty() {
                    fallback_id.clone()
                } else {
                    m.voice_id
                },
                if m.voice_name.is_empty() {
                    fallback_id
                } else {
                    m.voice_name
                },
            ),
            None => (fallback_id.clone(), fallback_id),
        };
        out.push(VoiceBankInfo {
            comp_id,
            voice_name,
            root_dir: dir.to_path_buf(),
            ddi_bytes: bundle.ddi_bytes,
            ddb_bytes: bundle.ddb_bytes,
        });
        return;
    }

    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut subdirs = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            subdirs.push(p);
        }
    }
    subdirs.sort();
    for sub in subdirs {
        scan_voicebanks_rec(&sub, depth - 1, out);
    }
}

/// Stateful high-level synthesis session caching opened voicebanks across repeated renders.
pub struct VocaloidSession {
    sample_rate: u32,
    synth: SmsSynthesizer,
    voices: HashMap<PathBuf, VoiceBank>,
}

impl Default for VocaloidSession {
    fn default() -> Self {
        Self::new(DEFAULT_SAMPLE_RATE)
    }
}

impl VocaloidSession {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000);
        Self {
            sample_rate: sr,
            synth: SmsSynthesizer::new(sr),
            voices: HashMap::new(),
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Open (or return cached) [`VoiceBank`] at `voice_dir`.
    pub fn open_voice(&mut self, voice_dir: impl AsRef<Path>) -> Result<&mut VoiceBank, V3Error> {
        let key = voice_dir.as_ref().to_path_buf();
        if !self.voices.contains_key(&key) {
            let vb = VoiceBank::open_dir(&key)?;
            self.voices.insert(key.clone(), vb);
        }
        Ok(self.voices.get_mut(&key).expect("voice inserted"))
    }

    /// Render a [`DaisyStream`] into mono 16-bit PCM using the cached voicebank at `voice_dir`.
    pub fn render_stream_i16(
        &mut self,
        voice_dir: impl AsRef<Path>,
        stream: &DaisyStream,
        tail_ms: f64,
    ) -> Result<(Vec<i16>, RenderStats, String), V3Error> {
        let t0 = Instant::now();
        let key = voice_dir.as_ref().to_path_buf();
        if !self.voices.contains_key(&key) {
            let vb = VoiceBank::open_dir(&key)?;
            self.voices.insert(key.clone(), vb);
        }
        let voice = self.voices.get_mut(&key).expect("voice inserted");
        let voice_name = voice.voice_name().to_string();
        let pcm = self.synth.render_stream_i16(stream, voice, tail_ms);
        let stats = RenderStats::from_pcm_i16(self.sample_rate, &pcm, t0.elapsed().as_secs_f64());
        Ok((pcm, stats, voice_name))
    }

    /// Render a [`DaisyStream`] into normalized mono `f32` PCM (`[-1.0, 1.0]`) for DAW/GUI buffers.
    pub fn render_stream_f32(
        &mut self,
        voice_dir: impl AsRef<Path>,
        stream: &DaisyStream,
        tail_ms: f64,
    ) -> Result<(Vec<f32>, RenderStats, String), V3Error> {
        let (pcm_i16, stats, voice_name) = self.render_stream_i16(voice_dir, stream, tail_ms)?;
        let pcm_f32 = pcm_i16
            .into_iter()
            .map(|s| f32::from(s) / 32_768.0)
            .collect();
        Ok((pcm_f32, stats, voice_name))
    }

    /// Create a fresh pull-based real-time [`StreamingSmsEngine`] loaded with `voice_dir`.
    pub fn create_streaming_engine(
        &self,
        voice_dir: impl AsRef<Path>,
    ) -> Result<StreamingSmsEngine, V3Error> {
        let mut eng = StreamingSmsEngine::new(self.sample_rate);
        let vb = VoiceBank::open_dir(voice_dir)?;
        eng.set_voice(vb);
        Ok(eng)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_render_stats_accurately() {
        let pcm = vec![16_384i16; 44_100]; // 1.0s at -6.02 dBFS
        let stats = RenderStats::from_pcm_i16(44_100, &pcm, 0.05);
        assert_eq!(stats.sample_count, 44_100);
        assert!((stats.duration_s - 1.0).abs() < 1e-6);
        assert!((stats.peak_dbfs - (-6.0206)).abs() < 0.01);
        assert!((stats.rms_dbfs - (-6.0206)).abs() < 0.01);
        assert!((stats.realtime_factor - 20.0).abs() < 1e-3);
    }

    #[test]
    fn discovers_voicebanks_in_nested_directory() {
        let root = std::env::temp_dir().join("v3_session_discover_test");
        let vb_dir = root.join("SingerA").join("COMP1234");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&vb_dir).unwrap();
        std::fs::write(vb_dir.join("test.ddi"), b"DDI").unwrap();
        std::fs::write(vb_dir.join("test.ddb"), b"DDB123").unwrap();

        let list = discover_voicebanks(&root);
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(list.len(), 1);
        assert_eq!(list[0].comp_id, "COMP1234");
        assert_eq!(list[0].ddi_bytes, 3);
        assert_eq!(list[0].ddb_bytes, 6);
    }
}

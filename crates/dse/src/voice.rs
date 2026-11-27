//! Cached loader and pitch-layer selector for local VOCALOID3 voicebanks.

use std::collections::HashMap;
use std::path::Path;
use v3_core::V3Error;
use v3_dbm::{
    DdbChunk, DdbReader, DdiChunk, DdiFile, SmsFrame, VvdMetadata, discover_voicebank_bundle,
};

/// A decoded voicebank acoustic unit (`STAp` or `ARTp`/`ARTx`) ready for synthesis.
#[derive(Debug, Clone)]
pub struct LoadedUnit {
    pub frames: Vec<SmsFrame>,
    /// Frame-0 aligned mono residual/unvoiced PCM normalized to `[-1.0, 1.0]`.
    pub residual_pcm: Vec<f32>,
    /// Representative fundamental frequency of this recorded pitch layer in Hz.
    pub mean_f0_hz: f32,
    /// Boundary segments `(start_frame, end_frame, aux_start, aux_end)` from `ARTp`.
    pub segments: Vec<[u32; 4]>,
}

/// High-level voicebank handle combining `.vvd`, `.ddi`, and random-access `.ddb` reading.
pub struct VoiceBank {
    pub metadata: Option<VvdMetadata>,
    pub ddi: DdiFile,
    ddb: DdbReader,
    unit_cache: HashMap<String, Vec<LoadedUnit>>,
}

impl VoiceBank {
    /// Load a voicebank from its CompID directory containing `.vvd`, `.ddi`, and `.ddb`.
    pub fn open_dir(dir: impl AsRef<Path>) -> Result<Self, V3Error> {
        let bundle = discover_voicebank_bundle(dir)?;
        let metadata = match &bundle.vvd_path {
            Some(p) => Some(VvdMetadata::from_file(p)?),
            None => None,
        };
        let ddi_path = bundle
            .ddi_path
            .ok_or_else(|| V3Error::InvalidFormat("no .ddi file found in voicebank dir".into()))?;
        let ddb_path = bundle
            .ddb_path
            .ok_or_else(|| V3Error::InvalidFormat("no .ddb file found in voicebank dir".into()))?;

        let ddi = DdiFile::from_file(ddi_path)?;
        let ddb = DdbReader::open(ddb_path)?;
        Ok(Self {
            metadata,
            ddi,
            ddb,
            unit_cache: HashMap::new(),
        })
    }

    pub fn voice_name(&self) -> &str {
        self.metadata
            .as_ref()
            .map(|m| m.voice_name.as_str())
            .unwrap_or("unknown")
    }

    /// Select the stationary pitch layer for `phoneme` closest in log-frequency to `target_f0_hz`.
    pub fn select_stationary(&mut self, phoneme: &str, target_f0_hz: f32) -> Option<LoadedUnit> {
        let key = format!("STA:{phoneme}");
        if !self.unit_cache.contains_key(&key) {
            let chunks: Vec<DdiChunk> = self
                .ddi
                .find_stationary_parts(phoneme)
                .into_iter()
                .cloned()
                .collect();
            let loaded = self.load_chunks(&chunks);
            self.unit_cache.insert(key.clone(), loaded);
        }
        pick_closest_pitch(self.unit_cache.get(&key)?, target_f0_hz)
    }

    /// Select the bracketing lower and upper stationary pitch layers around `target_f0_hz`,
    /// returning `(primary_or_lo, optional_hi, morph_alpha)` where `morph_alpha` in `[0.0, 1.0]`
    /// is the exact log-frequency interpolation weight (`DSE3.dll` `sub_10016930` pitch morphing).
    pub fn select_stationary_pair(
        &mut self,
        phoneme: &str,
        target_f0_hz: f32,
    ) -> (Option<LoadedUnit>, Option<LoadedUnit>, f64) {
        let key = format!("STA:{phoneme}");
        if !self.unit_cache.contains_key(&key) {
            let chunks: Vec<DdiChunk> = self
                .ddi
                .find_stationary_parts(phoneme)
                .into_iter()
                .cloned()
                .collect();
            let loaded = self.load_chunks(&chunks);
            self.unit_cache.insert(key.clone(), loaded);
        }
        let Some(units) = self.unit_cache.get(&key) else {
            return (None, None, 0.0);
        };
        pick_bracketing_pitches(units, target_f0_hz)
    }

    /// Select the articulation transition `(left -> right)` closest in log-frequency to `target_f0_hz`.
    pub fn select_articulation(
        &mut self,
        left: &str,
        right: &str,
        target_f0_hz: f32,
    ) -> Option<LoadedUnit> {
        let key = format!("ART:{left}->{right}");
        if !self.unit_cache.contains_key(&key) {
            let chunks: Vec<DdiChunk> = self
                .ddi
                .find_articulation_parts(left, right)
                .into_iter()
                .cloned()
                .collect();
            let loaded = self.load_chunks(&chunks);
            self.unit_cache.insert(key.clone(), loaded);
        }
        pick_closest_pitch(self.unit_cache.get(&key)?, target_f0_hz)
    }

    fn load_chunks(&mut self, chunks: &[DdiChunk]) -> Vec<LoadedUnit> {
        let mut units = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            let Some(meta) = &chunk.part_meta else {
                continue;
            };
            let mut frames = Vec::with_capacity(meta.frame_offsets.len());
            let mut f0_vals = Vec::new();
            for &off in &meta.frame_offsets {
                if let Ok(DdbChunk::Frm2(frm)) = self.ddb.read_chunk_at(off) {
                    if let Some(f0) = frm.f0_hz
                        && f0 > 50.0
                        && f0 < 2000.0
                        && !frm.freqs_hz.is_empty()
                    {
                        f0_vals.push(f0);
                    }
                    frames.push(*frm);
                }
            }
            if frames.is_empty() {
                continue;
            }
            f0_vals.sort_by(|a, b| a.total_cmp(b));
            let mean_f0_hz = if f0_vals.is_empty() {
                261.63
            } else {
                f0_vals[f0_vals.len() / 2]
            };

            let pcm_off = if meta.snd_aligned_offset != 0 {
                meta.snd_aligned_offset
            } else {
                meta.snd_pcm_offset
            };
            let expected_samples = meta
                .snd_sample_count
                .max((frames.len() * 256) as u32) as usize;
            let residual_pcm = self
                .ddb
                .read_pcm_i16_at(pcm_off, expected_samples)
                .unwrap_or_default()
                .into_iter()
                .map(|s| f32::from(s) / 32768.0)
                .collect();

            units.push(LoadedUnit {
                frames,
                residual_pcm,
                mean_f0_hz,
                segments: meta.segments.clone(),
            });
        }
        units
    }
}

fn pick_closest_pitch(units: &[LoadedUnit], target_f0_hz: f32) -> Option<LoadedUnit> {
    let tgt = target_f0_hz.max(40.0);
    units
        .iter()
        .min_by(|a, b| {
            let da = (a.mean_f0_hz.max(40.0) / tgt).ln().abs();
            let db = (b.mean_f0_hz.max(40.0) / tgt).ln().abs();
            da.total_cmp(&db)
        })
        .cloned()
}

fn pick_bracketing_pitches(
    units: &[LoadedUnit],
    target_f0_hz: f32,
) -> (Option<LoadedUnit>, Option<LoadedUnit>, f64) {
    if units.is_empty() {
        return (None, None, 0.0);
    }
    let tgt = f64::from(target_f0_hz.max(40.0));
    let mut best_lo: Option<(&LoadedUnit, f64)> = None;
    let mut best_hi: Option<(&LoadedUnit, f64)> = None;

    for u in units {
        let f = f64::from(u.mean_f0_hz.max(40.0));
        if f <= tgt {
            let d = (tgt / f).ln();
            if best_lo.is_none_or(|(_, bd)| d < bd) {
                best_lo = Some((u, d));
            }
        } else {
            let d = (f / tgt).ln();
            if best_hi.is_none_or(|(_, bd)| d < bd) {
                best_hi = Some((u, d));
            }
        }
    }

    match (best_lo, best_hi) {
        (Some((lo, _)), Some((hi, _))) => {
            let f_lo = f64::from(lo.mean_f0_hz.max(40.0));
            let f_hi = f64::from(hi.mean_f0_hz.max(40.0));
            let span = (f_hi / f_lo).ln();
            if span > 0.05 {
                let alpha = ((tgt / f_lo).ln() / span).clamp(0.0, 1.0);
                (Some(lo.clone()), Some(hi.clone()), alpha)
            } else {
                (Some(lo.clone()), None, 0.0)
            }
        }
        (Some((lo, _)), None) => (Some(lo.clone()), None, 0.0),
        (None, Some((hi, _))) => (Some(hi.clone()), None, 0.0),
        (None, None) => (None, None, 0.0),
    }
}

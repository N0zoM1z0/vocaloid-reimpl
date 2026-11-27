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

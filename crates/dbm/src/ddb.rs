//! Random-access parser for VOCALOID3 `.ddb` acoustic payload files (`FRM2` & `SND `).
//!
//! `FRM2` encodes a `CSMSFrame` (Sinusoidal Modeling Synthesis frame: harmonic
//! frequencies in Hz, harmonic magnitudes in dB, harmonic phases in radians,
//! fundamental F0 in Hz, plus optional residual spectrum and EpR envelopes).
//! `SND ` encodes raw 16-bit signed mono PCM samples (typically 44.1 kHz).

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use v3_core::V3Error;

/// Decoded `FRM2` (`CSMSFrame`) harmonic + fundamental record.
#[derive(Debug, Clone, PartialEq)]
pub struct SmsFrame {
    pub chunk_size: u32,
    pub frame_id: u32,
    pub timestamp: f64,
    pub mask_lo: u32,
    pub mask_hi: u32,
    pub freqs_hz: Vec<f32>,
    pub amps_db: Vec<f32>,
    pub phases_rad: Vec<f32>,
    pub residual_amps: Vec<f32>,
    pub residual_phases: Vec<f32>,
    pub f0_hz: Option<f32>,
}

impl SmsFrame {
    /// Iterate active harmonics `(freq_hz, amp_db, phase_rad)` with positive frequency.
    pub fn active_harmonics(&self) -> Vec<(f32, f32, f32)> {
        let n = self
            .freqs_hz
            .len()
            .min(self.amps_db.len())
            .min(self.phases_rad.len());
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let f = self.freqs_hz[i];
            if f > 0.0 && f.is_finite() {
                out.push((f, self.amps_db[i], self.phases_rad[i]));
            }
        }
        out
    }

    /// Parse a single `FRM2` or `FRM ` chunk starting at byte 0 (`b"FRM2"` / `b"FRM "`).
    pub fn parse(data: &[u8]) -> Result<Self, V3Error> {
        if data.len() < 28 {
            return Err(V3Error::InvalidFormat("FRM2 chunk shorter than header".into()));
        }
        let tag = &data[0..4];
        if tag != b"FRM2" && tag != b"FRM " {
            return Err(V3Error::InvalidFormat(format!(
                "expected FRM2/FRM  tag, got {:?}",
                tag
            )));
        }
        let chunk_size = read_u32(data, 4)?;
        let frame_id = read_u32(data, 8)?;
        let timestamp = read_f64(data, 12)?;
        let (mask_lo, mask_hi, mut pos) = if tag == b"FRM " {
            (read_u32(data, 20)?, 0u32, 24usize)
        } else {
            (read_u32(data, 20)?, read_u32(data, 24)?, 28usize)
        };

        let mut freqs_hz = Vec::new();
        let mut amps_db = Vec::new();
        let mut phases_rad = Vec::new();

        // Bits 0..=2: harmonic amplitudes (bit 0), frequencies (bit 1), phases (bit 2).
        if (mask_lo & 0x7) != 0 {
            let num_harm = read_i32(data, pos)?;
            pos += 4;
            if num_harm > 0 {
                let n = num_harm as usize;
                let quantized = (mask_lo & 0x4000_0000) != 0;

                if (mask_lo & 2) != 0 {
                    if quantized {
                        let bytes = slice(data, pos, n)?;
                        pos += n;
                        let mut acc = 0.0_f64;
                        freqs_hz.reserve(n);
                        for &b in bytes {
                            acc += (f64::from(b) / 255.0) * 2.0;
                            freqs_hz.push(acc as f32);
                        }
                    } else {
                        freqs_hz = read_f32_vec(data, pos, n)?;
                        pos += n * 4;
                    }
                }

                if (mask_lo & 1) != 0 {
                    if quantized {
                        let bytes = slice(data, pos, n)?;
                        pos += n;
                        let wide = (mask_lo & 0x400) != 0;
                        amps_db.reserve(n);
                        for &b in bytes {
                            if b == 0xff {
                                amps_db.push(10_000.0);
                            } else if wide {
                                amps_db.push((f64::from(b) / 254.0 * 200.0 - 100.0) as f32);
                            } else {
                                amps_db.push((f64::from(b) / 254.0 * 100.0 - 100.0) as f32);
                            }
                        }
                    } else {
                        amps_db = read_f32_vec(data, pos, n)?;
                        pos += n * 4;
                    }
                }

                if (mask_lo & 4) != 0 {
                    if quantized {
                        let bytes = slice(data, pos, n)?;
                        pos += n;
                        phases_rad.reserve(n);
                        for &b in bytes {
                            phases_rad
                                .push((f64::from(b) / 255.0 * std::f64::consts::TAU) as f32);
                        }
                    } else {
                        phases_rad = read_f32_vec(data, pos, n)?;
                        pos += n * 4;
                    }
                }
            }
        }

        // Bits 4..=5: residual FFT spectrum magnitudes/phases
        let mut residual_amps = Vec::new();
        let mut residual_phases = Vec::new();
        if (mask_lo & 0x30) != 0 {
            let n_res = read_i32(data, pos)? as usize;
            pos += 4;
            let quantized = (mask_lo & 0x2000_0000) != 0;
            if (mask_lo & 0x20) != 0 {
                if (mask_lo & 0x10) != 0 {
                    if quantized {
                        let bytes = slice(data, pos, n_res)?;
                        pos += n_res;
                        let wide = (mask_lo & 0x800) != 0;
                        residual_amps = bytes
                            .iter()
                            .map(|&b| {
                                if b == 0xff {
                                    10_000.0
                                } else if wide {
                                    (f64::from(b) / 254.0 * 200.0 - 100.0) as f32
                                } else {
                                    (f64::from(b) / 254.0 * 100.0 - 100.0) as f32
                                }
                            })
                            .collect();
                    } else {
                        residual_amps = read_f32_vec(data, pos, n_res)?;
                        pos += n_res * 4;
                    }
                }
                if quantized {
                    let bytes = slice(data, pos, n_res)?;
                    pos += n_res;
                    residual_phases = bytes
                        .iter()
                        .map(|&b| (f64::from(b) / 255.0 * std::f64::consts::TAU) as f32)
                        .collect();
                } else {
                    residual_phases = read_f32_vec(data, pos, n_res)?;
                    pos += n_res * 4;
                }
            } else {
                residual_amps = read_f32_vec(data, pos, n_res)?;
                pos += n_res * 4;
            }
        }

        // Bit 6: optional inline i16 waveform
        if (mask_lo & 0x40) != 0 {
            let n_wav = read_i32(data, pos)?;
            pos += 4;
            if n_wav > 0 {
                pos += (n_wav as usize) * 2;
            }
        }

        // Bit 9: fundamental frequency F0 (Hz if bit 31 clear, cents rel 440 Hz if bit 31 set)
        let f0_hz = if (mask_lo & 0x200) != 0 && pos + 4 <= data.len() {
            let raw = read_f32(data, pos)?;
            if (mask_lo & 0x8000_0000) != 0 {
                Some((440.0 * 2.0_f64.powf(f64::from(raw) / 1200.0)) as f32)
            } else {
                Some(raw)
            }
        } else {
            None
        };

        Ok(Self {
            chunk_size,
            frame_id,
            timestamp,
            mask_lo,
            mask_hi,
            freqs_hz,
            amps_db,
            phases_rad,
            residual_amps,
            residual_phases,
            f0_hz,
        })
    }
}

/// Decoded `SND ` raw 16-bit PCM chunk inside `.ddb`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SndChunk {
    pub chunk_size: u32,
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<i16>,
}

impl SndChunk {
    pub fn parse(data: &[u8]) -> Result<Self, V3Error> {
        if data.len() < 18 || &data[0..4] != b"SND " {
            return Err(V3Error::InvalidFormat("invalid SND  chunk header".into()));
        }
        let chunk_size = read_u32(data, 4)?;
        let sample_rate = read_u32(data, 8)?;
        let channels = u16::from_le_bytes([data[12], data[13]]);
        let sample_count = read_u32(data, 14)? as usize;
        let pcm_bytes = slice(data, 18, sample_count * 2)?;
        let mut samples = Vec::with_capacity(sample_count);
        for pair in pcm_bytes.chunks_exact(2) {
            samples.push(i16::from_le_bytes([pair[0], pair[1]]));
        }
        Ok(Self {
            chunk_size,
            sample_rate,
            channels,
            samples,
        })
    }
}

/// Any top-level chunk read from a `.ddb` file.
#[derive(Debug, Clone, PartialEq)]
pub enum DdbChunk {
    Frm2(SmsFrame),
    Snd(SndChunk),
    Unknown { tag: [u8; 4], size: u32 },
}

/// Random-access reader over a potentially huge (600 MB+) `.ddb` file.
pub struct DdbReader {
    file: File,
    file_len: u64,
}

impl DdbReader {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, V3Error> {
        let file = File::open(path)?;
        let file_len = file.metadata()?.len();
        Ok(Self { file, file_len })
    }

    pub fn len(&self) -> u64 {
        self.file_len
    }

    pub fn is_empty(&self) -> bool {
        self.file_len == 0
    }

    /// Seek to `offset` and decode the chunk header + payload.
    pub fn read_chunk_at(&mut self, offset: u64) -> Result<DdbChunk, V3Error> {
        if offset + 8 > self.file_len {
            return Err(V3Error::InvalidFormat(format!(
                "DDB offset 0x{offset:x} out of range (len 0x{:x})",
                self.file_len
            )));
        }
        self.file.seek(SeekFrom::Start(offset))?;
        let mut hdr = [0u8; 8];
        self.file.read_exact(&mut hdr)?;
        let tag = [hdr[0], hdr[1], hdr[2], hdr[3]];
        let size = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        if size < 8 || offset + u64::from(size) > self.file_len {
            return Err(V3Error::InvalidFormat(format!(
                "invalid DDB chunk size {size} at 0x{offset:x}"
            )));
        }

        let mut buf = vec![0u8; size as usize];
        buf[0..8].copy_from_slice(&hdr);
        self.file.read_exact(&mut buf[8..])?;

        match &tag {
            b"FRM2" | b"FRM " => Ok(DdbChunk::Frm2(SmsFrame::parse(&buf)?)),
            b"SND " => Ok(DdbChunk::Snd(SndChunk::parse(&buf)?)),
            _ => Ok(DdbChunk::Unknown { tag, size }),
        }
    }

    /// Read `sample_count` raw little-endian signed 16-bit PCM samples starting at `offset`.
    pub fn read_pcm_i16_at(
        &mut self,
        offset: u64,
        sample_count: usize,
    ) -> Result<Vec<i16>, V3Error> {
        if sample_count == 0 || offset == 0 {
            return Ok(Vec::new());
        }
        let byte_len = (sample_count as u64).saturating_mul(2);
        let available = self.file_len.saturating_sub(offset);
        let actual_bytes = byte_len.min(available) as usize;
        let actual_samples = actual_bytes / 2;
        if actual_samples == 0 {
            return Ok(Vec::new());
        }
        self.file.seek(SeekFrom::Start(offset))?;
        let mut raw = vec![0u8; actual_samples * 2];
        self.file.read_exact(&mut raw)?;
        let mut out = Vec::with_capacity(actual_samples);
        for pair in raw.chunks_exact(2) {
            out.push(i16::from_le_bytes([pair[0], pair[1]]));
        }
        Ok(out)
    }
}

fn slice(data: &[u8], off: usize, len: usize) -> Result<&[u8], V3Error> {
    let end = off
        .checked_add(len)
        .ok_or_else(|| V3Error::InvalidFormat("slice overflow".into()))?;
    if end > data.len() {
        return Err(V3Error::InvalidFormat(format!(
            "truncated DDB chunk at 0x{off:x} (need {len}, len {})",
            data.len()
        )));
    }
    Ok(&data[off..end])
}

fn read_u32(data: &[u8], off: usize) -> Result<u32, V3Error> {
    let b = slice(data, off, 4)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_i32(data: &[u8], off: usize) -> Result<i32, V3Error> {
    let b = slice(data, off, 4)?;
    Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_f32(data: &[u8], off: usize) -> Result<f32, V3Error> {
    let b = slice(data, off, 4)?;
    Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_f64(data: &[u8], off: usize) -> Result<f64, V3Error> {
    let b = slice(data, off, 8)?;
    Ok(f64::from_le_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

fn read_f32_vec(data: &[u8], off: usize, count: usize) -> Result<Vec<f32>, V3Error> {
    let bytes = slice(data, off, count * 4)?;
    let mut out = Vec::with_capacity(count);
    for c in bytes.chunks_exact(4) {
        out.push(f32::from_le_bytes([c[0], c[1], c[2], c[3]]));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_frm2_and_snd() {
        // Synthetic FRM2 with 2 harmonics + F0 = 440.0 Hz
        let mut buf = Vec::new();
        buf.extend_from_slice(b"FRM2");
        buf.extend_from_slice(&0u32.to_le_bytes()); // patched below
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&0.02_f64.to_le_bytes());
        buf.extend_from_slice(&0x0000_0207u32.to_le_bytes()); // freqs|amps|phases|f0
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&2i32.to_le_bytes()); // 2 harmonics
        for f in [440.0_f32, 880.0_f32] {
            buf.extend_from_slice(&f.to_le_bytes());
        }
        for a in [-12.0_f32, -24.0_f32] {
            buf.extend_from_slice(&a.to_le_bytes());
        }
        for p in [0.1_f32, -0.5_f32] {
            buf.extend_from_slice(&p.to_le_bytes());
        }
        buf.extend_from_slice(&440.0_f32.to_le_bytes());
        let len = buf.len() as u32;
        buf[4..8].copy_from_slice(&len.to_le_bytes());

        let frm = SmsFrame::parse(&buf).unwrap();
        assert_eq!(frm.f0_hz, Some(440.0));
        assert_eq!(frm.active_harmonics().len(), 2);

        // Synthetic SND chunk with 2 samples
        let mut snd_buf = Vec::new();
        snd_buf.extend_from_slice(b"SND ");
        snd_buf.extend_from_slice(&22u32.to_le_bytes());
        snd_buf.extend_from_slice(&44_100u32.to_le_bytes());
        snd_buf.extend_from_slice(&1u16.to_le_bytes());
        snd_buf.extend_from_slice(&2u32.to_le_bytes());
        snd_buf.extend_from_slice(&1000i16.to_le_bytes());
        snd_buf.extend_from_slice(&(-1000i16).to_le_bytes());

        let snd = SndChunk::parse(&snd_buf).unwrap();
        assert_eq!(snd.sample_rate, 44_100);
        assert_eq!(snd.samples, vec![1000, -1000]);
    }
}

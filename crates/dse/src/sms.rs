//! Clean-room Sinusoidal Modeling Synthesis (SMS) + Residual PCM renderer.
//!
//! Synthesizes singing audio directly from VOCALOID3 `.ddi`/`.ddb` voicebanks:
//! - Preserves recorded formant envelopes during pitch shifting via spectral-envelope
//!   interpolation in dB over each `FRM2` harmonic frame.
//! - Maintains continuous harmonic oscillator phases across 256-sample hops.
//! - Mixes aligned residual/unvoiced PCM (`SND ` data) for natural consonants and breath.

use crate::voice::{LoadedUnit, VoiceBank};
use std::f64::consts::TAU;
use v3_core::{ControlKind, DEFAULT_SAMPLE_RATE, DSE_FRAME_SAMPLES};
use v3_daisy::{DaisyEvent, DaisyStream};
use v3_dbm::SmsFrame;

const MAX_HARMONICS: usize = 128;
const MAX_SYNTH_FREQ_HZ: f64 = 18_500.0;
const HOP_SAMPLES: usize = DSE_FRAME_SAMPLES;
const HARMONIC_GAIN: f64 = 0.65;
const RESIDUAL_GAIN: f64 = 0.55;

struct PlannedNote {
    start_frame: usize,
    end_frame: usize,
    base_f0_hz: f64,
    velocity: u8,
    attack_unit: Option<LoadedUnit>,
    attack_frames: usize,
    sustain_unit: Option<LoadedUnit>,
    release_unit: Option<LoadedUnit>,
    release_frames: usize,
}

/// Offline and frame-oriented SMS vocal synthesizer backed by a [`VoiceBank`].
pub struct SmsSynthesizer {
    sample_rate: u32,
}

impl Default for SmsSynthesizer {
    fn default() -> Self {
        Self::new(DEFAULT_SAMPLE_RATE)
    }
}

impl SmsSynthesizer {
    pub fn new(sample_rate: u32) -> Self {
        Self { sample_rate }
    }

    /// Render an entire [`DaisyStream`] into mono 16-bit PCM using `voice`.
    pub fn render_stream_i16(
        &self,
        stream: &DaisyStream,
        voice: &mut VoiceBank,
        tail_ms: f64,
    ) -> Vec<i16> {
        let sr = f64::from(self.sample_rate);
        let hop_ms = (HOP_SAMPLES as f64) * 1000.0 / sr;

        // Collect notes and control curves from stream.
        let mut raw_notes: Vec<(f64, f64, u8, u8, String)> = Vec::new();
        let mut dyn_pts: Vec<(f64, i32)> = Vec::new();
        let mut pit_pts: Vec<(f64, i32)> = Vec::new();
        let mut pbs_pts: Vec<(f64, i32)> = Vec::new();

        for ev in &stream.events {
            match ev {
                DaisyEvent::NoteOn {
                    time_ms,
                    duration_ms,
                    note,
                    velocity,
                    phonemes,
                } => {
                    raw_notes.push((*time_ms, *duration_ms, note.0, *velocity, phonemes.clone()));
                }
                DaisyEvent::ControlChange {
                    time_ms,
                    kind,
                    value,
                } => match kind {
                    ControlKind::Dyn => dyn_pts.push((*time_ms, *value)),
                    ControlKind::Pit => pit_pts.push((*time_ms, *value)),
                    ControlKind::Pbs => pbs_pts.push((*time_ms, *value)),
                    _ => {}
                },
                DaisyEvent::SingerChange { .. } => {}
            }
        }

        if raw_notes.is_empty() {
            return Vec::new();
        }

        // Plan phonetic units (ARTp attack/transition + STAp sustain + optional release).
        let mut planned: Vec<PlannedNote> = Vec::with_capacity(raw_notes.len());
        let mut prev_vowel = String::from("Sil");
        let mut prev_end_ms = -1000.0_f64;

        for (idx, (time_ms, dur_ms, midi_num, vel, ph_str)) in raw_notes.iter().enumerate() {
            let start_frame = (*time_ms / hop_ms).round().max(0.0) as usize;
            let dur_frames = (*dur_ms / hop_ms).round().max(2.0) as usize;
            let end_frame = start_frame + dur_frames;
            let base_f0 = 440.0 * 2.0_f64.powf((f64::from(*midi_num) - 69.0) / 12.0);
            let f0_f32 = base_f0 as f32;

            let tokens: Vec<&str> = ph_str.split_whitespace().collect();
            let (onset_c, vowel): (Option<&str>, String) = match tokens.as_slice() {
                [] => (None, "a".to_string()),
                ["-"] => (None, if prev_vowel == "Sil" { "a".to_string() } else { prev_vowel.clone() }),
                [single] => (None, (*single).to_string()),
                [c, v, ..] => (Some(*c), (*v).to_string()),
            };

            let gap_ms = *time_ms - prev_end_ms;
            let attack_unit = if let Some(c) = onset_c {
                voice.select_articulation(c, &vowel, f0_f32)
            } else if (0.0..50.0).contains(&gap_ms) && prev_vowel != "Sil" && prev_vowel != vowel {
                voice.select_articulation(&prev_vowel, &vowel, f0_f32)
            } else {
                voice.select_articulation("Sil", &vowel, f0_f32)
            };

            let sustain_unit = voice.select_stationary(&vowel, f0_f32);

            // Cap articulation length so short notes still reach the vowel core.
            let attack_frames = match &attack_unit {
                Some(u) => {
                    let max_art = if onset_c.is_some() {
                        (dur_frames * 3 / 4).max(6).min(dur_frames)
                    } else {
                        (dur_frames / 2).min(14)
                    };
                    u.frames.len().min(max_art)
                }
                None => 0,
            };

            // Add release transition into silence if followed by a rest > 80ms or end of phrase.
            let next_start_ms = raw_notes.get(idx + 1).map(|n| n.0);
            let followed_by_rest = match next_start_ms {
                Some(ns) => ns - (*time_ms + *dur_ms) > 80.0,
                None => true,
            };
            let release_unit = if followed_by_rest {
                voice.select_articulation(&vowel, "Sil", f0_f32)
            } else {
                None
            };
            let release_frames = release_unit
                .as_ref()
                .map(|u| u.frames.len().min(12))
                .unwrap_or(0);

            planned.push(PlannedNote {
                start_frame,
                end_frame,
                base_f0_hz: base_f0,
                velocity: *vel,
                attack_unit,
                attack_frames,
                sustain_unit,
                release_unit,
                release_frames,
            });

            prev_vowel = vowel;
            prev_end_ms = *time_ms + *dur_ms;
        }

        let max_note_end = planned
            .iter()
            .map(|n| n.end_frame + n.release_frames)
            .max()
            .unwrap_or(0);
        let tail_frames = (tail_ms / hop_ms).ceil().max(4.0) as usize;
        let total_frames = max_note_end + tail_frames;

        let mut pcm_f32 = vec![0.0_f32; total_frames * HOP_SAMPLES];

        // Persistent harmonic oscillator bank across frames.
        let mut phases = [0.0_f64; MAX_HARMONICS];
        let mut prev_freqs = [0.0_f64; MAX_HARMONICS];
        let mut prev_amps = [0.0_f64; MAX_HARMONICS];
        let mut smoothed_f0 = planned[0].base_f0_hz;
        let mut active_idx = 0usize;

        for frame_idx in 0..total_frames {
            let t_ms = (frame_idx as f64) * hop_ms;

            // Advance active note pointer if needed.
            while active_idx + 1 < planned.len() && frame_idx >= planned[active_idx + 1].start_frame
            {
                active_idx += 1;
            }
            let note = &planned[active_idx];

            let in_main = frame_idx >= note.start_frame && frame_idx < note.end_frame;
            let in_release =
                frame_idx >= note.end_frame && frame_idx < note.end_frame + note.release_frames;

            let mut target_freqs = [0.0_f64; MAX_HARMONICS];
            let mut target_amps = [0.0_f64; MAX_HARMONICS];
            let mut res_slice = [0.0_f32; HOP_SAMPLES];

            if in_main || in_release {
                // Evaluate continuous pitch (note F0 + PIT/PBS + gentle legato smoothing).
                let pit = eval_step_ctrl(&pit_pts, t_ms, 0);
                let pbs = eval_step_ctrl(&pbs_pts, t_ms, 2).clamp(1, 24);
                let bend_semitones = (f64::from(pit) / 8192.0) * f64::from(pbs);
                let desired_f0 = note.base_f0_hz * 2.0_f64.powf(bend_semitones / 12.0);
                // Smooth legato portamento (~22ms time constant) when voiced, snap on fresh onset.
                if frame_idx == note.start_frame && prev_amps[0] < 1e-4 {
                    smoothed_f0 = desired_f0;
                } else {
                    smoothed_f0 += (desired_f0 - smoothed_f0) * 0.35;
                }

                let dyn_val = eval_step_ctrl(&dyn_pts, t_ms, 64).clamp(0, 127);
                let dyn_gain = (f64::from(dyn_val) / 64.0).clamp(0.08, 2.0);
                let vel_gain = (f64::from(note.velocity) / 64.0).clamp(0.25, 1.5);
                let note_len = (note.end_frame - note.start_frame).max(1);
                let rel_frame = frame_idx.saturating_sub(note.start_frame);

                // Smooth micro-envelope for click-free attacks and releases.
                let env_gain = if in_release {
                    let rpos = frame_idx - note.end_frame;
                    let rlen = note.release_frames.max(1);
                    1.0 - ((rpos as f64 + 0.5) / (rlen as f64))
                } else if rel_frame == 0 {
                    0.5
                } else if note.release_frames == 0 && rel_frame + 2 >= note_len {
                    0.65
                } else {
                    1.0
                };
                let total_gain = dyn_gain * vel_gain * env_gain;

                // Select active SMS frame(s) and aligned residual PCM slice.
                if in_release {
                    if let Some(rel_unit) = &note.release_unit {
                        let rf = (frame_idx - note.end_frame).min(rel_unit.frames.len() - 1);
                        let frame = &rel_unit.frames[rf];
                        fill_harmonics_from_frame(
                            frame,
                            rel_unit.mean_f0_hz,
                            smoothed_f0,
                            total_gain,
                            &mut target_freqs,
                            &mut target_amps,
                        );
                        copy_residual_hop(&rel_unit.residual_pcm, rf, total_gain, &mut res_slice);
                    }
                } else if rel_frame < note.attack_frames {
                    let att = note.attack_unit.as_ref().expect("attack_unit present");
                    let af = rel_frame.min(att.frames.len() - 1);
                    let frame = &att.frames[af];
                    // Crossfade the last 3 frames of attack into sustain for seamless timbre join.
                    let xfade_len = 3usize.min(note.attack_frames);
                    let into_xfade = rel_frame + xfade_len >= note.attack_frames;
                    if into_xfade && let Some(sus) = &note.sustain_unit {
                        let alpha = ((rel_frame + xfade_len + 1 - note.attack_frames) as f64)
                            / ((xfade_len + 1) as f64);
                        let sf = ping_pong_frame(0, sus.frames.len());
                        fill_harmonics_blended(
                            frame,
                            att.mean_f0_hz,
                            &sus.frames[sf],
                            sus.mean_f0_hz,
                            alpha,
                            smoothed_f0,
                            total_gain,
                            &mut target_freqs,
                            &mut target_amps,
                        );
                        copy_residual_hop(
                            &att.residual_pcm,
                            af,
                            total_gain * (1.0 - alpha),
                            &mut res_slice,
                        );
                        add_residual_hop(
                            &sus.residual_pcm,
                            sf,
                            total_gain * alpha,
                            &mut res_slice,
                        );
                    } else {
                        fill_harmonics_from_frame(
                            frame,
                            att.mean_f0_hz,
                            smoothed_f0,
                            total_gain,
                            &mut target_freqs,
                            &mut target_amps,
                        );
                        copy_residual_hop(&att.residual_pcm, af, total_gain, &mut res_slice);
                    }
                } else if let Some(sus) = &note.sustain_unit {
                    let sus_rel = rel_frame.saturating_sub(note.attack_frames);
                    let sf = ping_pong_frame(sus_rel, sus.frames.len());
                    fill_harmonics_from_frame(
                        &sus.frames[sf],
                        sus.mean_f0_hz,
                        smoothed_f0,
                        total_gain,
                        &mut target_freqs,
                        &mut target_amps,
                    );
                    copy_residual_hop(&sus.residual_pcm, sf, total_gain, &mut res_slice);
                } else if let Some(att) = &note.attack_unit {
                    // Fallback if phoneme has no stationary unit: sustain tail of articulation.
                    let af = (att.frames.len().saturating_sub(1)).min(rel_frame);
                    fill_harmonics_from_frame(
                        &att.frames[af],
                        att.mean_f0_hz,
                        smoothed_f0,
                        total_gain,
                        &mut target_freqs,
                        &mut target_amps,
                    );
                    copy_residual_hop(&att.residual_pcm, af, total_gain, &mut res_slice);
                }
            }

            // Synthesize this 256-sample hop with sample-accurate amplitude & frequency interpolation.
            let out_base = frame_idx * HOP_SAMPLES;
            for s_idx in 0..HOP_SAMPLES {
                let frac = (s_idx as f64) / (HOP_SAMPLES as f64);
                let mut sum = f64::from(res_slice[s_idx]) * RESIDUAL_GAIN;

                for k in 0..MAX_HARMONICS {
                    let a0 = prev_amps[k];
                    let a1 = target_amps[k];
                    if a0 < 1e-6 && a1 < 1e-6 {
                        continue;
                    }
                    let f0 = if prev_freqs[k] > 1.0 {
                        prev_freqs[k]
                    } else {
                        target_freqs[k]
                    };
                    let f1 = if target_freqs[k] > 1.0 {
                        target_freqs[k]
                    } else {
                        prev_freqs[k]
                    };
                    let freq = f0 + (f1 - f0) * frac;
                    let amp = a0 + (a1 - a0) * frac;
                    phases[k] = (phases[k] + TAU * freq / sr) % TAU;
                    sum += amp * phases[k].sin();
                }

                // Gentle soft-limiter preserving clean headroom.
                let limited = (sum * 0.85).tanh() / 0.85_f64.tanh();
                pcm_f32[out_base + s_idx] = limited.clamp(-0.98, 0.98) as f32;
            }

            prev_freqs = target_freqs;
            prev_amps = target_amps;
        }

        pcm_f32
            .into_iter()
            .map(|s| (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16)
            .collect()
    }
}

fn eval_step_ctrl(pts: &[(f64, i32)], t_ms: f64, default_val: i32) -> i32 {
    let mut val = default_val;
    for &(pt_t, pt_v) in pts {
        if pt_t <= t_ms {
            val = pt_v;
        } else {
            break;
        }
    }
    val
}

/// Ping-pong frame index over the stable interior `[15%..85%]` of a stationary unit.
fn ping_pong_frame(step: usize, total: usize) -> usize {
    if total <= 4 {
        return step.min(total.saturating_sub(1));
    }
    let start = total / 7;
    let end = (total * 6 / 7).max(start + 2).min(total - 1);
    let span = end - start;
    if step < end {
        return step;
    }
    let loop_step = (step - start) % (2 * span);
    if loop_step <= span {
        start + loop_step
    } else {
        end - (loop_step - span)
    }
}

fn copy_residual_hop(pcm: &[f32], frame_idx: usize, gain: f64, out: &mut [f32; HOP_SAMPLES]) {
    let base = frame_idx * HOP_SAMPLES;
    let g = gain as f32;
    for (i, dst) in out.iter_mut().enumerate() {
        *dst = pcm.get(base + i).copied().unwrap_or(0.0) * g;
    }
}

fn add_residual_hop(pcm: &[f32], frame_idx: usize, gain: f64, out: &mut [f32; HOP_SAMPLES]) {
    let base = frame_idx * HOP_SAMPLES;
    let g = gain as f32;
    for (i, dst) in out.iter_mut().enumerate() {
        *dst += pcm.get(base + i).copied().unwrap_or(0.0) * g;
    }
}

/// Evaluate the formant spectral envelope (in dB) at `query_hz` via linear interpolation
/// over the sorted harmonic peaks `(freq_hz, amp_db)` of an `SmsFrame`.
fn eval_envelope_db(harmonics: &[(f32, f32, f32)], query_hz: f64) -> Option<f64> {
    if harmonics.is_empty() {
        return None;
    }
    let first = harmonics[0];
    let last = harmonics[harmonics.len() - 1];
    if query_hz <= f64::from(first.0) {
        // Gently roll off below the lowest recorded partial if shifted far downward.
        let ratio = (query_hz / f64::from(first.0).max(1.0)).clamp(0.25, 1.0);
        return Some(f64::from(first.1) + 6.0 * ratio.log2());
    }
    if query_hz >= f64::from(last.0) {
        return None;
    }
    let idx = harmonics.partition_point(|h| f64::from(h.0) < query_hz);
    let hi = harmonics[idx];
    let lo = harmonics[idx.saturating_sub(1)];
    let span = f64::from(hi.0 - lo.0).max(1e-3);
    let t = ((query_hz - f64::from(lo.0)) / span).clamp(0.0, 1.0);
    Some(f64::from(lo.1) + (f64::from(hi.1) - f64::from(lo.1)) * t)
}

fn fill_harmonics_from_frame(
    frame: &SmsFrame,
    src_f0_fallback: f32,
    target_f0_hz: f64,
    gain: f64,
    out_freqs: &mut [f64; MAX_HARMONICS],
    out_amps: &mut [f64; MAX_HARMONICS],
) {
    let harmonics = frame.active_harmonics();
    if harmonics.is_empty() {
        return;
    }
    let src_f0 = frame
        .f0_hz
        .filter(|&f| f > 50.0 && f < 2000.0)
        .unwrap_or(src_f0_fallback) as f64;
    let energy_scale = (target_f0_hz / src_f0.max(50.0)).clamp(0.4, 2.5).sqrt();

    for k in 0..MAX_HARMONICS {
        let freq = ((k + 1) as f64) * target_f0_hz;
        if freq >= MAX_SYNTH_FREQ_HZ {
            break;
        }
        out_freqs[k] = freq;
        if let Some(db) = eval_envelope_db(&harmonics, freq)
            && db > -95.0
        {
            let lin = 10.0_f64.powf(db / 20.0);
            out_amps[k] = lin * energy_scale * HARMONIC_GAIN * gain;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_harmonics_blended(
    frame_a: &SmsFrame,
    f0_a: f32,
    frame_b: &SmsFrame,
    f0_b: f32,
    alpha: f64,
    target_f0_hz: f64,
    gain: f64,
    out_freqs: &mut [f64; MAX_HARMONICS],
    out_amps: &mut [f64; MAX_HARMONICS],
) {
    let mut amps_a = [0.0_f64; MAX_HARMONICS];
    let mut amps_b = [0.0_f64; MAX_HARMONICS];
    fill_harmonics_from_frame(
        frame_a,
        f0_a,
        target_f0_hz,
        gain * (1.0 - alpha),
        out_freqs,
        &mut amps_a,
    );
    fill_harmonics_from_frame(
        frame_b,
        f0_b,
        target_f0_hz,
        gain * alpha,
        out_freqs,
        &mut amps_b,
    );
    for k in 0..MAX_HARMONICS {
        out_amps[k] = amps_a[k] + amps_b[k];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectral_envelope_interpolates_linearly_in_db() {
        let h = vec![(200.0, -20.0, 0.0), (400.0, -10.0, 0.0)];
        let mid = eval_envelope_db(&h, 300.0).unwrap();
        assert!((mid - (-15.0)).abs() < 1e-6);
    }

    #[test]
    fn ping_pong_stays_within_bounds() {
        for step in 0..500 {
            let idx = ping_pong_frame(step, 100);
            assert!(idx < 100);
        }
    }
}

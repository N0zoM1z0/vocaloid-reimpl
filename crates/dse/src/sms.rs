//! Clean-room Sinusoidal Modeling Synthesis (SMS) + Unvoiced Consonant & Timbre Renderer.
//!
//! Synthesizes singing audio directly from VOCALOID3 `.ddi`/`.ddb` voicebanks:
//! - Preserves recorded formant envelopes during pitch shifting via spectral-envelope
//!   interpolation in dB over each `FRM2` harmonic frame.
//! - Uses `.ddb` `SND ` PCM strictly on **unvoiced** consonant frames (e.g. `s`, `k`, `t`, `p`)
//!   with smooth voiced crossfade so original recorded pitch never clashes with target F0.
//! - Time-scales articulation (`ARTp`) onset segments by note velocity so vowel peaks align
//!   tightly to musical beats (~0 ms lag vs original VOCALOID3).
//! - Applies `DYN`, `PIT`/`PBS`, vibrato (`vibLen`/`vibType`/`vibDep`/`vibRate`),
//!   and spectral timbre modifiers (`GEN`, `BRI`, `CLE`, `OPE`, `BRE`).

use crate::voice::{LoadedUnit, VoiceBank};
use std::f64::consts::TAU;
use v3_core::{ControlKind, DEFAULT_SAMPLE_RATE, DSE_FRAME_SAMPLES, NoteStyle};
use v3_daisy::{DaisyEvent, DaisyStream};
use v3_dbm::SmsFrame;

const MAX_HARMONICS: usize = 128;
const MAX_SYNTH_FREQ_HZ: f64 = 18_500.0;
const HOP_SAMPLES: usize = DSE_FRAME_SAMPLES;
const HARMONIC_GAIN: f64 = 0.42;
const UNVOICED_SND_GAIN: f64 = 0.55;

struct TimbreParams {
    gender: f64, // 0..127, 64 neutral
    bri: f64,    // 0..127, 64 neutral
    cle: f64,    // 0..127, 0 neutral
    ope: f64,    // 0..127, 127 neutral
}

struct PlannedNote {
    start_frame: usize,
    /// Actual synthesis start frame (may lead `start_frame` slightly for consonant pre-onset).
    onset_frame: usize,
    end_frame: usize,
    base_f0_hz: f64,
    velocity: u8,
    style: NoteStyle,
    attack_unit: Option<LoadedUnit>,
    /// Playback duration of `attack_unit` in output frames.
    attack_out_frames: usize,
    /// Source frame end inside `attack_unit` corresponding to `attack_out_frames`.
    attack_src_end: f64,
    sustain_unit: Option<LoadedUnit>,
    /// Linear normalization scale equalizing `attack_unit` -> `sustain_unit` loudness.
    sustain_norm: f64,
    release_frames: usize,
    legato_from_prev: bool,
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
        let mut raw_notes: Vec<(f64, f64, u8, u8, String, NoteStyle)> = Vec::new();
        let mut dyn_pts: Vec<(f64, i32)> = Vec::new();
        let mut pit_pts: Vec<(f64, i32)> = Vec::new();
        let mut pbs_pts: Vec<(f64, i32)> = Vec::new();
        let mut bri_pts: Vec<(f64, i32)> = Vec::new();
        let mut cle_pts: Vec<(f64, i32)> = Vec::new();
        let mut gen_pts: Vec<(f64, i32)> = Vec::new();
        let mut ope_pts: Vec<(f64, i32)> = Vec::new();
        let mut bre_pts: Vec<(f64, i32)> = Vec::new();

        for ev in &stream.events {
            match ev {
                DaisyEvent::NoteOn {
                    time_ms,
                    duration_ms,
                    note,
                    velocity,
                    phonemes,
                    style,
                } => {
                    raw_notes.push((
                        *time_ms,
                        *duration_ms,
                        note.0,
                        *velocity,
                        phonemes.clone(),
                        style.clone(),
                    ));
                }
                DaisyEvent::ControlChange {
                    time_ms,
                    kind,
                    value,
                } => match kind {
                    ControlKind::Dyn => dyn_pts.push((*time_ms, *value)),
                    ControlKind::Pit => pit_pts.push((*time_ms, *value)),
                    ControlKind::Pbs => pbs_pts.push((*time_ms, *value)),
                    ControlKind::Bri => bri_pts.push((*time_ms, *value)),
                    ControlKind::Cle => cle_pts.push((*time_ms, *value)),
                    ControlKind::Gen => gen_pts.push((*time_ms, *value)),
                    ControlKind::Ope => ope_pts.push((*time_ms, *value)),
                    ControlKind::Bre => bre_pts.push((*time_ms, *value)),
                    ControlKind::Por => {}
                },
                DaisyEvent::SingerChange { .. } => {}
            }
        }

        if raw_notes.is_empty() {
            return Vec::new();
        }

        // Plan phonetic units with consonant pre-onset & velocity-driven articulation timing.
        let mut planned: Vec<PlannedNote> = Vec::with_capacity(raw_notes.len());
        let mut prev_vowel = String::from("Sil");
        let mut prev_end_frame: usize = 0;

        for (idx, (time_ms, dur_ms, midi_num, vel, ph_str, style)) in raw_notes.iter().enumerate() {
            let start_frame = (*time_ms / hop_ms).round().max(0.0) as usize;
            let dur_frames = (*dur_ms / hop_ms).round().max(3.0) as usize;
            let end_frame = start_frame + dur_frames;
            let base_f0 = 440.0 * 2.0_f64.powf((f64::from(*midi_num) - 69.0) / 12.0);
            let f0_f32 = base_f0 as f32;

            let tokens: Vec<&str> = ph_str.split_whitespace().collect();
            let (onset_c, vowel): (Option<&str>, String) = match tokens.as_slice() {
                [] => (None, "a".to_string()),
                ["-"] => (
                    None,
                    if prev_vowel == "Sil" {
                        "a".to_string()
                    } else {
                        prev_vowel.clone()
                    },
                ),
                [single] => (None, (*single).to_string()),
                [c, v, ..] => (Some(*c), (*v).to_string()),
            };

            let gap_frames = start_frame.saturating_sub(prev_end_frame);
            let legato_from_prev = idx > 0 && gap_frames <= 6;

            let attack_unit = if let Some(c) = onset_c {
                voice.select_articulation(c, &vowel, f0_f32)
            } else if legato_from_prev && prev_vowel != "Sil" && prev_vowel != vowel {
                voice.select_articulation(&prev_vowel, &vowel, f0_f32)
            } else {
                voice.select_articulation("Sil", &vowel, f0_f32)
            };

            let sustain_unit = voice.select_stationary(&vowel, f0_f32);

            // Velocity factor: vel=64 -> 1.0x, vel=127 -> faster (0.55x), vel=20 -> slower (1.4x).
            let vel_time_scale = (1.0 - (f64::from(*vel) - 64.0) / 140.0).clamp(0.55, 1.45);

            let (attack_out_frames, attack_src_end, pre_onset) = match &attack_unit {
                Some(u) => {
                    let src_len = u.frames.len();
                    // Consonant-to-vowel split from ARTp segment boundary or first voiced frame.
                    let c_split = u
                        .segments
                        .first()
                        .map(|s| s[1] as usize)
                        .filter(|&s| s > 0 && s < src_len)
                        .unwrap_or_else(|| first_voiced_frame(&u.frames));

                    if onset_c.is_some() {
                        // Crisp consonant + short vowel entry so full vowel peaks right on beat.
                        let scaled_c = ((c_split as f64) * vel_time_scale).round() as usize;
                        let target_c = scaled_c.clamp(2, 7);
                        let tail_v = (src_len.saturating_sub(c_split)).min(4);
                        let out_len = (target_c + tail_v).min(dur_frames * 2 / 3).max(3);
                        let src_end = (c_split + tail_v).min(src_len).max(1) as f64;
                        // Pre-onset consonant so the vowel nucleus lands tightly on start_frame.
                        let pre = if idx > 0 { target_c.min(7) } else { target_c.min(3) };
                        (out_len, src_end, pre)
                    } else if legato_from_prev {
                        let out_len = 4usize.min(dur_frames / 2).max(2);
                        let src_end = src_len.clamp(1, 10) as f64;
                        (out_len, src_end, 2)
                    } else {
                        let out_len = 4usize.min(dur_frames / 2).max(2);
                        let src_end = src_len.clamp(1, 8) as f64;
                        (out_len, src_end, 1)
                    }
                }
                None => (0, 0.0, 0),
            };

            // Compensate ~2-hop (11.6ms) linear-interpolation + attack centroid latency to align
            // tightly to VOCALOID3's exact note onset timeline.
            let aligned_start = start_frame.saturating_sub(2);
            let aligned_end = end_frame.saturating_sub(2).max(aligned_start + 2);
            let onset_frame = if idx > 0 {
                aligned_start
                    .saturating_sub(pre_onset)
                    .max(prev_end_frame.saturating_sub(6))
            } else {
                aligned_start.saturating_sub(pre_onset)
            };

            // Equalize sustain unit level against attack tail so ARTp -> STAp never jumps in loudness.
            let sustain_norm = match (&attack_unit, &sustain_unit) {
                (Some(att), Some(sus)) => {
                    let att_e = unit_voiced_energy(&att.frames);
                    let sus_e = unit_voiced_energy(&sus.frames);
                    if att_e > 1e-4 && sus_e > 1e-4 {
                        (att_e / sus_e).clamp(0.55, 1.8)
                    } else {
                        1.0
                    }
                }
                _ => 1.0,
            };

            let next_start_frame = raw_notes
                .get(idx + 1)
                .map(|n| (n.0 / hop_ms).round().max(0.0) as usize);
            let followed_by_rest = match next_start_frame {
                Some(ns) => ns > end_frame + 6,
                None => true,
            };
            let release_frames = if followed_by_rest { 4 } else { 0 };

            planned.push(PlannedNote {
                start_frame: aligned_start,
                onset_frame,
                end_frame: aligned_end,
                base_f0_hz: base_f0,
                velocity: *vel,
                style: style.clone(),
                attack_unit,
                attack_out_frames,
                attack_src_end,
                sustain_unit,
                sustain_norm,
                release_frames,
                legato_from_prev,
            });

            prev_vowel = vowel;
            prev_end_frame = aligned_end;
        }

        let max_note_end = planned
            .iter()
            .map(|n| n.end_frame + n.release_frames)
            .max()
            .unwrap_or(0);
        let tail_frames = (tail_ms / hop_ms).ceil().max(4.0) as usize;
        let total_frames = max_note_end + tail_frames;

        let mut pcm_f32 = vec![0.0_f32; total_frames * HOP_SAMPLES];

        // Persistent harmonic oscillator bank & breath noise state.
        let mut phases = [0.0_f64; MAX_HARMONICS];
        let mut prev_freqs = [0.0_f64; MAX_HARMONICS];
        let mut prev_amps = [0.0_f64; MAX_HARMONICS];
        let mut smoothed_f0 = planned[0].base_f0_hz;
        let mut active_idx = 0usize;
        let mut vib_phase = 0.0_f64;
        let mut rng_state: u32 = 0x1234_5678;
        let mut prev_noise = 0.0_f64;

        for frame_idx in 0..total_frames {
            let t_ms = (frame_idx as f64) * hop_ms;

            // Switch to next note at its consonant pre-onset frame.
            while active_idx + 1 < planned.len() && frame_idx >= planned[active_idx + 1].onset_frame
            {
                active_idx += 1;
                vib_phase = 0.0;
            }
            let note = &planned[active_idx];

            let in_main = frame_idx >= note.onset_frame && frame_idx < note.end_frame;
            let in_release =
                frame_idx >= note.end_frame && frame_idx < note.end_frame + note.release_frames;

            let mut target_freqs = [0.0_f64; MAX_HARMONICS];
            let mut target_amps = [0.0_f64; MAX_HARMONICS];
            let mut unvoiced_slice = [0.0_f32; HOP_SAMPLES];
            let mut breath_level = 0.0_f64;

            if in_main || in_release {
                // Continuous pitch: note F0 + PIT/PBS + vibrato + crisp legato portamento.
                let pit = eval_interp_ctrl(&pit_pts, t_ms, 0.0);
                let pbs = eval_step_ctrl(&pbs_pts, t_ms, 2).clamp(1, 24);
                let bend_semitones = (pit / 8192.0) * f64::from(pbs);

                // Vibrato modulation when vibLen > 0 && vibType > 0.
                let note_len_frames = note.end_frame.saturating_sub(note.start_frame).max(1);
                let pos_in_note = frame_idx.saturating_sub(note.start_frame);
                let vib_semitones = if note.style.vib_len > 0 && note.style.vib_type > 0 {
                    let frac_note = (pos_in_note as f64) / (note_len_frames as f64);
                    let vib_start = 1.0 - (f64::from(note.style.vib_len).clamp(0.0, 100.0) / 100.0);
                    if frac_note >= vib_start && !in_release {
                        let vib_progress = ((frac_note - vib_start) / (1.0 - vib_start).max(1e-3))
                            .clamp(0.0, 1.0);
                        let pos_nrm = (vib_progress * 65536.0) as u32;
                        let dep_raw = eval_seq_attr(&note.style.vib_dep, pos_nrm, 64);
                        let rate_raw = eval_seq_attr(&note.style.vib_rate, pos_nrm, 64);
                        // VOCALOID default vib rate ~5.6 Hz at 64, depth ~0.35 semitones at 64.
                        let rate_hz = (3.5 + (f64::from(rate_raw) / 127.0) * 4.5).clamp(2.5, 9.0);
                        let depth_st = (f64::from(dep_raw) / 127.0) * 0.70;
                        let ramp = (vib_progress * 4.0).min(1.0);
                        vib_phase = (vib_phase + TAU * rate_hz * (hop_ms / 1000.0)) % TAU;
                        vib_phase.sin() * depth_st * ramp
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };

                let desired_f0 =
                    note.base_f0_hz * 2.0_f64.powf((bend_semitones + vib_semitones) / 12.0);
                if frame_idx == note.onset_frame && !note.legato_from_prev {
                    smoothed_f0 = desired_f0;
                } else {
                    // Fast ~14ms legato glide (alpha = 0.55 per 5.8ms hop).
                    smoothed_f0 += (desired_f0 - smoothed_f0) * 0.55;
                }

                // Dynamics & phrasing contour (accent swell + gentle natural decay).
                let dyn_val = eval_interp_ctrl(&dyn_pts, t_ms, 64.0).clamp(1.0, 127.0);
                let dyn_gain = (dyn_val / 64.0).powf(1.25).clamp(0.05, 2.2);
                let vel_gain = (0.75 + (f64::from(note.velocity) / 127.0) * 0.45).clamp(0.5, 1.3);

                let timbre = TimbreParams {
                    gender: eval_interp_ctrl(&gen_pts, t_ms, 64.0).clamp(0.0, 127.0),
                    bri: eval_interp_ctrl(&bri_pts, t_ms, 64.0).clamp(0.0, 127.0),
                    cle: eval_interp_ctrl(&cle_pts, t_ms, 0.0).clamp(0.0, 127.0),
                    ope: eval_interp_ctrl(&ope_pts, t_ms, f64::from(note.style.opening))
                        .clamp(0.0, 127.0),
                };
                let bre_val = eval_interp_ctrl(&bre_pts, t_ms, 0.0).clamp(0.0, 127.0);

                let rel_frame = frame_idx.saturating_sub(note.onset_frame);
                let total_note_span = note.end_frame.saturating_sub(note.onset_frame).max(1);
                let note_progress = (rel_frame as f64) / (total_note_span as f64);

                let phrasing_env = if in_release {
                    let rpos = frame_idx - note.end_frame;
                    let rlen = note.release_frames.max(1);
                    (1.0 - ((rpos as f64 + 0.5) / (rlen as f64))).max(0.0)
                } else {
                    let atk_boost = if rel_frame < 2 {
                        0.75 + 0.25 * ((rel_frame as f64 + 1.0) / 2.0)
                            * (0.92 + 0.16 * (f64::from(note.style.accent) / 100.0))
                    } else {
                        1.0
                    };
                    // Subtle vocal phrasing taper toward end of sustained note.
                    let decay_amt = (f64::from(note.style.decay) / 100.0) * 0.20;
                    let dec_mul = 1.0 - decay_amt * note_progress.clamp(0.0, 1.0);
                    atk_boost * dec_mul
                };

                let total_gain = dyn_gain * vel_gain * phrasing_env;

                // Select active SMS frame; ONLY mix `SND ` PCM when frame is UNVOICED!
                let mut is_voiced_frame = false;
                if rel_frame < note.attack_out_frames && !in_release {
                    let att = note.attack_unit.as_ref().expect("attack_unit present");
                    let src_pos = ((rel_frame as f64) / (note.attack_out_frames.max(1) as f64))
                        * note.attack_src_end;
                    let af = (src_pos.floor() as usize).min(att.frames.len() - 1);
                    let frame = &att.frames[af];
                    let active_h = frame.active_harmonics();

                    if active_h.is_empty() {
                        // Pure unvoiced consonant (s, k, t, p, h): play raw aligned SND PCM!
                        copy_unvoiced_hop(&att.residual_pcm, af, total_gain, &mut unvoiced_slice);
                    } else {
                        is_voiced_frame = true;
                        let xfade_len = 3usize.min(note.attack_out_frames);
                        let into_xfade = rel_frame + xfade_len >= note.attack_out_frames;
                        if into_xfade && let Some(sus) = &note.sustain_unit {
                            let alpha = ((rel_frame + xfade_len + 1 - note.attack_out_frames)
                                as f64)
                                / ((xfade_len + 1) as f64);
                            let sf = ping_pong_frame(0, sus.frames.len());
                            fill_harmonics_blended(
                                frame,
                                att.mean_f0_hz,
                                1.0,
                                &sus.frames[sf],
                                sus.mean_f0_hz,
                                note.sustain_norm,
                                alpha,
                                smoothed_f0,
                                total_gain,
                                &timbre,
                                &mut target_freqs,
                                &mut target_amps,
                            );
                        } else {
                            fill_harmonics_from_frame(
                                frame,
                                att.mean_f0_hz,
                                smoothed_f0,
                                total_gain,
                                &timbre,
                                &mut target_freqs,
                                &mut target_amps,
                            );
                        }
                    }
                } else if let Some(sus) = &note.sustain_unit {
                    is_voiced_frame = true;
                    let sus_rel = rel_frame.saturating_sub(note.attack_out_frames);
                    let sf = ping_pong_frame(sus_rel, sus.frames.len());
                    fill_harmonics_from_frame(
                        &sus.frames[sf],
                        sus.mean_f0_hz,
                        smoothed_f0,
                        total_gain * note.sustain_norm,
                        &timbre,
                        &mut target_freqs,
                        &mut target_amps,
                    );
                } else if let Some(att) = &note.attack_unit {
                    let af = (att.frames.len().saturating_sub(1)).min(rel_frame);
                    let frame = &att.frames[af];
                    if frame.active_harmonics().is_empty() {
                        copy_unvoiced_hop(&att.residual_pcm, af, total_gain, &mut unvoiced_slice);
                    } else {
                        is_voiced_frame = true;
                        fill_harmonics_from_frame(
                            frame,
                            att.mean_f0_hz,
                            smoothed_f0,
                            total_gain,
                            &timbre,
                            &mut target_freqs,
                            &mut target_amps,
                        );
                    }
                }

                if is_voiced_frame {
                    // Subtle high-frequency breath air (calibrated to match VOCALOID3's -60 dB high band).
                    breath_level = (0.0006 + (bre_val / 127.0) * 0.012) * total_gain;
                }
            }

            // Synthesize this 256-sample hop with sample-accurate amplitude & frequency interpolation.
            let out_base = frame_idx * HOP_SAMPLES;
            for s_idx in 0..HOP_SAMPLES {
                let frac = (s_idx as f64) / (HOP_SAMPLES as f64);
                let mut sum = f64::from(unvoiced_slice[s_idx]) * UNVOICED_SND_GAIN;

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

                if breath_level > 1e-6 {
                    // Simple 1st-order high-pass white noise for airy vocal breathiness.
                    rng_state = rng_state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let white = (f64::from((rng_state >> 9) as i32) / 4_194_304.0) - 1.0;
                    let hp = white - 0.85 * prev_noise;
                    prev_noise = white;
                    sum += hp * breath_level;
                }

                // Soft limiter with wide linear headroom.
                let limited = (sum * 0.90).tanh() / 0.90_f64.tanh();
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

fn first_voiced_frame(frames: &[SmsFrame]) -> usize {
    frames
        .iter()
        .position(|f| !f.active_harmonics().is_empty())
        .unwrap_or(0)
}

fn unit_voiced_energy(frames: &[SmsFrame]) -> f64 {
    let mut sum = 0.0_f64;
    let mut count = 0usize;
    for frm in frames {
        let h = frm.active_harmonics();
        if h.is_empty() {
            continue;
        }
        let mut frame_p = 0.0_f64;
        for &(_, db, _) in &h {
            if db > -80.0 {
                let a = 10.0_f64.powf(f64::from(db) / 20.0);
                frame_p += a * a;
            }
        }
        sum += frame_p.sqrt();
        count += 1;
    }
    if count == 0 {
        0.0
    } else {
        sum / (count as f64)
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

fn eval_interp_ctrl(pts: &[(f64, i32)], t_ms: f64, default_val: f64) -> f64 {
    if pts.is_empty() {
        return default_val;
    }
    let idx = pts.partition_point(|&(pt_t, _)| pt_t <= t_ms);
    if idx == 0 {
        return default_val;
    }
    if idx >= pts.len() {
        return f64::from(pts[pts.len() - 1].1);
    }
    let (t0, v0) = pts[idx - 1];
    let (t1, v1) = pts[idx];
    let span = (t1 - t0).max(1e-6);
    let frac = ((t_ms - t0) / span).clamp(0.0, 1.0);
    f64::from(v0) + (f64::from(v1) - f64::from(v0)) * frac
}

fn eval_seq_attr(pts: &[(u32, u8)], pos_nrm: u32, default_val: u8) -> u8 {
    if pts.is_empty() {
        return default_val;
    }
    let mut val = default_val;
    for &(p, v) in pts {
        if p <= pos_nrm {
            val = v;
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

fn copy_unvoiced_hop(pcm: &[f32], frame_idx: usize, gain: f64, out: &mut [f32; HOP_SAMPLES]) {
    let base = frame_idx * HOP_SAMPLES;
    let g = gain as f32;
    for (i, dst) in out.iter_mut().enumerate() {
        *dst = pcm.get(base + i).copied().unwrap_or(0.0) * g;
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

fn timbre_db_offset(freq_hz: f64, timbre: &TimbreParams) -> f64 {
    let mut db = 0.0_f64;
    // Gentle anti-sibilance shelf above 6 kHz only (FRM2 already encodes true glottal slope).
    if freq_hz > 6000.0 {
        let oct = (freq_hz / 6000.0).log2().min(2.0);
        db -= 2.0 * oct;
    }
    // BRI: spectral tilt above 1 kHz (-8..+8 dB at 8 kHz).
    if freq_hz > 1000.0 {
        let oct = (freq_hz / 1000.0).log2().min(3.5);
        db += ((timbre.bri - 64.0) / 64.0) * 2.5 * oct;
    }
    // CLE: presence boost around 2.5..6 kHz.
    if (1800.0..=7500.0).contains(&freq_hz) && timbre.cle > 0.5 {
        let bell = 1.0 - ((freq_hz - 4000.0).abs() / 3500.0).min(1.0);
        db += (timbre.cle / 127.0) * 6.0 * bell;
    }
    // OPE: darkens upper formants when opening < 127.
    if freq_hz > 1200.0 && timbre.ope < 126.5 {
        let closed = (127.0 - timbre.ope) / 127.0;
        let oct = (freq_hz / 1200.0).log2().min(3.5);
        db -= closed * 3.5 * oct;
    }
    db
}

/// Evaluate Yamaha's EpR continuous vocal-tract + excitation envelope (in dB) at `freq_hz`.
fn eval_epr_envelope_db(frame: &SmsFrame, freq_hz: f64) -> Option<f64> {
    let src = frame.epr_source.as_ref()?;
    let mut db = f64::from(src.gain_db)
        + f64::from(src.slope_db) * ((f64::from(src.slope_exp) * freq_hz).exp() - 1.0);
    for r in frame
        .vocal_tract_resonances
        .iter()
        .chain(src.resonances.iter())
    {
        let half_bw = (r.bandwidth_hz * 0.5).max(1.0);
        let x = (freq_hz - r.freq_hz) / half_bw;
        db += r.gain_db * (-0.5 * x * x).exp();
    }
    if let Some(diff) = &frame.epr_diff_env {
        db += f64::from(diff.eval((freq_hz / 22_050.0) as f32));
    }
    Some(db)
}

fn fill_harmonics_from_frame(
    frame: &SmsFrame,
    src_f0_fallback: f32,
    target_f0_hz: f64,
    gain: f64,
    timbre: &TimbreParams,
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
    // GEN warps the formant lookup frequency.
    let gen_warp = 2.0_f64.powf((timbre.gender - 64.0) * 0.005);
    // Blend EpR continuous formant model when source F0 is high (sparse harmonics) or shifted down.
    let epr_weight = if frame.epr_source.is_some() && src_f0 > 400.0 {
        0.25
    } else {
        0.0
    };

    for k in 0..MAX_HARMONICS {
        let freq = ((k + 1) as f64) * target_f0_hz;
        if freq >= MAX_SYNTH_FREQ_HZ {
            break;
        }
        out_freqs[k] = freq;
        let lookup_hz = freq * gen_warp;
        let harm_db = eval_envelope_db(&harmonics, lookup_hz);
        let base_db = match (harm_db, epr_weight > 0.0) {
            (Some(hdb), true) => {
                if let Some(edb) = eval_epr_envelope_db(frame, lookup_hz) {
                    Some(hdb * (1.0 - epr_weight) + edb * epr_weight)
                } else {
                    Some(hdb)
                }
            }
            (Some(hdb), false) => Some(hdb),
            (None, _) => eval_epr_envelope_db(frame, lookup_hz),
        };
        if let Some(bdb) = base_db {
            let db = bdb + timbre_db_offset(freq, timbre);
            if db > -95.0 {
                let lin = 10.0_f64.powf(db / 20.0);
                out_amps[k] = lin * energy_scale * HARMONIC_GAIN * gain;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_harmonics_blended(
    frame_a: &SmsFrame,
    f0_a: f32,
    norm_a: f64,
    frame_b: &SmsFrame,
    f0_b: f32,
    norm_b: f64,
    alpha: f64,
    target_f0_hz: f64,
    gain: f64,
    timbre: &TimbreParams,
    out_freqs: &mut [f64; MAX_HARMONICS],
    out_amps: &mut [f64; MAX_HARMONICS],
) {
    let mut amps_a = [0.0_f64; MAX_HARMONICS];
    let mut amps_b = [0.0_f64; MAX_HARMONICS];
    fill_harmonics_from_frame(
        frame_a,
        f0_a,
        target_f0_hz,
        gain * norm_a * (1.0 - alpha),
        timbre,
        out_freqs,
        &mut amps_a,
    );
    fill_harmonics_from_frame(
        frame_b,
        f0_b,
        target_f0_hz,
        gain * norm_b * alpha,
        timbre,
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

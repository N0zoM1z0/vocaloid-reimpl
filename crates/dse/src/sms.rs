//! Clean-room Hybrid Harmonic-plus-Residual Sinusoidal Modeling Synthesizer (SMS / HNM).
//!
//! Combines the verified VOCALOID3 `DSE3.dll` DSP components into a click-free, alias-free
//! vocal synthesizer:
//! - **Harmonic track (continuous-phase oscillator bank)**:
//!   - Formant-preserving spectral envelope combining `FRM2` harmonic peaks and Yamaha's
//!     continuous EpR (`RESO_1` + `RESO_2` + `ENV_2`) vocal-tract model.
//!   - Real-cepstrum minimum-phase harmonic phase initialization (`sub_10012D90`).
//!   - Exact sample-by-sample frequency & amplitude interpolation across every 256-sample hop
//!     (zero hop-rate sideband leakage, clean pitch glides and vibrato).
//!   - Inter-unit spectral continuity smoothing (`0.85^n` dB decay clamped to `±15 dB`) plus
//!     smooth `ARTp -> STAp` crossfade blending.
//! - **Authentic singer residual & unvoiced consonants (512-pt IFFT COLA OLA)**:
//!   - Zero-phase 512-sample Hann-windowed 1024-pt FFT analysis of `.ddb` `SND ` PCM.
//!   - On **unvoiced** consonant frames (`s`, `k`, `t`, `p`, `h`), plays the exact windowed
//!     `SND ` FFT with `DSE3.dll` unvoiced dynamic scaling (`sub_1000FB50`).
//!   - On **voiced** frames, subtracts the recorded `FRM2` harmonic mainlobes from the `SND `
//!     FFT in frequency domain to extract the singer's true pitch-free stochastic breath
//!     residual (`R = X_src - H_src`), shaped by `BRE` and spectral timbre controls — zero
//!     synthetic white noise hiss and zero original-pitch clash.

use crate::fft::{
    Complex, analyze_snd_frame_1024, compute_min_phase_cepstrum, hann_512_mainlobe,
    interp_complex_spectrum, make_hann_512, synthesize_frame_512,
};
use crate::voice::{LoadedUnit, VoiceBank};
use std::f64::consts::TAU;
use v3_core::{ControlKind, DEFAULT_SAMPLE_RATE, DSE_FRAME_SAMPLES, NoteStyle};
use v3_daisy::{DaisyEvent, DaisyStream};
use v3_dbm::SmsFrame;

const MAX_HARMONICS: usize = 128;
const MAX_SYNTH_FREQ_HZ: f64 = 18_500.0;
const HOP_SAMPLES: usize = DSE_FRAME_SAMPLES;
const SYN_FFT_SIZE: usize = 512;
const SYN_BINS: usize = SYN_FFT_SIZE / 2 + 1;
const ANAL_FFT_SIZE: usize = 1024;
const ANAL_MAX_BIN: usize = ANAL_FFT_SIZE / 2;
const HARMONIC_GAIN: f64 = 0.41;
const UNVOICED_SND_GAIN: f64 = 0.55;
const VOICED_RESIDUAL_BASE_GAIN: f64 = 0.62;

pub(crate) struct TimbreParams {
    pub(crate) gender: f64,       // 0..127, 64 neutral
    pub(crate) bri: f64,          // 0..127, 64 neutral
    pub(crate) cle: f64,          // 0..127, 0 neutral
    pub(crate) ope: f64,          // 0..127, 127 neutral (CC OPE)
    pub(crate) note_opening: f64, // 0..127, per-note subtle mouth opening nuance
    pub(crate) dyn_norm: f64,     // 0..1, 0.504 neutral (vocal effort spectral tilt)
    pub(crate) bre_norm: f64,     // 0..1, 0 neutral (breathiness residual gain)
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
                    let c_split = u
                        .segments
                        .first()
                        .map(|s| s[1] as usize)
                        .filter(|&s| s > 0 && s < src_len)
                        .unwrap_or_else(|| first_voiced_frame(&u.frames));

                    if onset_c.is_some() {
                        let scaled_c = ((c_split as f64) * vel_time_scale).round() as usize;
                        let target_c = scaled_c.clamp(2, 7);
                        let tail_v = (src_len.saturating_sub(c_split)).min(4);
                        let out_len = (target_c + tail_v).min(dur_frames * 2 / 3).max(3);
                        let src_end = (c_split + tail_v).min(src_len).max(1) as f64;
                        let pre = if idx > 0 {
                            target_c.min(7)
                        } else {
                            target_c.min(3)
                        };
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

            // Compensate 1-hop framing/interpolation latency so vowel centroids align tightly (~0 ms).
            let aligned_start = start_frame.saturating_sub(1);
            let aligned_end = end_frame.saturating_sub(1).max(aligned_start + 2);
            let onset_frame = if idx > 0 {
                aligned_start
                    .saturating_sub(pre_onset)
                    .max(prev_end_frame.saturating_sub(6))
            } else {
                aligned_start.saturating_sub(pre_onset)
            };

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

        let mut pcm_i16 = vec![0i16; total_frames * HOP_SAMPLES];

        // Persistent harmonic oscillator bank & 512-pt IFFT residual OLA state.
        let hann_512 = make_hann_512();
        let mut anal_fft = [Complex::ZERO; ANAL_FFT_SIZE];
        let mut res_half = [Complex::ZERO; SYN_BINS];
        let mut res_work = [Complex::ZERO; SYN_FFT_SIZE];
        let mut res_time = [0.0_f64; SYN_FFT_SIZE];
        let mut res_ola = [0.0_f64; SYN_FFT_SIZE];

        let mut phases = [0.0_f64; MAX_HARMONICS];
        let mut prev_freqs = [0.0_f64; MAX_HARMONICS];
        let mut prev_amps = [0.0_f64; MAX_HARMONICS];
        let mut prev_voiced = false;
        let mut smoothed_f0 = planned[0].base_f0_hz;
        let mut active_idx = 0usize;
        let mut vib_phase = 0.0_f64;

        // Inter-unit spectral continuity smoothing (`sub_10012D90` lines 488-611).
        let mut prev_unit_tag: usize = usize::MAX;
        let mut prev_harm_db = [-120.0_f64; MAX_HARMONICS];
        let mut smooth_delta_db = [0.0_f64; MAX_HARMONICS];

        for frame_idx in 0..total_frames {
            let t_ms = (frame_idx as f64) * hop_ms;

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
            res_half.fill(Complex::ZERO);
            let mut res_out_gain = 0.0_f64;
            let mut is_voiced_frame = false;

            if in_main || in_release {
                // Continuous pitch: note F0 + PIT/PBS + vibrato + crisp legato portamento.
                let pit = eval_interp_ctrl(&pit_pts, t_ms, 0.0);
                let pbs = eval_step_ctrl(&pbs_pts, t_ms, 2).clamp(1, 24);
                let bend_semitones = (pit / 8192.0) * f64::from(pbs);

                let note_len_frames = note.end_frame.saturating_sub(note.start_frame).max(1);
                let pos_in_note = frame_idx.saturating_sub(note.start_frame);
                let vib_semitones = if note.style.vib_len > 0 && note.style.vib_type > 0 {
                    let frac_note = (pos_in_note as f64) / (note_len_frames as f64);
                    let vib_start =
                        1.0 - (f64::from(note.style.vib_len).clamp(0.0, 100.0) / 100.0);
                    if frac_note >= vib_start && !in_release {
                        let vib_progress = ((frac_note - vib_start) / (1.0 - vib_start).max(1e-3))
                            .clamp(0.0, 1.0);
                        let pos_nrm = (vib_progress * 65536.0) as u32;
                        let dep_raw = eval_seq_attr(&note.style.vib_dep, pos_nrm, 64);
                        let rate_raw = eval_seq_attr(&note.style.vib_rate, pos_nrm, 64);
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
                    smoothed_f0 += (desired_f0 - smoothed_f0) * 0.55;
                }

                // Exact DSE3.dll DYN curve (`sub_100190B0` lines 168-172):
                // log10(1.0 + 9.0 * dyn_norm), normalized to 1.0 at neutral DYN=64.
                let dyn_val = eval_interp_ctrl(&dyn_pts, t_ms, 64.0).clamp(0.0, 127.0);
                let dyn_norm = dyn_val / 127.0;
                let dyn_gain = ((1.0 + 9.0 * dyn_norm).log10() / 5.5_f64.log10()).clamp(0.02, 1.5);
                let vel_gain = (0.75 + (f64::from(note.velocity) / 127.0) * 0.45).clamp(0.5, 1.3);

                let bre_val = eval_interp_ctrl(&bre_pts, t_ms, 0.0).clamp(0.0, 127.0);
                let timbre = TimbreParams {
                    gender: eval_interp_ctrl(&gen_pts, t_ms, 64.0).clamp(0.0, 127.0),
                    bri: eval_interp_ctrl(&bri_pts, t_ms, 64.0).clamp(0.0, 127.0),
                    cle: eval_interp_ctrl(&cle_pts, t_ms, 0.0).clamp(0.0, 127.0),
                    ope: eval_interp_ctrl(&ope_pts, t_ms, 127.0).clamp(0.0, 127.0),
                    note_opening: f64::from(note.style.opening).clamp(0.0, 127.0),
                    dyn_norm,
                    bre_norm: bre_val / 127.0,
                };

                let rel_frame = frame_idx.saturating_sub(note.onset_frame);
                let total_note_span = note.end_frame.saturating_sub(note.onset_frame).max(1);
                let note_progress = (rel_frame as f64) / (total_note_span as f64);

                let phrasing_env = if in_release {
                    let rpos = frame_idx - note.end_frame;
                    let rlen = note.release_frames.max(1);
                    (1.0 - ((rpos as f64 + 0.5) / (rlen as f64))).max(0.0)
                } else {
                    let atk_boost = if rel_frame < 2 {
                        0.75 + 0.25
                            * ((rel_frame as f64 + 1.0) / 2.0)
                            * (0.92 + 0.16 * (f64::from(note.style.accent) / 100.0))
                    } else {
                        1.0
                    };
                    let decay_amt = (f64::from(note.style.decay) / 100.0) * 0.20;
                    let dec_mul = 1.0 - decay_amt * note_progress.clamp(0.0, 1.0);
                    atk_boost * dec_mul
                };

                let total_gain = dyn_gain * vel_gain * phrasing_env;
                res_out_gain = total_gain;

                // Select active SMS frame(s) and extract authentic SND residual / unvoiced FFT.
                let mut target_db = [-120.0_f64; MAX_HARMONICS];
                let mut n_harm = 0usize;
                let mut unit_tag = active_idx * 2;
                let mut residual_src: Option<(&LoadedUnit, usize, &SmsFrame, bool)> = None;

                if rel_frame < note.attack_out_frames && !in_release {
                    let att = note.attack_unit.as_ref().expect("attack_unit present");
                    let src_pos = ((rel_frame as f64) / (note.attack_out_frames.max(1) as f64))
                        * note.attack_src_end;
                    let af = (src_pos.floor() as usize).min(att.frames.len() - 1);
                    let frame = &att.frames[af];
                    let active_h = frame.active_harmonics();

                    if active_h.is_empty() {
                        residual_src = Some((att, af, frame, false));
                        smooth_delta_db.fill(0.0);
                    } else {
                        is_voiced_frame = true;
                        residual_src = Some((att, af, frame, true));
                        let xfade_len = 3usize.min(note.attack_out_frames);
                        let into_xfade = rel_frame + xfade_len >= note.attack_out_frames;
                        if into_xfade && let Some(sus) = &note.sustain_unit {
                            let alpha = ((rel_frame + xfade_len + 1 - note.attack_out_frames)
                                as f64)
                                / ((xfade_len + 1) as f64);
                            let sf = ping_pong_frame(0, sus.frames.len());
                            let mut db_a = [-120.0_f64; MAX_HARMONICS];
                            let mut db_b = [-120.0_f64; MAX_HARMONICS];
                            let na = eval_frame_harmonics_db(
                                frame,
                                &active_h,
                                att.mean_f0_hz,
                                smoothed_f0,
                                1.0,
                                &timbre,
                                &mut db_a,
                            );
                            let sus_h = sus.frames[sf].active_harmonics();
                            let nb = eval_frame_harmonics_db(
                                &sus.frames[sf],
                                &sus_h,
                                sus.mean_f0_hz,
                                smoothed_f0,
                                note.sustain_norm,
                                &timbre,
                                &mut db_b,
                            );
                            n_harm = na.max(nb);
                            for k in 0..n_harm {
                                let a = if db_a[k] > -105.0 {
                                    10.0_f64.powf(db_a[k] / 20.0) * (1.0 - alpha)
                                } else {
                                    0.0
                                };
                                let b = if db_b[k] > -105.0 {
                                    10.0_f64.powf(db_b[k] / 20.0) * alpha
                                } else {
                                    0.0
                                };
                                let sum = a + b;
                                target_db[k] = if sum > 1e-6 {
                                    20.0 * sum.log10()
                                } else {
                                    -120.0
                                };
                            }
                        } else {
                            n_harm = eval_frame_harmonics_db(
                                frame,
                                &active_h,
                                att.mean_f0_hz,
                                smoothed_f0,
                                1.0,
                                &timbre,
                                &mut target_db,
                            );
                        }
                    }
                } else if let Some(sus) = &note.sustain_unit {
                    is_voiced_frame = true;
                    unit_tag = active_idx * 2 + 1;
                    let sus_rel = rel_frame.saturating_sub(note.attack_out_frames);
                    let sf = ping_pong_frame(sus_rel, sus.frames.len());
                    let frame = &sus.frames[sf];
                    let active_h = frame.active_harmonics();
                    residual_src = Some((sus, sf, frame, true));
                    n_harm = eval_frame_harmonics_db(
                        frame,
                        &active_h,
                        sus.mean_f0_hz,
                        smoothed_f0,
                        note.sustain_norm,
                        &timbre,
                        &mut target_db,
                    );
                } else if let Some(att) = &note.attack_unit {
                    let af = (att.frames.len().saturating_sub(1)).min(rel_frame);
                    let frame = &att.frames[af];
                    let active_h = frame.active_harmonics();
                    if active_h.is_empty() {
                        residual_src = Some((att, af, frame, false));
                        smooth_delta_db.fill(0.0);
                    } else {
                        is_voiced_frame = true;
                        residual_src = Some((att, af, frame, true));
                        n_harm = eval_frame_harmonics_db(
                            frame,
                            &active_h,
                            att.mean_f0_hz,
                            smoothed_f0,
                            1.0,
                            &timbre,
                            &mut target_db,
                        );
                    }
                }

                // Apply inter-unit spectral continuity smoothing (`sub_10012D90`) & fill oscillator targets.
                if is_voiced_frame && n_harm > 0 {
                    if unit_tag != prev_unit_tag && prev_voiced {
                        for k in 0..n_harm {
                            if prev_harm_db[k] > -95.0 && target_db[k] > -95.0 {
                                smooth_delta_db[k] =
                                    (prev_harm_db[k] - target_db[k]).clamp(-15.0, 15.0);
                            } else {
                                smooth_delta_db[k] = 0.0;
                            }
                        }
                        for d in &mut smooth_delta_db[n_harm..] {
                            *d = 0.0;
                        }
                    }
                    for k in 0..n_harm {
                        target_db[k] += smooth_delta_db[k];
                        smooth_delta_db[k] *= 0.85;
                        if smooth_delta_db[k].abs() < 0.1 {
                            smooth_delta_db[k] = 0.0;
                        }
                        let freq = ((k + 1) as f64) * smoothed_f0;
                        target_freqs[k] = freq;
                        if target_db[k] > -95.0 {
                            target_amps[k] = 10.0_f64.powf(target_db[k] / 20.0) * total_gain;
                        }
                    }
                    prev_harm_db[..n_harm].copy_from_slice(&target_db[..n_harm]);
                    prev_unit_tag = unit_tag;

                    // Initialize oscillator phases with minimum-phase cepstrum on voiced onset!
                    if !prev_voiced {
                        let mut min_ph = [0.0_f64; MAX_HARMONICS];
                        compute_min_phase_cepstrum(&target_db, n_harm, &mut min_ph);
                        for k in 0..n_harm {
                            phases[k] = min_ph[k].rem_euclid(TAU);
                        }
                    }
                }

                // Populate 512-pt residual / unvoiced spectrum from recorded SND PCM.
                if let Some((unit, src_fidx, frame, voiced)) = residual_src
                    && !unit.residual_pcm.is_empty()
                {
                    let center_sample = src_fidx * HOP_SAMPLES;
                    analyze_snd_frame_1024(
                        &unit.residual_pcm,
                        center_sample,
                        &hann_512,
                        &mut anal_fft,
                    );
                    if !voiced {
                        // Exact unvoiced consonant (`sub_1000FB50`) with DYN unvoiced tilt.
                        let mut d_unv = 0.6 - dyn_norm;
                        if d_unv < 0.0 {
                            d_unv *= 0.5;
                        }
                        let unv_dyn_scale = 10.0_f64.powf((-d_unv * 5.0) / 20.0);
                        let scale = UNVOICED_SND_GAIN * unv_dyn_scale;
                        for b in 0..SYN_BINS {
                            res_half[b] = anal_fft[b * 2].scale(scale);
                        }
                    } else {
                        // Voiced stochastic residual extraction: subtract recorded FRM2 harmonic
                        // mainlobes from SND FFT -> leaves authentic singer breath & friction!
                        extract_voiced_residual_spectrum(
                            &anal_fft,
                            &frame.active_harmonics(),
                            &timbre,
                            sr,
                            &mut res_half,
                        );
                    }
                }
            } else {
                smooth_delta_db.fill(0.0);
            }
            prev_voiced = is_voiced_frame;

            // 512-pt IFFT COLA for residual / unvoiced stream.
            synthesize_frame_512(&res_half, &mut res_work, &mut res_time);

            // Mix continuous-phase harmonic bank + phase-coherent residual OLA into output PCM.
            let out_base = frame_idx * HOP_SAMPLES;
            for s_idx in 0..HOP_SAMPLES {
                let frac = (s_idx as f64) / (HOP_SAMPLES as f64);
                let res_sample = res_ola[s_idx] + res_time[s_idx] * res_out_gain;
                res_ola[s_idx] =
                    res_ola[HOP_SAMPLES + s_idx] + res_time[HOP_SAMPLES + s_idx] * res_out_gain;
                res_ola[HOP_SAMPLES + s_idx] = 0.0;

                let mut sum = res_sample;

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

                // Wide linear headroom with gentle top-end safety saturation (matches DSE3 ±32765).
                let scaled = (sum * 32_765.0).clamp(-32_765.0, 32_765.0);
                pcm_i16[out_base + s_idx] = scaled.round() as i16;
            }

            prev_freqs = target_freqs;
            prev_amps = target_amps;
        }

        pcm_i16
    }
}

/// Subtract recorded `FRM2` harmonic mainlobes from `anal_fft` (`1024`-pt zero-phase Hann FFT)
/// to isolate the singer's authentic pitch-free stochastic breath & friction residual.
pub(crate) fn extract_voiced_residual_spectrum(
    anal_fft: &[Complex; ANAL_FFT_SIZE],
    src_harmonics: &[(f32, f32, f32)],
    timbre: &TimbreParams,
    sr: f64,
    out_half: &mut [Complex; SYN_BINS],
) {
    let syn_df = sr / (SYN_FFT_SIZE as f64);
    let anal_bins_per_hz = (ANAL_FFT_SIZE as f64) / sr;

    // Start from the downsampled 512-pt SND complex spectrum.
    for (b, dst) in out_half.iter_mut().enumerate().take(SYN_BINS) {
        *dst = anal_fft[b * 2];
    }

    // Subtract each recorded harmonic's exact 512-sample Hann mainlobe from `out_half`.
    for &(h_freq_f32, _, _) in src_harmonics {
        let h_freq = f64::from(h_freq_f32);
        if !(30.0..MAX_SYNTH_FREQ_HZ).contains(&h_freq) {
            continue;
        }
        let peak = interp_complex_spectrum(anal_fft, h_freq * anal_bins_per_hz, ANAL_MAX_BIN);
        let center_bin = (h_freq / syn_df).round() as isize;
        for b_i in (center_bin - 3).max(0)..=(center_bin + 3).min((SYN_BINS - 1) as isize) {
            let b = b_i as usize;
            let df_bins = (b as f64) - (h_freq / syn_df);
            let w = hann_512_mainlobe(df_bins) / 256.0;
            if w.abs() > 1e-6 {
                out_half[b] = out_half[b].c_sub(peak.scale(w));
            }
        }
    }

    // Shape residual: high-pass gently below 1.2 kHz (eliminates low-band F0 leakage),
    // smoothly opening to full recorded breath & vocal-tract air above 4 kHz (`sub_10012D90`).
    let bre_mul = 0.60 + 1.10 * timbre.bre_norm;
    out_half[0] = Complex::ZERO;
    out_half[SYN_BINS - 1] = Complex::ZERO;
    for (b, dst) in out_half.iter_mut().enumerate().take(SYN_BINS - 1).skip(1) {
        let freq = (b as f64) * syn_df;
        if freq < 650.0 {
            *dst = Complex::ZERO;
            continue;
        }
        let hp = ((freq - 650.0) / 950.0).clamp(0.0, 1.0);
        let hp_smooth = hp * hp * (3.0 - 2.0 * hp);
        // Natural voiced-to-breathiness crossover: stronger residual presence above 3.5 kHz.
        let hf_open = 0.45 + 0.85 * ((freq - 2500.0) / 3500.0).clamp(0.0, 1.0);
        let t_gain = 10.0_f64.powf((timbre_db_offset(freq, timbre) * 0.5) / 20.0);
        *dst = dst.scale(VOICED_RESIDUAL_BASE_GAIN * bre_mul * hp_smooth * hf_open * t_gain);
    }
}

/// Evaluate target harmonic amplitudes in dB (relative to 0 dBFS) for `k = 1..=n_harm`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn eval_frame_harmonics_db(
    frame: &SmsFrame,
    harmonics: &[(f32, f32, f32)],
    src_f0_fallback: f32,
    target_f0_hz: f64,
    unit_norm: f64,
    timbre: &TimbreParams,
    out_db: &mut [f64; MAX_HARMONICS],
) -> usize {
    if harmonics.is_empty() {
        return 0;
    }
    let src_f0 = frame
        .f0_hz
        .filter(|&f| f > 50.0 && f < 2000.0)
        .unwrap_or(src_f0_fallback) as f64;
    let energy_db = 10.0 * (target_f0_hz / src_f0.max(50.0)).clamp(0.4, 2.5).log10();
    let base_gain_db = 20.0 * (HARMONIC_GAIN * unit_norm).max(1e-4).log10() + energy_db;
    let gen_warp = 2.0_f64.powf((timbre.gender - 64.0) * 0.005);
    let epr_weight = if frame.epr_source.is_some() && src_f0 > 400.0 {
        0.25
    } else {
        0.0
    };

    let mut count = 0usize;
    for (k, dst) in out_db.iter_mut().enumerate().take(MAX_HARMONICS) {
        let freq = ((k + 1) as f64) * target_f0_hz;
        if freq >= MAX_SYNTH_FREQ_HZ {
            break;
        }
        let lookup_hz = freq * gen_warp;
        let harm_db = eval_envelope_db(harmonics, lookup_hz);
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
        *dst = match base_db {
            Some(bdb) => (bdb + timbre_db_offset(freq, timbre) + base_gain_db).max(-110.0),
            None => -120.0,
        };
        count = k + 1;
    }
    count
}

pub(crate) fn first_voiced_frame(frames: &[SmsFrame]) -> usize {
    frames
        .iter()
        .position(|f| !f.active_harmonics().is_empty())
        .unwrap_or(0)
}

pub(crate) fn unit_voiced_energy(frames: &[SmsFrame]) -> f64 {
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
pub(crate) fn ping_pong_frame(step: usize, total: usize) -> usize {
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
    // Vocal effort spectral loudness tilt from DYN (`sub_1001A7A0`).
    let dyn_delta = timbre.dyn_norm - (64.0 / 127.0);
    if freq_hz > 600.0 {
        let oct = (freq_hz / 600.0).log2().min(3.5);
        db += dyn_delta * 2.5 * oct;
    }
    // BRI: spectral tilt above 1 kHz.
    if freq_hz > 1000.0 {
        let oct = (freq_hz / 1000.0).log2().min(3.5);
        db += ((timbre.bri - 64.0) / 64.0) * 2.5 * oct;
    }
    // CLE: presence boost around 2.5..6 kHz.
    if (1800.0..=7500.0).contains(&freq_hz) && timbre.cle > 0.5 {
        let bell = 1.0 - ((freq_hz - 4000.0).abs() / 3500.0).min(1.0);
        db += (timbre.cle / 127.0) * 6.0 * bell;
    }
    // OPE (CC): darkens upper formants when explicitly pulled below 127.
    if freq_hz > 1500.0 && timbre.ope < 126.5 {
        let closed = (127.0 - timbre.ope) / 127.0;
        let oct = (freq_hz / 1500.0).log2().min(3.0);
        db -= closed * 2.5 * oct;
    }
    // Per-note mouth opening nuance.
    if freq_hz > 2000.0 && timbre.note_opening < 126.5 {
        let closed = (127.0 - timbre.note_opening) / 127.0;
        let oct = (freq_hz / 2000.0).log2().min(2.5);
        db -= closed * 0.65 * oct;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_pong_stays_within_bounds() {
        for step in 0..100 {
            let idx = ping_pong_frame(step, 28);
            assert!(idx < 28);
        }
    }

    #[test]
    fn envelope_interpolates_linearly_in_db() {
        let harms = vec![(200.0, -10.0, 0.0), (400.0, -20.0, 0.0)];
        let mid = eval_envelope_db(&harms, 300.0).unwrap();
        assert!((mid - (-15.0)).abs() < 1e-6);
    }
}

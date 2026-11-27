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
use v3_dbm::{ExpressionCatalog, SmsFrame};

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
    /// Primary (or lower-pitch bracketing) stationary unit.
    sustain_unit: Option<LoadedUnit>,
    /// Optional upper-pitch bracketing stationary unit for log-frequency timbre morphing.
    sustain_unit_hi: Option<LoadedUnit>,
    /// Log-frequency morph weight `[0.0, 1.0]` between `sustain_unit` and `sustain_unit_hi`.
    sustain_morph_alpha: f64,
    /// Gentle linear normalization equalizing attack tail -> sustain entry (`[0.85, 1.18]`).
    sustain_norm: f64,
    /// Optional vowel-to-next-consonant closing articulation unit (`ARTp(vowel -> next_c)`).
    closing_unit: Option<LoadedUnit>,
    /// Number of trailing frames before `next_onset` devoted to `V -> C` closure.
    closing_frames: usize,
    /// True when the immediately following note begins with a plosive/affricate requiring oral closure.
    followed_by_plosive: bool,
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
        let mut por_pts: Vec<(f64, i32)> = Vec::new();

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
                    ControlKind::Por => por_pts.push((*time_ms, *value)),
                },
                DaisyEvent::SingerChange { .. } => {}
            }
        }

        if raw_notes.is_empty() {
            return Vec::new();
        }

        // Pre-parse phoneme tokens `(onset_c, vowel, coda_c)` for lookahead closure planning.
        // Handles single vowels (`a`), CV (`k a`), CCV/glide clusters (`k' j a` -> `k'`, `a`),
        // and CVC/nasal codas (`k a N\` -> `k`, `a`, `N\`).
        let mut parsed_ph: Vec<(Option<String>, String, Option<String>)> =
            Vec::with_capacity(raw_notes.len());
        let mut prev_v_scan = String::from("Sil");
        for (_, _, _, _, ph_str, _) in &raw_notes {
            let tokens: Vec<&str> = ph_str.split_whitespace().collect();
            let (oc, vw, coda): (Option<String>, String, Option<String>) = match tokens.as_slice() {
                [] => (None, "a".to_string(), None),
                ["-"] => (
                    None,
                    if prev_v_scan == "Sil" {
                        "a".to_string()
                    } else {
                        prev_v_scan.clone()
                    },
                    None,
                ),
                [single] => (None, (*single).to_string(), None),
                [c, v] => (Some((*c).to_string()), (*v).to_string(), None),
                many => {
                    // Find first vowel-like nucleus; tokens before it supply onset consonant,
                    // trailing token (if distinct, e.g. coda `N\`) supplies closing coda.
                    let v_idx = many
                        .iter()
                        .position(|t| is_japanese_vowel(t))
                        .unwrap_or(many.len() - 1);
                    let oc = if v_idx > 0 {
                        Some(many[v_idx - 1].to_string())
                    } else {
                        None
                    };
                    let vw = many[v_idx].to_string();
                    let coda = many.get(v_idx + 1).map(|s| (*s).to_string());
                    (oc, vw, coda)
                }
            };
            prev_v_scan = vw.clone();
            parsed_ph.push((oc, vw, coda));
        }

        // Plan phonetic units with consonant pre-onset, dual pitch-layer morphing, and V->C closure.
        let mut planned: Vec<PlannedNote> = Vec::with_capacity(raw_notes.len());
        let mut prev_vowel = String::from("Sil");
        let mut prev_end_frame: usize = 0;

        for (idx, (time_ms, dur_ms, midi_num, vel, _, style)) in raw_notes.iter().enumerate() {
            let start_frame = (*time_ms / hop_ms).round().max(0.0) as usize;
            let dur_frames = (*dur_ms / hop_ms).round().max(3.0) as usize;
            let end_frame = start_frame + dur_frames;
            let base_f0 = 440.0 * 2.0_f64.powf((f64::from(*midi_num) - 69.0) / 12.0);
            let f0_f32 = base_f0 as f32;

            let onset_c = parsed_ph[idx].0.as_deref();
            let vowel = parsed_ph[idx].1.clone();

            let gap_frames = start_frame.saturating_sub(prev_end_frame);
            let legato_from_prev = idx > 0 && gap_frames <= 6;

            let attack_unit = if let Some(c) = onset_c {
                voice.select_articulation(c, &vowel, f0_f32)
            } else if legato_from_prev && prev_vowel != "Sil" && prev_vowel != vowel {
                voice.select_articulation(&prev_vowel, &vowel, f0_f32)
            } else {
                voice.select_articulation("Sil", &vowel, f0_f32)
            };

            let (sustain_unit, sustain_unit_hi, sustain_morph_alpha) =
                voice.select_stationary_pair(&vowel, f0_f32);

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

            // Compensate ~2-hop (11.6 ms) framing, interpolation, and V->C articulation centroid
            // latency so vocal note envelopes align tightly to VOCALOID3's exact beat grid.
            let aligned_start = start_frame.saturating_sub(2);
            let aligned_end = end_frame.saturating_sub(2).max(aligned_start + 2);
            let onset_frame = if idx > 0 {
                aligned_start
                    .saturating_sub(pre_onset)
                    .max(prev_end_frame.saturating_sub(6))
            } else {
                aligned_start.saturating_sub(pre_onset)
            };

            // Gentle boundary-only loudness match (tail 3 voiced frames of attack vs head 3 of sustain)
            // so sustained notes keep their true voicebank loudness instead of being attenuated by onset ramps.
            let sustain_norm = match (&attack_unit, &sustain_unit) {
                (Some(att), Some(sus)) => {
                    let att_e = unit_tail_voiced_energy(&att.frames, 3);
                    let sus_e = unit_head_voiced_energy(&sus.frames, 3);
                    if att_e > 1e-4 && sus_e > 1e-4 {
                        (att_e / sus_e).clamp(0.85, 1.18)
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
            let release_frames = if followed_by_rest { 2 } else { 0 };

            // Look ahead for explicit coda (`V -> coda`), Vowel -> Consonant (`V -> C`) closing
            // articulation & plosive oral closure, or authentic `V -> Sil` phrase-ending release.
            let coda_c = parsed_ph[idx].2.as_deref();
            let (closing_unit, closing_frames, followed_by_plosive) = if let Some(coda) = coda_c {
                let is_plosive = is_plosive_or_affricate(coda);
                let cu = voice.select_articulation(&vowel, coda, f0_f32);
                let cf = cu
                    .as_ref()
                    .map(|u| u.frames.len().min(8).min((dur_frames / 3).max(2)))
                    .unwrap_or(0);
                (cu, cf, is_plosive)
            } else if !followed_by_rest
                && let Some(next_c) = parsed_ph.get(idx + 1).and_then(|p| p.0.as_deref())
            {
                let is_plosive = is_plosive_or_affricate(next_c);
                let cu = voice.select_articulation(&vowel, next_c, f0_f32);
                let max_close = (dur_frames / 3).min(8);
                let desired = if is_plosive { 6 } else { 4 };
                let cf = desired.min(max_close);
                (cu, cf, is_plosive)
            } else if followed_by_rest {
                let cu = voice.select_articulation(&vowel, "Sil", f0_f32);
                let cf = cu
                    .as_ref()
                    .map(|u| u.frames.len().min(12).min((dur_frames / 2).max(2)))
                    .unwrap_or_else(|| 6usize.min((dur_frames / 2).max(2)));
                (cu, cf, false)
            } else {
                (None, 0, false)
            };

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
                sustain_unit_hi,
                sustain_morph_alpha,
                sustain_norm,
                closing_unit,
                closing_frames,
                followed_by_plosive,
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
            let mut is_looped_sustain = false;

            if in_main || in_release {
                // Continuous pitch: note F0 + PIT/PBS + per-note bend scoop + vibrato + POR portamento.
                let pit = eval_ctrl_curve(&pit_pts, t_ms, 0.0);
                let pbs = eval_step_ctrl(&pbs_pts, t_ms, 2).clamp(1, 24);
                let por = eval_ctrl_curve(&por_pts, t_ms, 64.0).clamp(0.0, 127.0);
                let bend_semitones = (pit / 8192.0) * f64::from(pbs);

                let note_len_frames = note.end_frame.saturating_sub(note.start_frame).max(1);
                let pos_in_note = frame_idx.saturating_sub(note.start_frame);

                // Per-note onset pitch bend scoop (`bendDep` / `bendLen`) & release `fallPort`.
                // Verified against `DSE3.dll` `sub_10048660`: when `bendDep > 0`, `bendLen` has a
                // minimum floor of `8` (giving natural vocal onset inflection even when XML bendLen=0);
                // setting `bendDep == 0` disables onset scoop completely.
                let mut gesture_semitones = 0.0_f64;
                if !in_release && note.style.bend_dep > 0 {
                    let dep = f64::from(note.style.bend_dep.min(100));
                    let eff_len = f64::from(note.style.bend_len.clamp(8, 100));
                    let max_len = ((note_len_frames as f64) * 0.75).max(2.0);
                    let min_len = 12.0_f64.min(max_len);
                    let len_frames = ((eff_len / 100.0) * (note_len_frames as f64))
                        .clamp(min_len, max_len);
                    if (pos_in_note as f64) < len_frames {
                        let u = (pos_in_note as f64) / len_frames;
                        let shape = 0.5 * (1.0 + (std::f64::consts::PI * u).cos());
                        let scoop_cents = if note.style.bend_len > 0 {
                            (dep * 2.4).min(250.0)
                        } else {
                            // Subtle natural onset inflection when XML `bendLen == 0` (`DSE3` floor=8).
                            (dep * 2.1).min(90.0)
                        };
                        gesture_semitones -= (scoop_cents / 100.0) * shape;
                    }
                }
                if !in_release && note.style.rise_port && !note.legato_from_prev && pos_in_note < 10 {
                    let u = (pos_in_note as f64) / 10.0;
                    gesture_semitones -= 0.40 * (1.0 - u) * (1.0 - u);
                }
                if in_release && note.style.fall_port {
                    let rpos = (frame_idx - note.end_frame) as f64;
                    let rlen = (note.release_frames.max(1)) as f64;
                    gesture_semitones -= 0.75 * ((rpos + 0.5) / rlen).clamp(0.0, 1.0);
                }

                // Symmetric lookahead legato portamento centered on the note boundary (`POR` timing):
                // Real VOCALOID3 begins gliding ~55-75 ms *before* a legato note transition and settles
                // ~30-45 ms *after*, eliminating ±150..280c pitch step errors at note joins.
                let por_norm = por / 127.0;
                let port_pre = (4.0 + 12.0 * por_norm).round(); // ~10 frames (58ms) at POR=64
                let port_post = (3.0 + 8.0 * por_norm).round(); // ~7 frames (40ms) at POR=64
                let mut port_log_f0 = note.base_f0_hz.ln();
                if !in_release
                    && note.legato_from_prev
                    && active_idx > 0
                    && (frame_idx as f64) < (note.start_frame as f64) + port_post
                {
                    let prev_f0 = planned[active_idx - 1].base_f0_hz;
                    let span = (port_pre + port_post).max(1.0);
                    let u = (((frame_idx as f64) - ((note.start_frame as f64) - port_pre)) / span)
                        .clamp(0.0, 1.0);
                    let s = 0.5 - 0.5 * (std::f64::consts::PI * u).cos();
                    port_log_f0 = prev_f0.ln() + (note.base_f0_hz.ln() - prev_f0.ln()) * s;
                } else if !in_release
                    && active_idx + 1 < planned.len()
                    && planned[active_idx + 1].legato_from_prev
                {
                    let next_note = &planned[active_idx + 1];
                    let boundary = next_note.start_frame as f64;
                    let pre_start = (boundary - port_pre).max(note.start_frame as f64 + 2.0);
                    if (frame_idx as f64) >= pre_start && (frame_idx as f64) < boundary {
                        let span = ((boundary - pre_start) + port_post).max(1.0);
                        let u = (((frame_idx as f64) - pre_start) / span).clamp(0.0, 1.0);
                        let s = 0.5 - 0.5 * (std::f64::consts::PI * u).cos();
                        port_log_f0 =
                            note.base_f0_hz.ln() + (next_note.base_f0_hz.ln() - note.base_f0_hz.ln()) * s;
                    }
                }
                let base_port_f0 = port_log_f0.exp();

                let vib_semitones = if note.style.vib_len > 0 && note.style.vib_type > 0 {
                    let frac_note = (pos_in_note as f64) / (note_len_frames as f64);
                    let vib_start =
                        1.0 - (f64::from(note.style.vib_len).clamp(0.0, 100.0) / 100.0);
                    if frac_note >= vib_start && !in_release {
                        let vib_progress = ((frac_note - vib_start) / (1.0 - vib_start).max(1e-3))
                            .clamp(0.0, 1.0);
                        let pos_nrm = (vib_progress * 65536.0) as u32;
                        let (sd, ed, sr_p, er_p) =
                            ExpressionCatalog::builtin_vibrato(note.style.vib_type);
                        let def_dep = ((f64::from(sd)
                            + (f64::from(ed) - f64::from(sd)) * vib_progress)
                            .round()
                            .clamp(0.0, 127.0)) as u8;
                        let def_rate = ((f64::from(sr_p)
                            + (f64::from(er_p) - f64::from(sr_p)) * vib_progress)
                            .round()
                            .clamp(0.0, 127.0)) as u8;
                        let dep_raw = eval_seq_attr(&note.style.vib_dep, pos_nrm, def_dep);
                        let rate_raw = eval_seq_attr(&note.style.vib_rate, pos_nrm, def_rate);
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

                let desired_f0 = base_port_f0
                    * 2.0_f64.powf((bend_semitones + gesture_semitones + vib_semitones) / 12.0);
                if frame_idx == note.onset_frame && !note.legato_from_prev {
                    smoothed_f0 = desired_f0;
                } else {
                    // Portamento is already smoothly shaped by `base_port_f0`; track tightly
                    // while smoothing any single-frame control discontinuities.
                    smoothed_f0 += (desired_f0 - smoothed_f0) * 0.72;
                }

                // Calibrated DSE3.dll DYN loudness curve (`sub_100190B0` + `sub_1001A7A0` combined):
                // Combines `log10(1 + 9*dyn)` with vocal-effort power-law headroom so DYN 45..110
                // reproduces VOCALOID3's verified ~9 dB dynamic expression span (1.0 at DYN=64).
                let dyn_val = eval_ctrl_curve(&dyn_pts, t_ms, 64.0).clamp(0.0, 127.0);
                let dyn_norm = dyn_val / 127.0;
                let dyn_log = (1.0 + 9.0 * dyn_norm).log10() / 5.5_f64.log10();
                let dyn_effort = (dyn_val.max(4.0) / 64.0).powf(0.65);
                let dyn_gain = (dyn_log * dyn_effort).clamp(0.01, 2.2);
                let vel_gain = (0.75 + (f64::from(note.velocity) / 127.0) * 0.45).clamp(0.5, 1.3);

                let bre_val = eval_ctrl_curve(&bre_pts, t_ms, 0.0).clamp(0.0, 127.0);
                let timbre = TimbreParams {
                    gender: eval_ctrl_curve(&gen_pts, t_ms, 64.0).clamp(0.0, 127.0),
                    bri: eval_ctrl_curve(&bri_pts, t_ms, 64.0).clamp(0.0, 127.0),
                    cle: eval_ctrl_curve(&cle_pts, t_ms, 0.0).clamp(0.0, 127.0),
                    ope: eval_ctrl_curve(&ope_pts, t_ms, 127.0).clamp(0.0, 127.0),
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
                    // Authentic vocal phrasing contour matching VOCALOID3's accent/decay shape:
                    // 1) Fast 2-hop onset anti-click ramp
                    let click_ramp = if rel_frame < 2 {
                        0.72 + 0.28 * ((rel_frame as f64 + 1.0) / 2.0)
                    } else {
                        1.0
                    };
                    // 2) Attack accent punch over the first ~130 ms (~22 hops), scaled by `accent` (0..100)
                    let acc_norm = f64::from(note.style.accent.min(100)) / 100.0;
                    let acc_span = 22.0_f64.min((total_note_span as f64) * 0.55).max(4.0);
                    let acc_u = ((rel_frame as f64) / acc_span).clamp(0.0, 1.0);
                    let acc_shape = 0.5 * (1.0 + (std::f64::consts::PI * acc_u).cos());
                    let acc_mul = 1.0 + (0.06 + 0.24 * acc_norm) * acc_shape;
                    // 3) Smooth late-note tail decay over the back 50% of the note, scaled by `decay` (0..100)
                    let dec_norm = f64::from(note.style.decay.min(100)) / 100.0;
                    let tail_u = ((note_progress - 0.45) / 0.55).clamp(0.0, 1.0);
                    let dec_mul = 1.0 - (0.16 + 0.36 * dec_norm) * (tail_u * tail_u);
                    // 4) Natural phrase-end taper before a rest so offset loudness tracks VOCALOID3 V->Sil
                    let rest_taper = if note.release_frames > 0 && note.closing_frames > 0 {
                        let rem = note.end_frame.saturating_sub(frame_idx);
                        if rem < note.closing_frames {
                            let u = (rem as f64) / (note.closing_frames as f64);
                            0.22 + 0.78 * u.sqrt()
                        } else {
                            1.0
                        }
                    } else {
                        1.0
                    };
                    click_ramp * acc_mul * dec_mul * rest_taper
                };

                let total_gain = dyn_gain * vel_gain * phrasing_env;
                // Glottal adduction: louder vocal effort (`DYN > 64`) increases harmonic energy faster
                // than stochastic breathiness, while softer singing (`DYN < 64`) stays relatively airy.
                let voiced_res_gain = dyn_gain.powf(0.42) * vel_gain * phrasing_env;
                res_out_gain = total_gain;

                // Select active SMS frame(s) and extract authentic SND residual / unvoiced FFT.
                let mut target_db = [-120.0_f64; MAX_HARMONICS];
                let mut n_harm = 0usize;
                let mut unit_tag = active_idx * 3;
                let mut residual_src: Option<(&LoadedUnit, usize, &SmsFrame, bool)> = None;

                // Determine whether we have entered the trailing Vowel -> Consonant (`V -> C`) closure window.
                let next_onset = planned
                    .get(active_idx + 1)
                    .map(|n| n.onset_frame)
                    .unwrap_or(note.end_frame);
                let active_end = note.end_frame.min(next_onset);
                let in_closing = !in_release
                    && note.closing_frames > 0
                    && rel_frame >= note.attack_out_frames
                    && frame_idx + note.closing_frames >= active_end
                    && frame_idx < active_end;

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
                            let nb = eval_morphed_sustain_db(
                                sus,
                                note.sustain_unit_hi.as_ref(),
                                note.sustain_morph_alpha,
                                sf,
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
                } else if in_closing && let Some(cu) = &note.closing_unit {
                    // Authentic `V -> C` closing articulation (`ARTp(vowel -> next_c)`).
                    unit_tag = active_idx * 3 + 2;
                    let close_start = active_end.saturating_sub(note.closing_frames);
                    let c_rel = frame_idx.saturating_sub(close_start);
                    let frac = (c_rel as f64) / (note.closing_frames.max(1) as f64);
                    let cf = ((frac * (cu.frames.len() as f64)).floor() as usize)
                        .min(cu.frames.len() - 1);
                    let frame = &cu.frames[cf];
                    let active_h = frame.active_harmonics();
                    if active_h.is_empty() {
                        residual_src = Some((cu, cf, frame, false));
                        smooth_delta_db.fill(0.0);
                    } else {
                        is_voiced_frame = true;
                        residual_src = Some((cu, cf, frame, true));
                        n_harm = eval_frame_harmonics_db(
                            frame,
                            &active_h,
                            cu.mean_f0_hz,
                            smoothed_f0,
                            1.0,
                            &timbre,
                            &mut target_db,
                        );
                        // Ensure crisp oral-closure attenuation into plosive stop gap.
                        if note.followed_by_plosive && frac > 0.45 {
                            let damp_t = ((frac - 0.45) / 0.55).clamp(0.0, 1.0);
                            let damp_db = -18.0 * damp_t * damp_t;
                            for d in target_db.iter_mut().take(n_harm) {
                                *d += damp_db;
                            }
                            res_out_gain *= (1.0 - 0.75 * damp_t).max(0.15);
                        }
                    }
                } else if let Some(sus) = &note.sustain_unit {
                    is_voiced_frame = true;
                    unit_tag = active_idx * 3 + 1;
                    let sus_rel = rel_frame.saturating_sub(note.attack_out_frames);
                    is_looped_sustain = sus_rel >= (sus.frames.len() * 6 / 7).max(4);
                    let sf = ping_pong_frame(sus_rel, sus.frames.len());
                    let frame = &sus.frames[sf];
                    residual_src = Some((sus, sf, frame, true));
                    n_harm = eval_morphed_sustain_db(
                        sus,
                        note.sustain_unit_hi.as_ref(),
                        note.sustain_morph_alpha,
                        sf,
                        smoothed_f0,
                        note.sustain_norm,
                        &timbre,
                        &mut target_db,
                    );
                    // Fallback oral-closure dip when `V -> C` ARTp is absent before a plosive.
                    if in_closing && note.followed_by_plosive {
                        let close_start = active_end.saturating_sub(note.closing_frames);
                        let frac = ((frame_idx.saturating_sub(close_start)) as f64)
                            / (note.closing_frames.max(1) as f64);
                        let damp_db = -22.0 * frac * frac;
                        for d in target_db.iter_mut().take(n_harm) {
                            *d += damp_db;
                        }
                        res_out_gain *= (1.0 - 0.85 * frac).max(0.1);
                    }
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
                        let base_freq = ((k + 1) as f64) * smoothed_f0;
                        // DSE3.dll `sub_10012D90`-style upper-harmonic phase dispersion (`k >= 4`,
                        // `freq > 1.4 kHz`): scales smoothly with frequency & harmonic order so
                        // upper partials match DSE3's natural stochastic harmonic bandwidth.
                        let freq = if base_freq > 1400.0 && k >= 3 {
                            let f_disp = ((base_freq - 1400.0) / 2400.0).clamp(0.0, 1.0);
                            let k_disp = (((k as f64) - 2.0) / 6.0).clamp(0.35, 1.0);
                            let h = (frame_idx as u32)
                                .wrapping_mul(2_654_435_761)
                                ^ ((k as u32) + 1).wrapping_mul(2_246_822_519);
                            let u = (f64::from(h & 0xFFFF) / 32768.0) - 1.0;
                            let max_df_hz = 0.36 / (2.0 * (HOP_SAMPLES as f64 / sr));
                            (base_freq + u * f_disp * k_disp * max_df_hz)
                                .clamp(80.0, MAX_SYNTH_FREQ_HZ)
                        } else {
                            base_freq
                        };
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
                        res_out_gain = voiced_res_gain;
                        extract_voiced_residual_spectrum(
                            &anal_fft,
                            &frame.active_harmonics(),
                            &timbre,
                            sr,
                            &mut res_half,
                        );
                        if is_looped_sustain {
                            decorrelate_looped_residual_phase(&mut res_half, frame_idx, sr);
                        }
                    }
                }
            } else {
                smooth_delta_db.fill(0.0);
            }
            prev_voiced = is_voiced_frame;

            // 512-pt IFFT COLA for residual / unvoiced stream.
            synthesize_frame_512(&res_half, &mut res_work, &mut res_time);

            // Fast phasor-oscillator harmonic synthesis (zero sin() calls inside sample loop)
            // mixed with phase-coherent 512-pt residual OLA.
            let mut hop_buf = [0.0_f64; HOP_SAMPLES];
            for (s_idx, dst) in hop_buf.iter_mut().enumerate() {
                *dst = res_ola[s_idx] + res_time[s_idx] * res_out_gain;
                res_ola[s_idx] =
                    res_ola[HOP_SAMPLES + s_idx] + res_time[HOP_SAMPLES + s_idx] * res_out_gain;
                res_ola[HOP_SAMPLES + s_idx] = 0.0;
            }
            accumulate_harmonics_phasor(
                &mut hop_buf,
                &mut phases,
                &prev_freqs,
                &target_freqs,
                &prev_amps,
                &target_amps,
                sr,
            );

            let out_base = frame_idx * HOP_SAMPLES;
            for (s_idx, &sum) in hop_buf.iter().enumerate() {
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

    // Subtract each recorded harmonic's exact 512-sample Hann mainlobe from `out_half`,
    // refining each harmonic frequency against the local ±1-bin magnitude peak in `anal_fft`
    // for >25 dB cleaner cancellation of upper partials in the 2.5–5 kHz formant region.
    for &(h_freq_f32, _, _) in src_harmonics {
        let h_freq = f64::from(h_freq_f32);
        if !(30.0..MAX_SYNTH_FREQ_HZ).contains(&h_freq) {
            continue;
        }
        let approx_ab = (h_freq * anal_bins_per_hz).round() as isize;
        let mut best_ab = approx_ab.clamp(1, (ANAL_MAX_BIN - 1) as isize) as usize;
        let mut best_mag = anal_fft[best_ab].norm_sq();
        for cand_i in (approx_ab - 1).max(1)..=(approx_ab + 1).min((ANAL_MAX_BIN - 1) as isize) {
            let cu = cand_i as usize;
            let m2 = anal_fft[cu].norm_sq();
            if m2 > best_mag {
                best_mag = m2;
                best_ab = cu;
            }
        }
        // Parabolic log-magnitude peak refinement around `best_ab`.
        let y0 = (anal_fft[best_ab - 1].norm() + 1e-12).ln();
        let y1 = (anal_fft[best_ab].norm() + 1e-12).ln();
        let y2 = (anal_fft[best_ab + 1].norm() + 1e-12).ln();
        let denom = y0 - 2.0 * y1 + y2;
        let delta = if denom.abs() > 1e-9 {
            (0.5 * (y0 - y2) / denom).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let exact_ab = (best_ab as f64) + delta;
        let exact_hz = exact_ab / anal_bins_per_hz;
        let peak = interp_complex_spectrum(anal_fft, exact_ab, ANAL_MAX_BIN);
        let center_bin = (exact_hz / syn_df).round() as isize;
        for b_i in (center_bin - 3).max(0)..=(center_bin + 3).min((SYN_BINS - 1) as isize) {
            let b = b_i as usize;
            let df_bins = (b as f64) - (exact_hz / syn_df);
            let w = hann_512_mainlobe(df_bins) / 256.0;
            if w.abs() > 1e-6 {
                out_half[b] = out_half[b].c_sub(peak.scale(w));
            }
        }
    }

    // Apply GEN vocal-tract frequency warping to the extracted residual envelope so breath
    // formants track harmonic formants coherently under extreme GEN shifts (no-op at GEN=64).
    let gen_warp = 2.0_f64.powf((timbre.gender - 64.0) * 0.005);
    if (gen_warp - 1.0).abs() > 1e-4 {
        let mut raw_res = [Complex::ZERO; SYN_BINS];
        raw_res.copy_from_slice(out_half);
        for (b, dst) in out_half.iter_mut().enumerate().take(SYN_BINS - 1).skip(1) {
            let src_b = (b as f64) * gen_warp;
            if src_b >= 1.0 && src_b < ((SYN_BINS - 1) as f64) {
                let i0 = src_b.floor() as usize;
                let i1 = (i0 + 1).min(SYN_BINS - 1);
                let frac = src_b - (i0 as f64);
                let mag0 = raw_res[i0].norm();
                let mag1 = raw_res[i1].norm();
                let warped_mag = mag0 + (mag1 - mag0) * frac;
                let orig_mag = raw_res[b].norm();
                if orig_mag > 1e-12 {
                    *dst = raw_res[b].scale(warped_mag / orig_mag);
                } else {
                    *dst = interp_complex_spectrum(&raw_res, src_b, SYN_BINS - 1);
                }
            } else {
                *dst = Complex::ZERO;
            }
        }
    }

    // Shape residual: keep a subtle low-band chest/glottal breath floor (`0.08` in 100..650 Hz,
    // avoiding recorded-F0 bleed while eliminating empty sub-F0 valleys), rise smoothly into
    // natural vocal-tract aspiration across 1..3.5 kHz (`0.58`), and open air above 4 kHz (`1.45`).
    let bre_mul = 0.68 + 2.55 * timbre.bre_norm;
    out_half[0] = Complex::ZERO;
    out_half[SYN_BINS - 1] = Complex::ZERO;
    for (b, dst) in out_half.iter_mut().enumerate().take(SYN_BINS - 1).skip(1) {
        let freq = (b as f64) * syn_df;
        if freq < 80.0 {
            *dst = Complex::ZERO;
            continue;
        }
        let sub_hp = ((freq - 80.0) / 120.0).clamp(0.0, 1.0);
        let sub_smooth = sub_hp * sub_hp * (3.0 - 2.0 * sub_hp);
        let mid_rise = ((freq - 650.0) / 1050.0).clamp(0.0, 1.0);
        let mid_smooth = mid_rise * mid_rise * (3.0 - 2.0 * mid_rise);
        let hf_rise = ((freq - 3500.0) / 3400.0).clamp(0.0, 1.0);
        let band_gain = 0.08 + 0.50 * mid_smooth + 0.88 * hf_rise;
        let t_gain = 10.0_f64.powf((timbre_db_offset(freq, timbre) * 0.45) / 20.0);
        *dst = dst.scale(VOICED_RESIDUAL_BASE_GAIN * bre_mul * sub_smooth * band_gain * t_gain);
    }
}

/// Decorrelate upper-band (`> 2.5 kHz`) residual phases on looped sustain frames to eliminate
/// periodic comb/flanging artifacts during `ping_pong_frame` reversals.
pub(crate) fn decorrelate_looped_residual_phase(
    spec: &mut [Complex; SYN_BINS],
    frame_idx: usize,
    sr: f64,
) {
    let df = sr / (SYN_FFT_SIZE as f64);
    for (b, bin) in spec.iter_mut().enumerate().take(SYN_BINS - 1).skip(1) {
        let freq = (b as f64) * df;
        if freq < 2500.0 {
            continue;
        }
        let blend = ((freq - 2500.0) / 2500.0).clamp(0.0, 1.0);
        // Deterministic integer hash -> uniform angle in [-pi, pi], scaled by `blend`.
        let h = (frame_idx as u32)
            .wrapping_mul(2_654_435_761)
            ^ (b as u32).wrapping_mul(2_246_822_519);
        let u = (f64::from(h & 0xFFFF) / 65536.0) - 0.5;
        let angle = u * TAU * 0.65 * blend;
        let (s, c) = angle.sin_cos();
        *bin = bin.c_mul(Complex::new(c, s));
    }
}

/// Accumulate continuous-phase harmonic sinusoids over one `HOP_SAMPLES` frame using exact
/// complex phasor / quadratic-chirp recurrence (zero per-sample `sin()` calls, ~6x faster).
pub(crate) fn accumulate_harmonics_phasor(
    hop_buf: &mut [f64; HOP_SAMPLES],
    phases: &mut [f64; MAX_HARMONICS],
    prev_freqs: &[f64; MAX_HARMONICS],
    target_freqs: &[f64; MAX_HARMONICS],
    prev_amps: &[f64; MAX_HARMONICS],
    target_amps: &[f64; MAX_HARMONICS],
    sr: f64,
) {
    let inv_hop = 1.0 / (HOP_SAMPLES as f64);
    let tau_over_sr = TAU / sr;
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

        let (mut im, mut re) = phases[k].sin_cos();
        let mut amp = a0;
        let da = (a1 - a0) * inv_hop;
        let w0 = f0 * tau_over_sr;

        if (f1 - f0).abs() < 1e-4 {
            let (ds, dc) = w0.sin_cos();
            for dst in hop_buf.iter_mut() {
                let nre = re * dc - im * ds;
                let nim = re * ds + im * dc;
                re = nre;
                im = nim;
                *dst += amp * im;
                amp += da;
            }
        } else {
            let dw = (f1 - f0) * inv_hop * tau_over_sr;
            let (mut r_im, mut r_re) = w0.sin_cos();
            let (dds, ddc) = dw.sin_cos();
            for dst in hop_buf.iter_mut() {
                let nre = re * r_re - im * r_im;
                let nim = re * r_im + im * r_re;
                re = nre;
                im = nim;
                *dst += amp * im;
                amp += da;
                let nr_re = r_re * ddc - r_im * dds;
                let nr_im = r_re * dds + r_im * ddc;
                r_re = nr_re;
                r_im = nr_im;
            }
        }
        phases[k] = im.atan2(re).rem_euclid(TAU);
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
            Some(bdb) => {
                // Compensate `DSE3.dll` `sub_10012D90` harmonic-order (`k >= 5`) incoherent OLA
                // attenuation: DSE3 applies progressive phase dispersion starting at harmonic index 5,
                // so denser low-F0 voices (`k = 8..18` in 2-5 kHz) lose ~6.4 dB coherent peak energy
                // while high-F0 notes (`k = 4..8`) lose ~1.6 dB; fundamental warmth stays full < 500 Hz.
                let low_warmth_db = if freq < 500.0 {
                    let u = ((500.0 - freq) / 320.0).clamp(0.0, 1.0);
                    1.6 * u
                } else {
                    0.0
                };
                let order_factor = (((k as f64) - 2.0) / 9.0).clamp(0.0, 1.0);
                let ola_depth = -1.6 - 5.0 * order_factor; // -1.6 dB (low k) -> -6.6 dB (k >= 11)
                let ola_comp_db = if (800.0..=6800.0).contains(&freq) {
                    let x = (freq.ln() - 3150.0_f64.ln()) / 0.54;
                    ola_depth * (-0.5 * x * x).exp()
                } else {
                    0.0
                };
                (bdb + timbre_db_offset(freq, timbre) + low_warmth_db + ola_comp_db + base_gain_db)
                    .max(-110.0)
            }
            None => -120.0,
        };
        count = k + 1;
    }
    count
}

/// Evaluate dual pitch-layer log-frequency morphed harmonic amplitudes in dB.
#[allow(clippy::too_many_arguments)]
pub(crate) fn eval_morphed_sustain_db(
    lo_unit: &LoadedUnit,
    hi_unit: Option<&LoadedUnit>,
    alpha: f64,
    frame_step: usize,
    target_f0_hz: f64,
    unit_norm: f64,
    timbre: &TimbreParams,
    out_db: &mut [f64; MAX_HARMONICS],
) -> usize {
    let f_lo = &lo_unit.frames[frame_step.min(lo_unit.frames.len() - 1)];
    let h_lo = f_lo.active_harmonics();
    let n_lo = eval_frame_harmonics_db(
        f_lo,
        &h_lo,
        lo_unit.mean_f0_hz,
        target_f0_hz,
        unit_norm,
        timbre,
        out_db,
    );
    let Some(hi) = hi_unit else {
        return n_lo;
    };
    if alpha <= 0.01 || hi.frames.is_empty() {
        return n_lo;
    }
    let hi_idx = ping_pong_frame(frame_step, hi.frames.len());
    let f_hi = &hi.frames[hi_idx];
    let h_hi = f_hi.active_harmonics();
    if h_hi.is_empty() {
        return n_lo;
    }
    let mut db_hi = [-120.0_f64; MAX_HARMONICS];
    let n_hi = eval_frame_harmonics_db(
        f_hi,
        &h_hi,
        hi.mean_f0_hz,
        target_f0_hz,
        unit_norm,
        timbre,
        &mut db_hi,
    );
    let n = n_lo.max(n_hi);
    for k in 0..n {
        if out_db[k] > -105.0 && db_hi[k] > -105.0 {
            out_db[k] = out_db[k] * (1.0 - alpha) + db_hi[k] * alpha;
        } else if db_hi[k] > -105.0 {
            out_db[k] = db_hi[k];
        }
    }
    n
}

pub(crate) fn is_japanese_vowel(phoneme: &str) -> bool {
    matches!(phoneme, "a" | "i" | "M" | "e" | "o" | "N\\" | "n" | "m")
}

pub(crate) fn is_plosive_or_affricate(phoneme: &str) -> bool {
    matches!(
        phoneme,
        "p" | "p'" | "t" | "t'" | "k" | "k'" | "b" | "b'" | "d" | "d'" | "g" | "g'" | "ts" | "tS"
            | "dz" | "dZ"
    )
}

pub(crate) fn unit_tail_voiced_energy(frames: &[SmsFrame], max_frames: usize) -> f64 {
    let mut sum = 0.0_f64;
    let mut count = 0usize;
    for frm in frames.iter().rev() {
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
        if count >= max_frames {
            break;
        }
    }
    if count == 0 {
        0.0
    } else {
        sum / (count as f64)
    }
}

pub(crate) fn unit_head_voiced_energy(frames: &[SmsFrame], max_frames: usize) -> f64 {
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
        if count >= max_frames {
            break;
        }
    }
    if count == 0 {
        0.0
    } else {
        sum / (count as f64)
    }
}

pub(crate) fn first_voiced_frame(frames: &[SmsFrame]) -> usize {
    frames
        .iter()
        .position(|f| !f.active_harmonics().is_empty())
        .unwrap_or(0)
}

#[allow(dead_code)]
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

/// Evaluate a VOCALOID3 controller curve at `t_ms`:
/// - Holds constant between sparse breakpoints (`gap > 60 ms`), matching MIDI/VSQX step-and-hold.
/// - Linearly interpolates smoothly across dense hand-drawn automation curves (`gap <= 60 ms`).
fn eval_ctrl_curve(pts: &[(f64, i32)], t_ms: f64, default_val: f64) -> f64 {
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
    let span = t1 - t0;
    if span > 60.0 || span <= 1e-6 {
        return f64::from(v0);
    }
    let frac = ((t_ms - t0) / span).clamp(0.0, 1.0);
    f64::from(v0) + (f64::from(v1) - f64::from(v0)) * frac
}

pub(crate) fn eval_seq_attr(pts: &[(u32, u8)], pos_nrm: u32, default_val: u8) -> u8 {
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

/// Evaluate the formant spectral envelope (in dB) at `query_hz` via Fritsch-Carlson
/// Monotone Cubic Hermite (PCHIP) interpolation over the sorted harmonic peaks of an `SmsFrame`.
///
/// Compared to VOCALOID3's piecewise-linear envelope (`sub_10012D90`), PCHIP preserves smooth
/// `C^1` formant peak curvature without spline ringing overshoot.
fn eval_envelope_db(harmonics: &[(f32, f32, f32)], query_hz: f64) -> Option<f64> {
    let n = harmonics.len();
    if n == 0 {
        return None;
    }
    let first = harmonics[0];
    let last = harmonics[n - 1];
    if query_hz <= f64::from(first.0) {
        // Keep sub-F0 spectral envelope flat rather than rolling off at +6 dB/oct,
        // preserving fundamental warmth when transposing below the recorded layer pitch.
        return Some(f64::from(first.1));
    }
    if query_hz >= f64::from(last.0) {
        return None;
    }
    let idx = harmonics.partition_point(|h| f64::from(h.0) < query_hz);
    let i0 = idx.saturating_sub(1);
    let i1 = idx.min(n - 1);
    if i0 == i1 {
        return Some(f64::from(harmonics[i0].1));
    }

    let x0 = f64::from(harmonics[i0].0);
    let y0 = f64::from(harmonics[i0].1);
    let x1 = f64::from(harmonics[i1].0);
    let y1 = f64::from(harmonics[i1].1);
    let h = (x1 - x0).max(1e-3);
    let d_mid = (y1 - y0) / h;

    // Fritsch-Carlson monotone harmonic-mean tangent at knot `i`.
    let tangent = |i: usize| -> f64 {
        if i == 0 {
            let h_r = (f64::from(harmonics[1].0) - f64::from(harmonics[0].0)).max(1e-3);
            (f64::from(harmonics[1].1) - f64::from(harmonics[0].1)) / h_r
        } else if i + 1 >= n {
            let h_l = (f64::from(harmonics[n - 1].0) - f64::from(harmonics[n - 2].0)).max(1e-3);
            (f64::from(harmonics[n - 1].1) - f64::from(harmonics[n - 2].1)) / h_l
        } else {
            let h_l = (f64::from(harmonics[i].0) - f64::from(harmonics[i - 1].0)).max(1e-3);
            let h_r = (f64::from(harmonics[i + 1].0) - f64::from(harmonics[i].0)).max(1e-3);
            let d_l = (f64::from(harmonics[i].1) - f64::from(harmonics[i - 1].1)) / h_l;
            let d_r = (f64::from(harmonics[i + 1].1) - f64::from(harmonics[i].1)) / h_r;
            if d_l * d_r <= 0.0 {
                0.0
            } else {
                let w1 = 2.0 * h_r + h_l;
                let w2 = h_r + 2.0 * h_l;
                (w1 + w2) / (w1 / d_l + w2 / d_r)
            }
        }
    };

    let m0 = if n >= 3 { tangent(i0) } else { d_mid };
    let m1 = if n >= 3 { tangent(i1) } else { d_mid };

    let t = ((query_hz - x0) / h).clamp(0.0, 1.0);
    let t2 = t * t;
    let t3 = t2 * t;
    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h10 = t3 - 2.0 * t2 + t;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h11 = t3 - t2;
    Some(h00 * y0 + h10 * h * m0 + h01 * y1 + h11 * h * m1)
}

fn timbre_db_offset(freq_hz: f64, timbre: &TimbreParams) -> f64 {
    let mut db = 0.0_f64;
    // Vocal effort upper-formant presence from DYN (`sub_1001A7A0`).
    let dyn_delta = timbre.dyn_norm - (64.0 / 127.0);
    if freq_hz > 800.0 {
        let oct = (freq_hz / 800.0).log2().min(3.0);
        db += dyn_delta * 0.95 * oct;
    }
    // BRI: spectral tilt above 1 kHz.
    if freq_hz > 1000.0 {
        let oct = (freq_hz / 1000.0).log2().min(3.5);
        db += ((timbre.bri - 64.0) / 64.0) * 2.5 * oct;
    }
    // CLE: high-shelf clarity boost matching `DSE3.dll` `sub_100122F0`
    // (lifts 2.5..12 kHz presence & air while gently trimming low-mid heaviness).
    if timbre.cle > 0.5 {
        let cle_n = timbre.cle / 127.0;
        let shelf = ((freq_hz - 2400.0) / 3000.0).clamp(0.0, 1.0);
        db += cle_n * (3.1 * shelf - 0.85);
    }
    // OPE (CC): darkens upper formants when explicitly pulled below 127.
    if freq_hz > 1500.0 && timbre.ope < 126.5 {
        let closed = (127.0 - timbre.ope) / 127.0;
        let oct = (freq_hz / 1500.0).log2().min(3.0);
        db -= closed * 2.5 * oct;
    }
    // Per-note mouth opening (`<attr id="opening">`, 0..127, 127 = fully open):
    // subtly softens upper-formant glare when the note's mouth aperture is partially closed.
    if freq_hz > 1600.0 && timbre.note_opening < 126.5 {
        let closed = (127.0 - timbre.note_opening) / 127.0;
        let oct = (freq_hz / 1600.0).log2().min(2.4);
        db -= closed * 0.85 * oct;
    }
    // High BRE gently softens upper harmonic crispness so breath residual emerges naturally.
    if freq_hz > 2500.0 && timbre.bre_norm > 0.01 {
        let oct = (freq_hz / 2500.0).log2().min(2.5);
        db -= timbre.bre_norm * 1.8 * oct;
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

    #[test]
    fn phasor_oscillator_matches_exact_sin_within_1e10() {
        let sr = 44_100.0;
        let mut phases_fast = [0.0_f64; MAX_HARMONICS];
        let mut phases_ref = [0.0_f64; MAX_HARMONICS];
        phases_fast[0] = 0.7;
        phases_fast[1] = 2.1;
        phases_ref[0] = 0.7;
        phases_ref[1] = 2.1;

        let mut prev_f = [0.0_f64; MAX_HARMONICS];
        let mut tgt_f = [0.0_f64; MAX_HARMONICS];
        let mut prev_a = [0.0_f64; MAX_HARMONICS];
        let mut tgt_a = [0.0_f64; MAX_HARMONICS];
        // Harmonic 0: constant freq; Harmonic 1: linear chirp
        prev_f[0] = 440.0;
        tgt_f[0] = 440.0;
        prev_a[0] = 0.4;
        tgt_a[0] = 0.35;
        prev_f[1] = 880.0;
        tgt_f[1] = 910.0;
        prev_a[1] = 0.2;
        tgt_a[1] = 0.28;

        let mut buf_fast = [0.0_f64; HOP_SAMPLES];
        accumulate_harmonics_phasor(
            &mut buf_fast,
            &mut phases_fast,
            &prev_f,
            &tgt_f,
            &prev_a,
            &tgt_a,
            sr,
        );

        let mut max_err = 0.0_f64;
        for (s_idx, &fast_val) in buf_fast.iter().enumerate() {
            let frac = (s_idx as f64) / (HOP_SAMPLES as f64);
            let mut sum = 0.0;
            for k in 0..2 {
                let freq = prev_f[k] + (tgt_f[k] - prev_f[k]) * frac;
                let amp = prev_a[k] + (tgt_a[k] - prev_a[k]) * frac;
                phases_ref[k] = (phases_ref[k] + TAU * freq / sr).rem_euclid(TAU);
                sum += amp * phases_ref[k].sin();
            }
            max_err = max_err.max((fast_val - sum).abs());
        }
        assert!(max_err < 1e-10, "phasor max_err={max_err}");
    }
}

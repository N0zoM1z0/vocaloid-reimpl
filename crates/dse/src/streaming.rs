//! Real-time 256-sample frame-stepping singing synthesizer for drop-in `DSE3.dll` (`v3-dse-ffi`)
//! and interactive GUI / DAW plugin hosts.
//!
//! Consumes live VOCALOID3 8-byte MIDI NRPN packets (`DseMidiPacket`), schedules notes and
//! continuous controllers, loads acoustic units on demand from a [`VoiceBank`], and renders
//! 256-sample mono 16-bit PCM hops using the same `v6.1` formant-preserving SMS + `SND ` residual
//! DSP core as offline [`crate::SmsSynthesizer`] (dual pitch-layer morphing, `0.85^n` inter-unit
//! spectral continuity smoothing, `ARTp -> STAp` crossfade, `vexp1` vibrato, `bendDep`/`bendLen`/
//! `risePort`/`fallPort` pitch gestures, accent/decay phrasing, glottal-adduction `DYN` scaling,
//! and upper-harmonic `sub_10012D90` phase dispersion).

use crate::fft::{
    Complex, analyze_snd_frame_1024, compute_min_phase_cepstrum, make_hann_512, synthesize_frame_512,
};
use crate::sms::{
    TimbreParams, accumulate_harmonics_phasor, decorrelate_looped_residual_phase,
    eval_frame_harmonics_db, eval_morphed_sustain_db, eval_seq_attr,
    extract_voiced_residual_spectrum, first_voiced_frame, is_japanese_vowel, ping_pong_frame,
    unit_head_voiced_energy, unit_tail_voiced_energy,
};
use crate::voice::{LoadedUnit, VoiceBank};
use std::collections::{HashMap, VecDeque};
use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use v3_core::{ControlKind, DEFAULT_SAMPLE_RATE, DSE_FRAME_SAMPLES, NoteStyle};
use v3_daisy::{DaisyEvent, DaisyNrpnDecoder, DseMidiPacket};
use v3_dbm::{ExpressionCatalog, SmsFrame};

const MAX_HARMONICS: usize = 128;
const MAX_SYNTH_FREQ_HZ: f64 = 18_500.0;
const HOP_SAMPLES: usize = DSE_FRAME_SAMPLES;
const SYN_FFT_SIZE: usize = 512;
const SYN_BINS: usize = SYN_FFT_SIZE / 2 + 1;
const ANAL_FFT_SIZE: usize = 1024;
const UNVOICED_SND_GAIN: f64 = 0.55;

struct ActiveNote {
    note_seq_id: usize,
    start_frame: usize,
    end_frame: usize,
    release_frames: usize,
    base_f0_hz: f64,
    velocity: u8,
    style: NoteStyle,
    attack_unit: Option<LoadedUnit>,
    attack_out_frames: usize,
    attack_src_end: f64,
    sustain_unit: Option<LoadedUnit>,
    sustain_unit_hi: Option<LoadedUnit>,
    sustain_morph_alpha: f64,
    sustain_norm: f64,
    closing_unit: Option<LoadedUnit>,
    closing_frames: usize,
    legato_from_prev: bool,
}

struct QueuedNote {
    start_frame: usize,
    dur_frames: usize,
    midi_note: u8,
    velocity: u8,
    phonemes: String,
    style: NoteStyle,
}

/// Streaming, pull-based VOCALOID3 singing synthesizer driven by live NRPN packets.
pub struct StreamingSmsEngine {
    sample_rate: u32,
    voice: Option<VoiceBank>,
    voice_search_roots: Vec<PathBuf>,
    comp_id_routes: HashMap<(u8, u8), String>,
    active_comp_id: Option<String>,
    decoder: DaisyNrpnDecoder,
    frame_idx: usize,
    note_seq_counter: usize,
    note_queue: VecDeque<QueuedNote>,
    ctrl_queue: Vec<(f64, ControlKind, i32)>,
    active: Option<ActiveNote>,
    prev_vowel: String,
    prev_end_frame: usize,

    // Live controller state.
    dyn_val: f64,
    pit_val: f64,
    pbs_val: i32,
    bri_val: f64,
    cle_val: f64,
    gen_val: f64,
    ope_val: f64,
    bre_val: f64,
    por_val: f64,

    // Persistent synthesis state.
    hann_512: [f64; 512],
    anal_fft: [Complex; ANAL_FFT_SIZE],
    res_half: [Complex; SYN_BINS],
    res_work: [Complex; SYN_FFT_SIZE],
    res_time: [f64; SYN_FFT_SIZE],
    res_ola: [f64; SYN_FFT_SIZE],
    phases: [f64; MAX_HARMONICS],
    prev_freqs: [f64; MAX_HARMONICS],
    prev_amps: [f64; MAX_HARMONICS],
    prev_voiced: bool,
    smoothed_f0: f64,
    vib_phase: f64,
    prev_unit_tag: usize,
    prev_harm_db: [f64; MAX_HARMONICS],
    smooth_delta_db: [f64; MAX_HARMONICS],
}

impl StreamingSmsEngine {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(8_000),
            voice: None,
            voice_search_roots: Vec::new(),
            comp_id_routes: HashMap::new(),
            active_comp_id: None,
            decoder: DaisyNrpnDecoder::new(),
            frame_idx: 0,
            note_seq_counter: 0,
            note_queue: VecDeque::new(),
            ctrl_queue: Vec::new(),
            active: None,
            prev_vowel: String::from("Sil"),
            prev_end_frame: 0,
            dyn_val: 64.0,
            pit_val: 0.0,
            pbs_val: 2,
            bri_val: 64.0,
            cle_val: 0.0,
            gen_val: 64.0,
            ope_val: 127.0,
            bre_val: 0.0,
            por_val: 64.0,
            hann_512: make_hann_512(),
            anal_fft: [Complex::ZERO; ANAL_FFT_SIZE],
            res_half: [Complex::ZERO; SYN_BINS],
            res_work: [Complex::ZERO; SYN_FFT_SIZE],
            res_time: [0.0; SYN_FFT_SIZE],
            res_ola: [0.0; SYN_FFT_SIZE],
            phases: [0.0; MAX_HARMONICS],
            prev_freqs: [0.0; MAX_HARMONICS],
            prev_amps: [0.0; MAX_HARMONICS],
            prev_voiced: false,
            smoothed_f0: 261.63,
            vib_phase: 0.0,
            prev_unit_tag: usize::MAX,
            prev_harm_db: [-120.0; MAX_HARMONICS],
            smooth_delta_db: [0.0; MAX_HARMONICS],
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate.max(8_000);
    }

    pub fn has_voice(&self) -> bool {
        self.voice.is_some()
    }

    pub fn set_voice(&mut self, voice: VoiceBank) {
        self.voice = Some(voice);
    }

    /// Register a `(bank_select, program_change) -> CompID` route from `DSESetVVoiceTable`.
    pub fn register_comp_id_route(&mut self, bs: u8, pc: u8, comp_id: String) {
        self.comp_id_routes.insert((bs, pc), comp_id);
    }

    /// Add a root directory to search for CompID voicebanks (e.g. `D:\Vocaloid\VoiceDB`).
    pub fn add_voice_search_root(&mut self, root: PathBuf) {
        if !self.voice_search_roots.contains(&root) {
            self.voice_search_roots.push(root);
        }
    }

    /// Try to load a specific voicebank CompID directory under registered search roots.
    pub fn try_load_voice_by_comp_id(&mut self, comp_id: &str) -> bool {
        if self.active_comp_id.as_deref() == Some(comp_id) && self.voice.is_some() {
            return true;
        }
        let roots = self.voice_search_roots.clone();
        for root in &roots {
            if let Some(dir) = find_voicebank_dir_by_comp_id(root, comp_id, 4)
                && let Ok(vb) = VoiceBank::open_dir(&dir)
            {
                self.voice = Some(vb);
                self.active_comp_id = Some(comp_id.to_string());
                return true;
            }
        }
        false
    }

    /// Try to load a voicebank from `path` (either a direct CompID directory or a VoiceDB root).
    pub fn try_load_voice_from_path(&mut self, path: &Path) -> bool {
        self.add_voice_search_root(path.to_path_buf());
        if let Some(parent) = path.parent() {
            self.add_voice_search_root(parent.to_path_buf());
        }
        if let Ok(vb) = VoiceBank::open_dir(path) {
            self.active_comp_id = vb.metadata.as_ref().map(|m| m.voice_id.clone());
            self.voice = Some(vb);
            return true;
        }
        if let Some(found) = find_first_voicebank_dir(path, 3)
            && let Ok(vb) = VoiceBank::open_dir(&found)
        {
            self.active_comp_id = vb.metadata.as_ref().map(|m| m.voice_id.clone());
            self.voice = Some(vb);
            return true;
        }
        false
    }

    /// Reset streaming playback state while keeping the cached voicebank loaded.
    pub fn reset(&mut self) {
        self.decoder.reset();
        self.frame_idx = 0;
        self.note_seq_counter = 0;
        self.note_queue.clear();
        self.ctrl_queue.clear();
        self.active = None;
        self.prev_vowel = String::from("Sil");
        self.prev_end_frame = 0;
        self.dyn_val = 64.0;
        self.pit_val = 0.0;
        self.pbs_val = 2;
        self.bri_val = 64.0;
        self.cle_val = 0.0;
        self.gen_val = 64.0;
        self.ope_val = 127.0;
        self.bre_val = 0.0;
        self.por_val = 64.0;
        self.res_ola.fill(0.0);
        self.phases.fill(0.0);
        self.prev_freqs.fill(0.0);
        self.prev_amps.fill(0.0);
        self.prev_voiced = false;
        self.smoothed_f0 = 261.63;
        self.vib_phase = 0.0;
        self.prev_unit_tag = usize::MAX;
        self.prev_harm_db.fill(-120.0);
        self.smooth_delta_db.fill(0.0);
    }

    /// Feed a batch of 8-byte VOCALOID3 NRPN packets arriving at the current step frame.
    pub fn feed_packets(&mut self, packets: &[DseMidiPacket]) {
        let hop_ms = (HOP_SAMPLES as f64) * 1000.0 / f64::from(self.sample_rate);
        let cur_ms = (self.frame_idx as f64) * hop_ms;
        let events = self.decoder.feed_packets(cur_ms, packets);
        for ev in events {
            self.push_event(ev);
        }
    }

    /// Push a decoded [`DaisyEvent`] directly into the streaming scheduler.
    pub fn push_event(&mut self, ev: DaisyEvent) {
        let hop_ms = (HOP_SAMPLES as f64) * 1000.0 / f64::from(self.sample_rate);
        match ev {
            DaisyEvent::NoteOn {
                time_ms,
                duration_ms,
                note,
                velocity,
                phonemes,
                style,
            } => {
                let start_frame = (time_ms / hop_ms).round().max(0.0) as usize;
                let dur_frames = (duration_ms / hop_ms).round().max(3.0) as usize;
                self.note_queue.push_back(QueuedNote {
                    start_frame,
                    dur_frames,
                    midi_note: note.0,
                    velocity,
                    phonemes,
                    style,
                });
            }
            DaisyEvent::ControlChange {
                time_ms,
                kind,
                value,
            } => {
                self.ctrl_queue.push((time_ms, kind, value));
            }
            DaisyEvent::SingerChange {
                bank_select,
                program_change,
                ..
            } => {
                if let Some(comp_id) = self
                    .comp_id_routes
                    .get(&(bank_select, program_change))
                    .cloned()
                {
                    let _ = self.try_load_voice_by_comp_id(&comp_id);
                }
            }
        }
    }

    /// Render the next 256-sample mono `i16` frame into `out`.
    pub fn step_frame_i16(&mut self, out: &mut [i16]) -> usize {
        let sr = f64::from(self.sample_rate);
        let hop_ms = (HOP_SAMPLES as f64) * 1000.0 / sr;
        let t_ms = (self.frame_idx as f64) * hop_ms;

        // Apply all due controller updates.
        let mut remaining_ctrls = Vec::new();
        for (ct, kind, val) in self.ctrl_queue.drain(..) {
            if ct <= t_ms + hop_ms * 0.5 {
                match kind {
                    ControlKind::Dyn => self.dyn_val = f64::from(val).clamp(0.0, 127.0),
                    ControlKind::Pit => self.pit_val = f64::from(val),
                    ControlKind::Pbs => self.pbs_val = val.clamp(1, 24),
                    ControlKind::Bri => self.bri_val = f64::from(val).clamp(0.0, 127.0),
                    ControlKind::Cle => self.cle_val = f64::from(val).clamp(0.0, 127.0),
                    ControlKind::Gen => self.gen_val = f64::from(val).clamp(0.0, 127.0),
                    ControlKind::Ope => self.ope_val = f64::from(val).clamp(0.0, 127.0),
                    ControlKind::Bre => self.bre_val = f64::from(val).clamp(0.0, 127.0),
                    ControlKind::Por => self.por_val = f64::from(val).clamp(0.0, 127.0),
                }
            } else {
                remaining_ctrls.push((ct, kind, val));
            }
        }
        self.ctrl_queue = remaining_ctrls;

        // Activate next queued note when its start frame arrives.
        while let Some(front) = self.note_queue.front() {
            if front.start_frame <= self.frame_idx {
                let q = self.note_queue.pop_front().expect("checked front");
                self.activate_note(q);
            } else {
                break;
            }
        }

        let mut target_freqs = [0.0_f64; MAX_HARMONICS];
        let mut target_amps = [0.0_f64; MAX_HARMONICS];
        self.res_half.fill(Complex::ZERO);
        let mut res_out_gain = 0.0_f64;
        let mut is_voiced_frame = false;

        // Check lookahead next queued note (when DSCL3 presends notes 50-500 ms ahead!).
        let next_queued_info = self
            .note_queue
            .front()
            .map(|qn| (qn.start_frame, 440.0 * 2.0_f64.powf((f64::from(qn.midi_note) - 69.0) / 12.0)));

        if let Some(note) = &self.active {
            let in_main = self.frame_idx >= note.start_frame && self.frame_idx < note.end_frame;
            let in_release = self.frame_idx >= note.end_frame
                && self.frame_idx < note.end_frame + note.release_frames;

            if in_main || in_release {
                let note_len_frames = note.end_frame.saturating_sub(note.start_frame).max(1);
                let pos_in_note = self.frame_idx.saturating_sub(note.start_frame);

                // Pitch bend + per-note bendDep/bendLen scoop + risePort/fallPort + vibrato.
                let bend_semitones = (self.pit_val / 8192.0) * f64::from(self.pbs_val);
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
                            (dep * 2.1).min(90.0)
                        };
                        gesture_semitones -= (scoop_cents / 100.0) * shape;
                    }
                }
                if !in_release
                    && note.style.rise_port
                    && !note.legato_from_prev
                    && pos_in_note < 10
                {
                    let u = (pos_in_note as f64) / 10.0;
                    gesture_semitones -= 0.40 * (1.0 - u) * (1.0 - u);
                }
                if in_release && note.style.fall_port {
                    let rpos = (self.frame_idx - note.end_frame) as f64;
                    let rlen = (note.release_frames.max(1)) as f64;
                    gesture_semitones -= 0.75 * ((rpos + 0.5) / rlen).clamp(0.0, 1.0);
                }

                // Lookahead legato portamento when the next note is already presend-queued by DSCL3.
                let por_norm = self.por_val / 127.0;
                let port_pre = (4.0 + 12.0 * por_norm).round();
                let port_post = (3.0 + 8.0 * por_norm).round();
                let mut base_port_f0 = note.base_f0_hz;
                if !in_release
                    && let Some((next_start, next_f0)) = next_queued_info
                    && next_start <= note.end_frame + 6
                {
                    let boundary = next_start as f64;
                    let pre_start = (boundary - port_pre).max(note.start_frame as f64 + 2.0);
                    if (self.frame_idx as f64) >= pre_start && (self.frame_idx as f64) < boundary {
                        let span = ((boundary - pre_start) + port_post).max(1.0);
                        let u = (((self.frame_idx as f64) - pre_start) / span).clamp(0.0, 1.0);
                        let s = 0.5 - 0.5 * (std::f64::consts::PI * u).cos();
                        base_port_f0 = (note.base_f0_hz.ln()
                            + (next_f0.ln() - note.base_f0_hz.ln()) * s)
                            .exp();
                    }
                }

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
                        self.vib_phase =
                            (self.vib_phase + TAU * rate_hz * (hop_ms / 1000.0)) % TAU;
                        self.vib_phase.sin() * depth_st * ramp
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };

                let desired_f0 = base_port_f0
                    * 2.0_f64.powf((bend_semitones + gesture_semitones + vib_semitones) / 12.0);
                if self.frame_idx == note.start_frame && !note.legato_from_prev {
                    self.smoothed_f0 = desired_f0;
                } else {
                    let alpha = if note.legato_from_prev && pos_in_note < 14 {
                        (0.42 - 0.24 * por_norm).clamp(0.16, 0.48)
                    } else {
                        0.72
                    };
                    self.smoothed_f0 += (desired_f0 - self.smoothed_f0) * alpha;
                }

                // Calibrated v6.1 DYN loudness curve + glottal-adduction voiced residual scaling.
                let dyn_norm = self.dyn_val / 127.0;
                let dyn_log = (1.0 + 9.0 * dyn_norm).log10() / 5.5_f64.log10();
                let dyn_effort = (self.dyn_val.max(4.0) / 64.0).powf(0.65);
                let dyn_gain = (dyn_log * dyn_effort).clamp(0.01, 2.2);
                let vel_gain = (0.75 + (f64::from(note.velocity) / 127.0) * 0.45).clamp(0.5, 1.3);

                let rel_frame = self.frame_idx.saturating_sub(note.start_frame);
                let total_span = note.end_frame.saturating_sub(note.start_frame).max(1);
                let progress = (rel_frame as f64) / (total_span as f64);
                let followed_by_rest = match next_queued_info {
                    Some((ns, _)) => ns > note.end_frame + 6,
                    None => true,
                };
                let phrasing_env = if in_release {
                    let rpos = self.frame_idx - note.end_frame;
                    (1.0 - ((rpos as f64 + 0.5) / (note.release_frames.max(1) as f64))).max(0.0)
                } else {
                    let click_ramp = if rel_frame < 2 {
                        0.72 + 0.28 * ((rel_frame as f64 + 1.0) / 2.0)
                    } else {
                        1.0
                    };
                    let acc_norm = f64::from(note.style.accent.min(100)) / 100.0;
                    let acc_span = 22.0_f64.min((total_span as f64) * 0.55).max(4.0);
                    let acc_u = ((rel_frame as f64) / acc_span).clamp(0.0, 1.0);
                    let acc_shape = 0.5 * (1.0 + (std::f64::consts::PI * acc_u).cos());
                    let acc_mul = 1.0 + (0.06 + 0.24 * acc_norm) * acc_shape;
                    let dec_norm = f64::from(note.style.decay.min(100)) / 100.0;
                    let tail_u = ((progress - 0.45) / 0.55).clamp(0.0, 1.0);
                    let dec_mul = 1.0 - (0.16 + 0.36 * dec_norm) * (tail_u * tail_u);
                    let rest_taper = if followed_by_rest && note.closing_frames > 0 {
                        let rem = note.end_frame.saturating_sub(self.frame_idx);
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
                let voiced_res_gain = dyn_gain.powf(0.42) * vel_gain * phrasing_env;
                res_out_gain = total_gain;

                let timbre = TimbreParams {
                    gender: self.gen_val,
                    bri: self.bri_val,
                    cle: self.cle_val,
                    ope: self.ope_val,
                    note_opening: f64::from(note.style.opening).clamp(0.0, 127.0),
                    dyn_norm,
                    bre_norm: self.bre_val / 127.0,
                };

                let mut target_db = [-120.0_f64; MAX_HARMONICS];
                let mut n_harm = 0usize;
                let mut unit_tag = note.note_seq_id * 3;
                let mut is_looped_sustain = false;
                let mut residual_src: Option<(&LoadedUnit, usize, &SmsFrame, bool)> = None;

                let in_closing = !in_release
                    && followed_by_rest
                    && note.closing_frames > 0
                    && rel_frame >= note.attack_out_frames
                    && self.frame_idx + note.closing_frames >= note.end_frame
                    && self.frame_idx < note.end_frame;

                if rel_frame < note.attack_out_frames && !in_release {
                    if let Some(att) = &note.attack_unit {
                        let src_pos = ((rel_frame as f64) / (note.attack_out_frames.max(1) as f64))
                            * note.attack_src_end;
                        let af = (src_pos.floor() as usize).min(att.frames.len() - 1);
                        let frame = &att.frames[af];
                        let active_h = frame.active_harmonics();
                        if active_h.is_empty() {
                            residual_src = Some((att, af, frame, false));
                            self.smooth_delta_db.fill(0.0);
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
                                    self.smoothed_f0,
                                    1.0,
                                    &timbre,
                                    &mut db_a,
                                );
                                let nb = eval_morphed_sustain_db(
                                    sus,
                                    note.sustain_unit_hi.as_ref(),
                                    note.sustain_morph_alpha,
                                    sf,
                                    self.smoothed_f0,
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
                                    self.smoothed_f0,
                                    1.0,
                                    &timbre,
                                    &mut target_db,
                                );
                            }
                        }
                    }
                } else if in_closing && let Some(cu) = &note.closing_unit {
                    unit_tag = note.note_seq_id * 3 + 2;
                    let close_start = note.end_frame.saturating_sub(note.closing_frames);
                    let c_rel = self.frame_idx.saturating_sub(close_start);
                    let frac = (c_rel as f64) / (note.closing_frames.max(1) as f64);
                    let cf = ((frac * (cu.frames.len() as f64)).floor() as usize)
                        .min(cu.frames.len() - 1);
                    let frame = &cu.frames[cf];
                    let active_h = frame.active_harmonics();
                    if active_h.is_empty() {
                        residual_src = Some((cu, cf, frame, false));
                        self.smooth_delta_db.fill(0.0);
                    } else {
                        is_voiced_frame = true;
                        residual_src = Some((cu, cf, frame, true));
                        n_harm = eval_frame_harmonics_db(
                            frame,
                            &active_h,
                            cu.mean_f0_hz,
                            self.smoothed_f0,
                            1.0,
                            &timbre,
                            &mut target_db,
                        );
                    }
                } else if let Some(sus) = &note.sustain_unit {
                    is_voiced_frame = true;
                    unit_tag = note.note_seq_id * 3 + 1;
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
                        self.smoothed_f0,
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
                        self.smooth_delta_db.fill(0.0);
                    } else {
                        is_voiced_frame = true;
                        residual_src = Some((att, af, frame, true));
                        n_harm = eval_frame_harmonics_db(
                            frame,
                            &active_h,
                            att.mean_f0_hz,
                            self.smoothed_f0,
                            1.0,
                            &timbre,
                            &mut target_db,
                        );
                    }
                } else {
                    // Fallback synthetic vowel when no voicebank was found on disk.
                    is_voiced_frame = true;
                    for k in 0..16 {
                        let f = ((k + 1) as f64) * self.smoothed_f0;
                        target_freqs[k] = f;
                        target_amps[k] = (0.18 / ((k + 1) as f64)) * total_gain;
                    }
                }

                // Inter-unit spectral continuity smoothing (`0.85^n`, ±15 dB) + harmonic targets.
                if is_voiced_frame && n_harm > 0 {
                    if unit_tag != self.prev_unit_tag && self.prev_voiced {
                        for (k, &db_val) in target_db.iter().enumerate().take(n_harm) {
                            if self.prev_harm_db[k] > -95.0 && db_val > -95.0 {
                                self.smooth_delta_db[k] =
                                    (self.prev_harm_db[k] - db_val).clamp(-15.0, 15.0);
                            } else {
                                self.smooth_delta_db[k] = 0.0;
                            }
                        }
                        for d in &mut self.smooth_delta_db[n_harm..] {
                            *d = 0.0;
                        }
                    }
                    for k in 0..n_harm {
                        target_db[k] += self.smooth_delta_db[k];
                        self.smooth_delta_db[k] *= 0.85;
                        if self.smooth_delta_db[k].abs() < 0.1 {
                            self.smooth_delta_db[k] = 0.0;
                        }
                        let base_freq = ((k + 1) as f64) * self.smoothed_f0;
                        let freq = if base_freq > 1400.0 && k >= 3 {
                            let f_disp = ((base_freq - 1400.0) / 2400.0).clamp(0.0, 1.0);
                            let k_disp = (((k as f64) - 2.0) / 6.0).clamp(0.35, 1.0);
                            let h = (self.frame_idx as u32)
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
                    self.prev_harm_db[..n_harm].copy_from_slice(&target_db[..n_harm]);
                    self.prev_unit_tag = unit_tag;

                    if !self.prev_voiced {
                        let mut min_ph = [0.0_f64; MAX_HARMONICS];
                        compute_min_phase_cepstrum(&target_db, n_harm, &mut min_ph);
                        for (dst, &ph) in self.phases.iter_mut().zip(min_ph.iter()).take(n_harm) {
                            *dst = ph.rem_euclid(TAU);
                        }
                    }
                }

                // Populate 512-pt residual / unvoiced spectrum from recorded SND PCM.
                if let Some((unit, src_fidx, frame, voiced)) = residual_src
                    && !unit.residual_pcm.is_empty()
                {
                    analyze_snd_frame_1024(
                        &unit.residual_pcm,
                        src_fidx * HOP_SAMPLES,
                        &self.hann_512,
                        &mut self.anal_fft,
                    );
                    if !voiced {
                        let mut d_unv = 0.6 - dyn_norm;
                        if d_unv < 0.0 {
                            d_unv *= 0.5;
                        }
                        let unv_dyn_scale = 10.0_f64.powf((-d_unv * 5.0) / 20.0);
                        let scale = UNVOICED_SND_GAIN * unv_dyn_scale;
                        for b in 0..SYN_BINS {
                            self.res_half[b] = self.anal_fft[b * 2].scale(scale);
                        }
                    } else {
                        res_out_gain = voiced_res_gain;
                        extract_voiced_residual_spectrum(
                            &self.anal_fft,
                            &frame.active_harmonics(),
                            &timbre,
                            sr,
                            &mut self.res_half,
                        );
                        if is_looped_sustain {
                            decorrelate_looped_residual_phase(
                                &mut self.res_half,
                                self.frame_idx,
                                sr,
                            );
                        }
                    }
                }
            } else {
                self.active = None;
                self.smooth_delta_db.fill(0.0);
            }
        } else {
            self.smooth_delta_db.fill(0.0);
        }
        self.prev_voiced = is_voiced_frame;

        synthesize_frame_512(&self.res_half, &mut self.res_work, &mut self.res_time);

        let mut hop_buf = [0.0_f64; HOP_SAMPLES];
        for (s_idx, dst) in hop_buf.iter_mut().enumerate() {
            *dst = self.res_ola[s_idx] + self.res_time[s_idx] * res_out_gain;
            self.res_ola[s_idx] = self.res_ola[HOP_SAMPLES + s_idx]
                + self.res_time[HOP_SAMPLES + s_idx] * res_out_gain;
            self.res_ola[HOP_SAMPLES + s_idx] = 0.0;
        }
        accumulate_harmonics_phasor(
            &mut hop_buf,
            &mut self.phases,
            &self.prev_freqs,
            &target_freqs,
            &self.prev_amps,
            &target_amps,
            sr,
        );

        let n_out = out.len().min(HOP_SAMPLES);
        for (dst, &sum) in out.iter_mut().zip(hop_buf.iter()).take(n_out) {
            *dst = (sum * 32_765.0).clamp(-32_765.0, 32_765.0).round() as i16;
        }
        for dst in out.iter_mut().skip(n_out) {
            *dst = 0;
        }

        self.prev_freqs = target_freqs;
        self.prev_amps = target_amps;
        self.frame_idx += 1;
        n_out
    }

    fn activate_note(&mut self, q: QueuedNote) {
        let base_f0 = 440.0 * 2.0_f64.powf((f64::from(q.midi_note) - 69.0) / 12.0);
        let f0_f32 = base_f0 as f32;
        let tokens: Vec<&str> = q.phonemes.split_whitespace().collect();
        let (onset_c, vowel, coda_c): (Option<&str>, String, Option<&str>) = match tokens.as_slice()
        {
            [] => (None, "a".to_string(), None),
            ["-"] => (
                None,
                if self.prev_vowel == "Sil" {
                    "a".to_string()
                } else {
                    self.prev_vowel.clone()
                },
                None,
            ),
            [single] => (None, (*single).to_string(), None),
            [c, v] => (Some(*c), (*v).to_string(), None),
            many => {
                let v_idx = many
                    .iter()
                    .position(|t| is_japanese_vowel(t))
                    .unwrap_or(many.len() - 1);
                let oc = if v_idx > 0 { Some(many[v_idx - 1]) } else { None };
                let coda = many.get(v_idx + 1).copied();
                (oc, many[v_idx].to_string(), coda)
            }
        };

        let legato_from_prev =
            self.prev_end_frame > 0 && q.start_frame.saturating_sub(self.prev_end_frame) <= 6;

        let (attack_unit, sustain_unit, sustain_unit_hi, sustain_morph_alpha, closing_unit) =
            if let Some(voice) = self.voice.as_mut() {
                let att = if let Some(c) = onset_c {
                    voice.select_articulation(c, &vowel, f0_f32)
                } else if legato_from_prev && self.prev_vowel != "Sil" && self.prev_vowel != vowel {
                    voice.select_articulation(&self.prev_vowel, &vowel, f0_f32)
                } else {
                    voice.select_articulation("Sil", &vowel, f0_f32)
                };
                let (sus_lo, sus_hi, alpha) = voice.select_stationary_pair(&vowel, f0_f32);
                let cu = if let Some(coda) = coda_c {
                    voice.select_articulation(&vowel, coda, f0_f32)
                } else {
                    voice.select_articulation(&vowel, "Sil", f0_f32)
                };
                (att, sus_lo, sus_hi, alpha, cu)
            } else {
                (None, None, None, 0.0, None)
            };

        let vel_time_scale = (1.0 - (f64::from(q.velocity) - 64.0) / 140.0).clamp(0.55, 1.45);
        let (attack_out_frames, attack_src_end) = match &attack_unit {
            Some(u) => {
                let src_len = u.frames.len();
                let c_split = u
                    .segments
                    .first()
                    .map(|s| s[1] as usize)
                    .filter(|&s| s > 0 && s < src_len)
                    .unwrap_or_else(|| first_voiced_frame(&u.frames));
                if onset_c.is_some() {
                    let target_c = ((c_split as f64) * vel_time_scale).round().clamp(2.0, 7.0)
                        as usize;
                    let tail_v = (src_len.saturating_sub(c_split)).min(4);
                    let out_len = (target_c + tail_v).min(q.dur_frames * 2 / 3).max(3);
                    let src_end = (c_split + tail_v).min(src_len).max(1) as f64;
                    (out_len, src_end)
                } else if legato_from_prev {
                    let out_len = 4usize.min(q.dur_frames / 2).max(2);
                    let src_end = src_len.clamp(1, 10) as f64;
                    (out_len, src_end)
                } else {
                    let out_len = 4usize.min(q.dur_frames / 2).max(2);
                    let src_end = src_len.clamp(1, 8) as f64;
                    (out_len, src_end)
                }
            }
            None => (0, 0.0),
        };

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

        let closing_frames = closing_unit
            .as_ref()
            .map(|u| u.frames.len().min(12).min((q.dur_frames / 2).max(2)))
            .unwrap_or(0);

        let end_frame = q.start_frame + q.dur_frames;
        self.prev_vowel = vowel;
        self.prev_end_frame = end_frame;
        self.vib_phase = 0.0;
        let seq_id = self.note_seq_counter;
        self.note_seq_counter = self.note_seq_counter.wrapping_add(1);
        self.active = Some(ActiveNote {
            note_seq_id: seq_id,
            start_frame: q.start_frame,
            end_frame,
            release_frames: 2,
            base_f0_hz: base_f0,
            velocity: q.velocity,
            style: q.style,
            attack_unit,
            attack_out_frames,
            attack_src_end,
            sustain_unit,
            sustain_unit_hi,
            sustain_morph_alpha,
            sustain_norm,
            closing_unit,
            closing_frames,
            legato_from_prev,
        });
    }
}

impl Default for StreamingSmsEngine {
    fn default() -> Self {
        Self::new(DEFAULT_SAMPLE_RATE)
    }
}

fn find_voicebank_dir_by_comp_id(root: &Path, comp_id: &str, depth: usize) -> Option<PathBuf> {
    if depth == 0 || !root.is_dir() {
        return None;
    }
    if root
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case(comp_id))
        && has_ddi_and_ddb(root)
    {
        return Some(root.to_path_buf());
    }
    let mut subdirs = Vec::new();
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir() {
            subdirs.push(p);
        }
    }
    subdirs.sort();
    for sub in subdirs {
        if let Some(found) = find_voicebank_dir_by_comp_id(&sub, comp_id, depth - 1) {
            return Some(found);
        }
    }
    None
}

fn has_ddi_and_ddb(dir: &Path) -> bool {
    let mut has_ddi = false;
    let mut has_ddb = false;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                if ext.eq_ignore_ascii_case("ddi") {
                    has_ddi = true;
                } else if ext.eq_ignore_ascii_case("ddb") {
                    has_ddb = true;
                }
            }
        }
    }
    has_ddi && has_ddb
}

fn find_first_voicebank_dir(root: &Path, depth: usize) -> Option<PathBuf> {
    if depth == 0 || !root.is_dir() {
        return None;
    }
    let mut has_ddi = false;
    let mut has_ddb = false;
    let mut subdirs = Vec::new();
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir() {
            subdirs.push(p);
        } else if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
            if ext.eq_ignore_ascii_case("ddi") {
                has_ddi = true;
            } else if ext.eq_ignore_ascii_case("ddb") {
                has_ddb = true;
            }
        }
    }
    if has_ddi && has_ddb {
        return Some(root.to_path_buf());
    }
    subdirs.sort();
    for sub in subdirs {
        if let Some(found) = find_first_voicebank_dir(&sub, depth - 1) {
            return Some(found);
        }
    }
    None
}

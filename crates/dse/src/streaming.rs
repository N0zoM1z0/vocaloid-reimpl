//! Real-time 256-sample frame-stepping singing synthesizer for drop-in `DSE3.dll` (`v3-dse-ffi`)
//! and interactive GUI / DAW plugin hosts.
//!
//! Consumes live VOCALOID3 8-byte MIDI NRPN packets (`DseMidiPacket`), schedules notes and
//! continuous controllers, loads acoustic units on demand from a [`VoiceBank`], and renders
//! 256-sample mono 16-bit PCM hops using the same formant-preserving SMS + `SND ` residual
//! DSP core as offline [`crate::SmsSynthesizer`].

use crate::fft::{
    Complex, analyze_snd_frame_1024, compute_min_phase_cepstrum, make_hann_512, synthesize_frame_512,
};
use crate::sms::{
    TimbreParams, accumulate_harmonics_phasor, decorrelate_looped_residual_phase,
    eval_frame_harmonics_db, extract_voiced_residual_spectrum, first_voiced_frame,
    ping_pong_frame, unit_voiced_energy,
};
use crate::voice::{LoadedUnit, VoiceBank};
use std::collections::{HashMap, VecDeque};
use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use v3_core::{ControlKind, DEFAULT_SAMPLE_RATE, DSE_FRAME_SAMPLES, NoteStyle};
use v3_daisy::{DaisyEvent, DaisyNrpnDecoder, DseMidiPacket};

const MAX_HARMONICS: usize = 128;
const HOP_SAMPLES: usize = DSE_FRAME_SAMPLES;
const SYN_FFT_SIZE: usize = 512;
const SYN_BINS: usize = SYN_FFT_SIZE / 2 + 1;
const ANAL_FFT_SIZE: usize = 1024;
const UNVOICED_SND_GAIN: f64 = 0.55;

struct ActiveNote {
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
    sustain_norm: f64,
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

        if let Some(note) = &self.active {
            let in_main = self.frame_idx >= note.start_frame && self.frame_idx < note.end_frame;
            let in_release = self.frame_idx >= note.end_frame
                && self.frame_idx < note.end_frame + note.release_frames;

            if in_main || in_release {
                let bend_semitones = (self.pit_val / 8192.0) * f64::from(self.pbs_val);
                let desired_f0 = note.base_f0_hz * 2.0_f64.powf(bend_semitones / 12.0);
                if self.frame_idx == note.start_frame && !note.legato_from_prev {
                    self.smoothed_f0 = desired_f0;
                } else {
                    let alpha = (0.52 - 0.36 * (self.por_val / 127.0)).clamp(0.12, 0.60);
                    self.smoothed_f0 += (desired_f0 - self.smoothed_f0) * alpha;
                }

                let dyn_norm = self.dyn_val / 127.0;
                let dyn_gain = ((1.0 + 9.0 * dyn_norm).log10() / 5.5_f64.log10()).clamp(0.02, 1.5);
                let vel_gain = (0.75 + (f64::from(note.velocity) / 127.0) * 0.45).clamp(0.5, 1.3);

                let rel_frame = self.frame_idx.saturating_sub(note.start_frame);
                let total_span = note.end_frame.saturating_sub(note.start_frame).max(1);
                let progress = (rel_frame as f64) / (total_span as f64);
                let phrasing_env = if in_release {
                    let rpos = self.frame_idx - note.end_frame;
                    (1.0 - ((rpos as f64 + 0.5) / (note.release_frames.max(1) as f64))).max(0.0)
                } else {
                    let decay_amt = (f64::from(note.style.decay) / 100.0) * 0.20;
                    1.0 - decay_amt * progress.clamp(0.0, 1.0)
                };

                let total_gain = dyn_gain * vel_gain * phrasing_env;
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

                let selected: Option<(&LoadedUnit, usize, f64)> =
                    if rel_frame < note.attack_out_frames && !in_release {
                        note.attack_unit.as_ref().map(|att| {
                            let src_pos = ((rel_frame as f64)
                                / (note.attack_out_frames.max(1) as f64))
                                * note.attack_src_end;
                            let af = (src_pos.floor() as usize).min(att.frames.len() - 1);
                            (att, af, 1.0)
                        })
                    } else if let Some(sus) = &note.sustain_unit {
                        let sus_rel = rel_frame.saturating_sub(note.attack_out_frames);
                        let sf = ping_pong_frame(sus_rel, sus.frames.len());
                        Some((sus, sf, note.sustain_norm))
                    } else {
                        note.attack_unit.as_ref().map(|att| {
                            let af = (att.frames.len().saturating_sub(1)).min(rel_frame);
                            (att, af, 1.0)
                        })
                    };

                if let Some((unit, src_fidx, unit_norm)) = selected {
                    let frame = &unit.frames[src_fidx];
                    let active_h = frame.active_harmonics();
                    let has_snd = !unit.residual_pcm.is_empty();
                    if has_snd {
                        analyze_snd_frame_1024(
                            &unit.residual_pcm,
                            src_fidx * HOP_SAMPLES,
                            &self.hann_512,
                            &mut self.anal_fft,
                        );
                    }
                    if active_h.is_empty() {
                        if has_snd {
                            let scale = UNVOICED_SND_GAIN;
                            for b in 0..SYN_BINS {
                                self.res_half[b] = self.anal_fft[b * 2].scale(scale);
                            }
                        }
                    } else {
                        is_voiced_frame = true;
                        let mut target_db = [-120.0_f64; MAX_HARMONICS];
                        let n_harm = eval_frame_harmonics_db(
                            frame,
                            &active_h,
                            unit.mean_f0_hz,
                            self.smoothed_f0,
                            unit_norm,
                            &timbre,
                            &mut target_db,
                        );
                        if !self.prev_voiced && n_harm > 0 {
                            let mut min_ph = [0.0_f64; MAX_HARMONICS];
                            compute_min_phase_cepstrum(&target_db, n_harm, &mut min_ph);
                            for (dst, &ph) in self.phases.iter_mut().zip(min_ph.iter()).take(n_harm)
                            {
                                *dst = ph.rem_euclid(TAU);
                            }
                        }
                        for k in 0..n_harm {
                            target_freqs[k] = ((k + 1) as f64) * self.smoothed_f0;
                            if target_db[k] > -95.0 {
                                target_amps[k] =
                                    10.0_f64.powf(target_db[k] / 20.0) * total_gain;
                            }
                        }
                        if has_snd {
                            extract_voiced_residual_spectrum(
                                &self.anal_fft,
                                &active_h,
                                &timbre,
                                sr,
                                &mut self.res_half,
                            );
                            if rel_frame >= note.attack_out_frames + 24 {
                                decorrelate_looped_residual_phase(
                                    &mut self.res_half,
                                    self.frame_idx,
                                    sr,
                                );
                            }
                        }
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
            } else {
                self.active = None;
            }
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
        let (onset_c, vowel): (Option<&str>, String) = match tokens.as_slice() {
            [] => (None, "a".to_string()),
            ["-"] => (
                None,
                if self.prev_vowel == "Sil" {
                    "a".to_string()
                } else {
                    self.prev_vowel.clone()
                },
            ),
            [single] => (None, (*single).to_string()),
            [c, v, ..] => (Some(*c), (*v).to_string()),
        };

        let legato_from_prev =
            self.prev_end_frame > 0 && q.start_frame.saturating_sub(self.prev_end_frame) <= 6;

        let (attack_unit, sustain_unit) = if let Some(voice) = self.voice.as_mut() {
            let att = if let Some(c) = onset_c {
                voice.select_articulation(c, &vowel, f0_f32)
            } else if legato_from_prev && self.prev_vowel != "Sil" && self.prev_vowel != vowel {
                voice.select_articulation(&self.prev_vowel, &vowel, f0_f32)
            } else {
                voice.select_articulation("Sil", &vowel, f0_f32)
            };
            let sus = voice.select_stationary(&vowel, f0_f32);
            (att, sus)
        } else {
            (None, None)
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

        let end_frame = q.start_frame + q.dur_frames;
        self.prev_vowel = vowel;
        self.prev_end_frame = end_frame;
        self.active = Some(ActiveNote {
            start_frame: q.start_frame,
            end_frame,
            release_frames: 4,
            base_f0_hz: base_f0,
            velocity: q.velocity,
            style: q.style,
            attack_unit,
            attack_out_frames,
            attack_src_end,
            sustain_unit,
            sustain_norm,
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

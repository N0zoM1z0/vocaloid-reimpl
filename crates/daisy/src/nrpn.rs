//! Binary VOCALOID3 MIDI NRPN packet encoder/decoder matching `DSE3.dll` (`sub_10049840`,
//! `sub_10048660`, `sub_10026FE0`) and `DSCL3.dll` (`CRtSynthesis::DoSynthesis`).
//!
//! Each packet passed to `DSEDoStepSynthesis(handle, count, packets, out_buf)` is 8 bytes:
//! `[sample_offset: u32, status: u8, data1: u8, data2: u8, pad: u8]`.

use crate::{DaisyEvent, DaisyStream};
use v3_core::{ControlKind, MidiNote, NoteStyle};

/// Exact 8-byte MIDI packet layout passed in arrays to `DSEDoStepSynthesis`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DseMidiPacket {
    pub sample_offset: u32,
    pub status: u8,
    pub data1: u8,
    pub data2: u8,
    pub pad: u8,
}

impl DseMidiPacket {
    pub const fn cc(sample_offset: u32, cc: u8, value: u8) -> Self {
        Self {
            sample_offset,
            status: 0xB0,
            data1: cc & 0x7F,
            data2: value & 0x7F,
            pad: 0,
        }
    }
}

#[derive(Debug, Default)]
struct PendingNote {
    has_note: bool,
    start_time_ms: f64,
    duration_ms: f64,
    midi_note: u8,
    velocity: u8,
    phoneme_char_limit: u8,
    phoneme_chars: Vec<u8>,
    style: NoteStyle,
}

/// Stateful NRPN packet stream decoder mirroring `DSE3.dll` `sub_10049840`.
#[derive(Debug)]
pub struct DaisyNrpnDecoder {
    running_status: u8,
    nrpn_msb: u8,
    nrpn_lsb: u8,
    data_msb: u8,
    delay_ms: u16,
    pbs_semitones: f64,
    voice_param_sel: u8,
    pending: PendingNote,
}

impl Default for DaisyNrpnDecoder {
    fn default() -> Self {
        Self {
            running_status: 0,
            nrpn_msb: 0x80,
            nrpn_lsb: 0x80,
            data_msb: 0x80,
            delay_ms: 0,
            pbs_semitones: 2.0,
            voice_param_sel: 0,
            pending: PendingNote::default(),
        }
    }
}

impl DaisyNrpnDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Decode a batch of 8-byte `DseMidiPacket`s arriving at synthesis frame time `frame_time_ms`.
    pub fn feed_packets(
        &mut self,
        frame_time_ms: f64,
        packets: &[DseMidiPacket],
    ) -> Vec<DaisyEvent> {
        let mut out = Vec::new();
        for pkt in packets {
            let status = if pkt.status >= 0x80 {
                self.running_status = pkt.status;
                pkt.status
            } else {
                self.running_status
            };
            if (status & 0xF0) != 0xB0 {
                continue;
            }
            let cc = pkt.data1;
            let val = pkt.data2 & 0x7F;
            match cc {
                0x63 => {
                    // NRPN MSB
                    self.nrpn_msb = val;
                    self.nrpn_lsb = 0x80;
                }
                0x62 => {
                    // NRPN LSB
                    if self.nrpn_msb < 0x80 {
                        self.nrpn_lsb = val;
                    }
                }
                0x06 => {
                    // Data Entry MSB
                    if self.nrpn_lsb < 0x80 {
                        self.data_msb = val;
                        self.handle_data_msb(frame_time_ms, val, &mut out);
                    }
                }
                0x26 => {
                    // Data Entry LSB
                    if self.nrpn_lsb < 0x80 && self.data_msb < 0x80 {
                        self.handle_data_lsb(frame_time_ms, val, &mut out);
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn handle_data_msb(&mut self, frame_time_ms: f64, val: u8, out: &mut Vec<DaisyEvent>) {
        let scheduled_ms = frame_time_ms + f64::from(self.delay_ms);
        match self.nrpn_msb {
            0x50 => {
                // 'P': Note / Phoneme / Expression packet (`sub_10048660`).
                match self.nrpn_lsb {
                    0x02 => {
                        self.pending.midi_note = val;
                        self.pending.has_note = true;
                        if self.pending.velocity == 0 {
                            self.pending.velocity = 64;
                        }
                        if self.pending.duration_ms <= 0.0 {
                            self.pending.duration_ms = 250.0;
                        }
                        self.pending.start_time_ms = scheduled_ms;
                    }
                    0x03 => {
                        self.pending.velocity = val;
                    }
                    0x12 => {
                        self.pending.phoneme_char_limit = val.min(107);
                        self.pending.phoneme_chars.clear();
                    }
                    0x13..=0x4E => {
                        let idx = self.nrpn_lsb - 0x13;
                        if idx < self.pending.phoneme_char_limit && val >= 0x20 {
                            self.pending.phoneme_chars.push(val);
                        }
                    }
                    0x50 => {
                        self.pending.style.bend_dep = val.min(100);
                    }
                    0x51 => {
                        self.pending.style.bend_len = val.min(100);
                    }
                    0x58 => {
                        self.pending.style.rise_port = (val & 1) != 0;
                        self.pending.style.fall_port = (val & 2) != 0;
                    }
                    0x59 => {
                        self.pending.style.decay = val.min(100);
                    }
                    0x5A => {
                        self.pending.style.accent = val.min(100);
                    }
                    0x5B => {
                        self.pending.style.opening = val.min(127);
                    }
                    0x7F => {
                        // Commit note packet (`val == 0 || val == 127`).
                        if (val == 0 || val == 127) && self.pending.has_note {
                            let phonemes = String::from_utf8_lossy(&self.pending.phoneme_chars)
                                .trim()
                                .to_string();
                            let phonemes = if phonemes.is_empty() {
                                "a".to_string()
                            } else {
                                phonemes
                            };
                            out.push(DaisyEvent::NoteOn {
                                time_ms: self.pending.start_time_ms,
                                duration_ms: self.pending.duration_ms.max(10.0),
                                note: MidiNote(self.pending.midi_note),
                                velocity: self.pending.velocity,
                                phonemes,
                                style: self.pending.style.clone(),
                            });
                        }
                        self.pending = PendingNote::default();
                    }
                    _ => {}
                }
            }
            0x55 => {
                // Voice timbre parameters ('1'=BRE, '2'=BRI, '3'=CLE, '4'=OPE, '5'=POR, 'p'=GEN).
                if self.nrpn_lsb == 2 {
                    self.voice_param_sel = val;
                } else if self.nrpn_lsb == 3 {
                    let kind = match self.voice_param_sel {
                        b'1' => Some(ControlKind::Bre),
                        b'2' => Some(ControlKind::Bri),
                        b'3' => Some(ControlKind::Cle),
                        b'4' => Some(ControlKind::Ope),
                        b'5' => Some(ControlKind::Por),
                        b'p' => Some(ControlKind::Gen),
                        _ => None,
                    };
                    if let Some(kind) = kind {
                        out.push(DaisyEvent::ControlChange {
                            time_ms: scheduled_ms,
                            kind,
                            value: i32::from(val),
                        });
                    }
                }
            }
            0x63 => {
                // 80 + 19 = 99: DYN (`param 2`).
                if self.nrpn_lsb == 2 {
                    out.push(DaisyEvent::ControlChange {
                        time_ms: scheduled_ms,
                        kind: ControlKind::Dyn,
                        value: i32::from(val),
                    });
                }
            }
            _ => {}
        }
    }

    fn handle_data_lsb(&mut self, frame_time_ms: f64, val: u8, out: &mut Vec<DaisyEvent>) {
        let value14 = ((u16::from(self.data_msb)) << 7) | u16::from(val);
        if self.nrpn_lsb == 1 {
            // Presend delay in milliseconds (`this+780`).
            self.delay_ms = value14;
            return;
        }
        let scheduled_ms = frame_time_ms + f64::from(self.delay_ms);
        match self.nrpn_msb {
            0x50 => {
                // 'P' 14-bit sub-commands (`sub_10026FE0`).
                match self.nrpn_lsb {
                    0x04 => {
                        self.pending.start_time_ms = scheduled_ms;
                        self.pending.duration_ms = f64::from(value14).max(10.0);
                    }
                    0x0C => {
                        out.push(DaisyEvent::SingerChange {
                            time_ms: scheduled_ms,
                            bank_select: self.data_msb,
                            program_change: val,
                        });
                    }
                    0x13..=0x4E => {
                        // Phoneme delimiter: insert space between phoneme tokens if non-zero boundary.
                        if val != 0 && !self.pending.phoneme_chars.ends_with(b" ") {
                            self.pending.phoneme_chars.push(b' ');
                        }
                    }
                    _ => {}
                }
            }
            0x54 => {
                // 'T': 14-bit Pitch Bend (`PIT`).
                if self.nrpn_lsb == 2 {
                    let pit = i32::from(value14) - 8192;
                    out.push(DaisyEvent::ControlChange {
                        time_ms: scheduled_ms,
                        kind: ControlKind::Pit,
                        value: pit,
                    });
                }
            }
            0x67 => {
                // 'g': Pitch Bend Sensitivity (`PBS`).
                if self.nrpn_lsb == 2 {
                    let pbs = ((f64::from(value14)) / 128.0).round().clamp(1.0, 24.0);
                    self.pbs_semitones = pbs;
                    out.push(DaisyEvent::ControlChange {
                        time_ms: scheduled_ms,
                        kind: ControlKind::Pbs,
                        value: pbs as i32,
                    });
                }
            }
            _ => {}
        }
    }
}

/// Encode a single [`DaisyEvent`] into VOCALOID3-compatible 8-byte NRPN packets.
pub fn encode_event_to_nrpn(ev: &DaisyEvent, delay_ms: u16) -> Vec<DseMidiPacket> {
    let mut pkts = Vec::new();
    let d_msb = ((delay_ms >> 7) & 0x7F) as u8;
    let d_lsb = (delay_ms & 0x7F) as u8;
    let push_nrpn_7 = |pkts: &mut Vec<DseMidiPacket>, msb: u8, lsb: u8, val: u8| {
        pkts.push(DseMidiPacket::cc(0, 0x63, msb));
        pkts.push(DseMidiPacket::cc(0, 0x62, lsb));
        pkts.push(DseMidiPacket::cc(0, 0x06, val & 0x7F));
    };
    let push_nrpn_14 = |pkts: &mut Vec<DseMidiPacket>, msb: u8, lsb: u8, v14: u16| {
        pkts.push(DseMidiPacket::cc(0, 0x63, msb));
        pkts.push(DseMidiPacket::cc(0, 0x62, lsb));
        pkts.push(DseMidiPacket::cc(0, 0x06, ((v14 >> 7) & 0x7F) as u8));
        pkts.push(DseMidiPacket::cc(0, 0x26, (v14 & 0x7F) as u8));
    };

    match ev {
        DaisyEvent::NoteOn {
            duration_ms,
            note,
            velocity,
            phonemes,
            style,
            ..
        } => {
            push_nrpn_14(&mut pkts, 0x50, 0x01, ((u16::from(d_msb)) << 7) | u16::from(d_lsb));
            push_nrpn_7(&mut pkts, 0x50, 0x02, note.0);
            push_nrpn_7(&mut pkts, 0x50, 0x03, *velocity);
            let dur14 = duration_ms.round().clamp(10.0, 16383.0) as u16;
            push_nrpn_14(&mut pkts, 0x50, 0x04, dur14);
            let bytes: Vec<u8> = phonemes.bytes().take(60).collect();
            push_nrpn_7(&mut pkts, 0x50, 0x12, bytes.len() as u8);
            for (i, &b) in bytes.iter().enumerate() {
                push_nrpn_7(&mut pkts, 0x50, 0x13 + (i as u8), b);
            }
            push_nrpn_7(&mut pkts, 0x50, 0x50, style.bend_dep.min(100));
            push_nrpn_7(&mut pkts, 0x50, 0x51, style.bend_len.min(100));
            let port_flags = u8::from(style.rise_port) | (u8::from(style.fall_port) << 1);
            push_nrpn_7(&mut pkts, 0x50, 0x58, port_flags);
            push_nrpn_7(&mut pkts, 0x50, 0x59, style.decay.min(100));
            push_nrpn_7(&mut pkts, 0x50, 0x5A, style.accent.min(100));
            push_nrpn_7(&mut pkts, 0x50, 0x5B, style.opening.min(127));
            push_nrpn_7(&mut pkts, 0x50, 0x7F, 0x7F);
        }
        DaisyEvent::ControlChange { kind, value, .. } => match kind {
            ControlKind::Dyn => {
                push_nrpn_14(&mut pkts, 0x63, 0x01, delay_ms);
                push_nrpn_7(&mut pkts, 0x63, 0x02, (*value).clamp(0, 127) as u8);
            }
            ControlKind::Pit => {
                push_nrpn_14(&mut pkts, 0x54, 0x01, delay_ms);
                let v14 = (*value + 8192).clamp(0, 16383) as u16;
                push_nrpn_14(&mut pkts, 0x54, 0x02, v14);
            }
            ControlKind::Pbs => {
                let v14 = ((*value).clamp(1, 24) as u16) * 128;
                push_nrpn_14(&mut pkts, 0x67, 0x02, v14);
            }
            ControlKind::Bre
            | ControlKind::Bri
            | ControlKind::Cle
            | ControlKind::Ope
            | ControlKind::Por
            | ControlKind::Gen => {
                let sel = match kind {
                    ControlKind::Bre => b'1',
                    ControlKind::Bri => b'2',
                    ControlKind::Cle => b'3',
                    ControlKind::Ope => b'4',
                    ControlKind::Por => b'5',
                    ControlKind::Gen => b'p',
                    _ => unreachable!(),
                };
                push_nrpn_14(&mut pkts, 0x55, 0x01, delay_ms);
                push_nrpn_7(&mut pkts, 0x55, 0x02, sel);
                push_nrpn_7(&mut pkts, 0x55, 0x03, (*value).clamp(0, 127) as u8);
            }
        },
        DaisyEvent::SingerChange {
            bank_select,
            program_change,
            ..
        } => {
            push_nrpn_14(
                &mut pkts,
                0x50,
                0x0C,
                ((u16::from(*bank_select)) << 7) | u16::from(*program_change),
            );
        }
    }
    pkts
}

/// Convenience helper: encode a full [`DaisyStream`] into `(hop_index, packets)` batches.
pub fn encode_stream_to_hop_packets(
    stream: &DaisyStream,
    sample_rate: u32,
    hop_samples: usize,
) -> Vec<(usize, Vec<DseMidiPacket>)> {
    let hop_ms = (hop_samples as f64) * 1000.0 / f64::from(sample_rate.max(1));
    let mut batches: Vec<(usize, Vec<DseMidiPacket>)> = Vec::new();
    for ev in &stream.events {
        let hop = (ev.time_ms() / hop_ms).floor().max(0.0) as usize;
        let pkts = encode_event_to_nrpn(ev, 0);
        if let Some(last) = batches.last_mut()
            && last.0 == hop
        {
            last.1.extend(pkts);
        } else {
            batches.push((hop, pkts));
        }
    }
    batches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_note_and_controls_through_dse3_nrpn_protocol() {
        let mut dec = DaisyNrpnDecoder::new();
        let note_ev = DaisyEvent::NoteOn {
            time_ms: 100.0,
            duration_ms: 480.0,
            note: MidiNote(64),
            velocity: 92,
            phonemes: "k a".into(),
            style: NoteStyle {
                decay: 40,
                accent: 75,
                opening: 110,
                ..NoteStyle::default()
            },
        };
        let dyn_ev = DaisyEvent::ControlChange {
            time_ms: 100.0,
            kind: ControlKind::Dyn,
            value: 96,
        };
        let bri_ev = DaisyEvent::ControlChange {
            time_ms: 100.0,
            kind: ControlKind::Bri,
            value: 80,
        };
        let pit_ev = DaisyEvent::ControlChange {
            time_ms: 100.0,
            kind: ControlKind::Pit,
            value: -1024,
        };

        let mut pkts = Vec::new();
        pkts.extend(encode_event_to_nrpn(&note_ev, 0));
        pkts.extend(encode_event_to_nrpn(&dyn_ev, 0));
        pkts.extend(encode_event_to_nrpn(&bri_ev, 0));
        pkts.extend(encode_event_to_nrpn(&pit_ev, 0));

        let decoded = dec.feed_packets(100.0, &pkts);
        assert_eq!(decoded.len(), 4);
        match &decoded[0] {
            DaisyEvent::NoteOn {
                time_ms,
                duration_ms,
                note,
                velocity,
                phonemes,
                style,
            } => {
                assert!((*time_ms - 100.0).abs() < 1e-6);
                assert!((*duration_ms - 480.0).abs() < 1e-6);
                assert_eq!(*note, MidiNote(64));
                assert_eq!(*velocity, 92);
                assert_eq!(phonemes, "k a");
                assert_eq!(style.decay, 40);
                assert_eq!(style.accent, 75);
                assert_eq!(style.opening, 110);
            }
            other => panic!("expected NoteOn, got {other:?}"),
        }
        assert_eq!(decoded[1], dyn_ev);
        assert_eq!(decoded[2], bri_ev);
        assert_eq!(decoded[3], pit_ev);
    }
}

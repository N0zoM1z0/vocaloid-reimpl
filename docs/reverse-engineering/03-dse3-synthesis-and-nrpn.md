# Reverse Engineering Notes: `DSE3.dll` Core Synthesis DSP & NRPN Event Protocol

Derived via headless IDA Pro 9.3 analysis of local `DSE3.dll` (2.2.0.19) and `DSCL3.dll`.

## 1. Per-Frame Synthesis Pipeline (`sub_100190B0`)

Each call to `DSEDoStepSynthesis(handle, event_count, events, out_buf)` advances the synthesizer by one **256-sample hop** (`5.805 ms` at `44.1 kHz`):

1. **Event ingestion (`sub_10049840`)**: Parses the caller-supplied array of 8-byte MIDI NRPN packets into internal parameter and note queues.
2. **Acoustic frame fetch & pitch-layer morphing (`sub_10018310` -> `sub_10017FA0` -> `sub_10016930`)**:
   - Reads the `FRM2` SMS frame from `.ddb` (`fsetpos` + virtual reader).
   - Reads a centered window of raw recorded `SND ` PCM from `.ddb` (`sub_1000D990`) and runs a zero-phase forward real FFT (`sub_10070840`) producing complex bins `(Re, Im)` (`a5+380`, `a5+384`).
   - When target F0 lies between two recorded pitch layers, morphs EpR parameters across the two adjacent units (`sub_10061860`).
3. **Dynamic effort / loudness spectral model (`sub_1000E0F0` -> `sub_1001A7A0`)**:
   - Reads parameter `2` (`DYN`, normalized `[0, 1]`) and applies a per-phoneme loudness spectral delta across EpR vocal-tract resonances and harmonic amplitudes.
4. **Voiced vs. Unvoiced spectral synthesis**:
   - **Voiced (`sub_10012D90` / `sub_100146C0`)**:
     - Applies EpR / timbre controls: `param 14` (`BRI`, excitation slope), `param 18` (`GEN`, frequency warp), `param 15` (`CLE`, harmonic clarity boost).
     - Applies **inter-unit spectral continuity smoothing**: at unit boundaries, captures `delta_db[k] = clamp(prev_db[k] - cur_db[k], -15, +15)` and decays by `0.85` per hop until `|delta| < 0.1 dB`.
     - Computes **minimum-phase harmonic phases** via real cepstrum folding (`db * ln(10)/20` -> IFFT -> double positive quefrency / zero negative -> FFT -> imaginary part), adds coherent fundamental glottal phase `2π * k * glottal_phase`, plus subtle random phase dispersion (`±0.2π`) above `4 kHz`.
     - **Harmonic-Domain Complex Spectrum Warping**: maps each output FFT bin around nearest target harmonic `k` to the matched source harmonic `m` in the recorded `SND ` complex FFT, preserving rigid Hann mainlobe width near harmonic peaks with smooth cubic band-edge warping, rotating phase by `exp(j * (target_phase[k] - src_phase[m]))`, and scaling by `10^((target_db[k] - src_db[m]) / 20)`.
     - `BRE` (`param 13`) shapes harmonic peaks vs. inter-harmonic residual energy via a frequency-domain harmonic comb (`sub_1000AA80`).
   - **Unvoiced (`sub_1000FB50`)**:
     - Copies the recorded `SND ` complex FFT directly (with `pow(10, -(0.6 - dyn) * 5 / 20)` unvoiced dynamic scaling) and optional phase-randomized noise-envelope resynthesis for heavily time-stretched non-plosive consonants.
5. **512-pt IFFT Overlap-Add & Output Gain (`sub_1006B7E0`)**:
   - Computes 512-pt zero-phase IFFT (`sub_1006FDB0`).
   - Overlaps `ifft[256..512]` into `ola[0..256]` and `ifft[0..256]` into `ola[256..512]` scaled by:
     ```text
     out_gain = log10(1.0 + 9.0 * dyn_norm) * ((vel_norm - 0.5) * 0.8 + 0.5)
     ```
   - Clamps samples to `[-32765, +32765]` and rounds to signed 16-bit PCM.

## 2. `DSEDoStepSynthesis` Binary Event Protocol (`sub_10049840`)

`DSCL3.dll` (`CRtSynthesis::DoSynthesis`) passes `(event_count, events_ptr)` where `events_ptr` points to `event_count` tightly packed **8-byte packets**:

```c
typedef struct DseMidiPacket {
    uint32_t sample_offset; // 0..255 intra-hop offset
    uint8_t  status;        // MIDI status byte (0xB0..0xBF CC, running status supported)
    uint8_t  data1;         // CC number: 0x63 (NRPN MSB), 0x62 (NRPN LSB), 0x06 (Data MSB), 0x26 (Data LSB)
    uint8_t  data2;         // 7-bit data byte
    uint8_t  pad;           // 0
} DseMidiPacket;
```

### Verified NRPN Map (`CC 99 = MSB`, `CC 98 = LSB`, `CC 6 = Data MSB`, `CC 38 = Data LSB`)

- **Any MSB with `LSB == 1`**: 14-bit presend delay in milliseconds `(data_msb << 7) | data_lsb`.
- **`MSB == 0x50 ('P')` — Note / Phoneme / Expression Packet (`sub_10048660` & `sub_10026FE0`)**:
  - `LSB 0x02`: MIDI note number (stored as cents `(note - 69) * 100.0`).
  - `LSB 0x03`: Note velocity (`0..127`).
  - `LSB 0x04`: 14-bit note duration in milliseconds (`(msb << 7) | lsb`).
  - `LSB 0x0C`: Singer Bank Select (MSB) & Program Change (LSB) (`params 6, 7`).
  - `LSB 0x0D`: Language/variant (`param 8`).
  - `LSB 0x12`: Phoneme character count (`1..107`).
  - `LSB 0x13..0x4E`: ASCII phoneme characters (Data MSB) & phoneme segment delimiters (Data LSB).
  - `LSB 0x50..0x5B`: Note style attributes (`bendDep`, `bendLen`, `decay`, `accent`, `opening`, `fallPort`/`risePort`, etc.).
  - `LSB 0x7F`: Commit/end-of-note packet (`data == 0` or `127`).
- **`MSB == 0x54 ('T')`, `LSB == 2`**: 14-bit Pitch Bend (`PIT`, `param 9`, scaled by `PBS`).
- **`MSB == 0x67 ('g')`, `LSB == 2`**: Pitch Bend Sensitivity (`PBS` in semitones).
- **`MSB == 0x63` (`80 + 19`), `LSB == 2`**: Dynamics (`DYN`, `param 2`, `0..1`).
- **`MSB == 0x61` (`80 + 17`), `LSB == 2`**: Expression / `param 0`.
- **`MSB == 0x62` (`80 + 18`), `LSB == 2`**: `param 1`.
- **`MSB == 0x64` (`80 + 20`), `LSB == 2`**: Vibrato rate (`param 4`).
- **`MSB == 0x65` (`80 + 21`), `LSB == 2`**: Vibrato depth (`param 3`).
- **`MSB == 0x55` (`80 + 5`), `LSB == 2` selector + `LSB == 3` value**:
  - `'1'` -> `param 13` (`BRE`)
  - `'2'` -> `param 14` (`BRI`)
  - `'3'` -> `param 15` (`CLE`)
  - `'4'` -> `param 16` (`OPE`)
  - `'5'` -> `param 17` (`POR`)
  - `'p'` -> `param 18` (`GEN`)

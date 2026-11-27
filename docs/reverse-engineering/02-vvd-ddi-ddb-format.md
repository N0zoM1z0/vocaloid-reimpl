# VOCALOID3 Voicebank Binary Format Specification (`.vvd`, `.ddi`, `.ddb`)

Clean-room specification derived from headless IDA Pro 9.3 analysis of `DSE3.dll`
(`CChunk`, `CChunkArray`, `CDBSection`, `CPhoneticDictionary`, `CDBVArticulation*`,
`CDBVStationary*`, `CEnvelope`, `CSMSFrame`) and verified byte-for-byte against
local VOCALOID3 voicebanks (`IA`, `IA_ROCKS`, `IA_Alpha_TypeC_trial`).

All multi-byte integers and IEEE-754 floats are **little-endian**.

---

## 1. `.vvd` — Virtual Voice Description

A lightweight UTF-8/ASCII key-value file obfuscated with a trivial byte transform:

```text
decoded_byte = (raw_byte > 0x20) ? (raw_byte ^ 0x1a) : raw_byte
```

Control characters (`\r`, `\n`) and ASCII spaces (`0x20`) are left unchanged.
Decoded lines follow `"KEY" = "VALUE"`:

```text
"ID" = "VOCALOID VIRTUAL VOICE"
"FORMAT" = "3.0.0.0"
"VOICEIDSTR" = "<16-char CompID>"
"VOICENAME" = "<Display Name>"
"Breathiness" = "0"
"Brightness" = "0"
"Clearness" = "0"
"Opening" = "0"
"Gender Factor" = "0"
```

---

## 2. `.ddi` — Hierarchical Database Index Tree

### 2.1 Common Chunk Header

- **In `.ddi` mode (`is_ddi = true`)** — 16 bytes:
  - `0x00..0x08`: `u64 ddb_offset` (absolute byte offset into the paired `.ddb` file)
  - `0x08..0x0c`: `[u8; 4] fourcc`
  - `0x0c..0x10`: `u32 size` (`0` for container chunks; exact byte size for leaf chunks)
- **In embedded/non-DDI mode (`is_ddi = false`, e.g., `PHDC` inside `DBSe`)** — 8 bytes:
  - `0x00..0x04`: `[u8; 4] fourcc`
  - `0x04..0x08`: `u32 size`

### 2.2 Container (`CChunkArray`) Layout

Used by `DBSe`, `DBV `, `ARR `, `ART `, `ARTu`, `ARTp`, `ARTx`, `STA `, `STAu`,
`STAp`, `NAT*`, `NRL*`, `NTN*`, `VIB*`, `TDB `, `TMM `, `TMF `:

1. 16-byte chunk header (`ddb_offset`, `fourcc`, `size`)
2. `u32 is_dir`, `u32 is_lazy`
3. Class-specific `ReadData` payload:
   - `DBSe` / `DBS `: `u32 db_version` (3 for V3 voicebanks) → embedded `PHDC` chunk (`is_ddi = false`) → 260-byte signature/hash block (`0x104` bytes).
   - `ART `: `u32 art_id`
   - `ARTu`: `5 × u32`
   - `STAu`: `3 × u32`
   - `NATu` / `NRLu` / `NTNu` / `VIBu`: `1 × u32`
   - `ARTp` / `ARTx` / `STAp` / `NATp` / `NRLp` / `NTNp` / `VIBp`:
     - `f64` + `u16` + `f32` + `4 × f32` (30 bytes)
     - `STAp`: `+ u32`
     - `NTNp`: `+ 3 × u32`
     - `VIBp`: `+ u32 vflags` + optional fields (`bits 0..3`) + embedded `VIs ` chunk
4. `u32 child_count`
5. `child_count` child chunks (or `CEmptyChunk` stubs if `is_lazy != 0`)
6. Class-specific post-children block (`vfunc4`) — **carries `.ddb` frame offsets**:
   - `ARTp` / `ARTx` (`db_version > 2`):
     - `u32 num_frames`
     - `num_frames × u64` — **absolute byte offsets of `FRM2` / `SND ` chunks in `.ddb`**
     - `u32` + `u16` + `u32` + `f64` + `f64` (26 bytes)
     - `u32 num_segments` + `num_segments × 16` bytes
   - `STAp` / `NATp` / `NRLp` / `NTNp` / `VIBp`:
     - `u32` + `u32 num_frames`
     - `num_frames × u64` — **absolute byte offsets into `.ddb`**
     - `u32` + `u16` + `u32` + `f64` + `4 × u32` (34 bytes)
7. Trailing chunk name (`u32 len` + `len` ASCII bytes), omitted on the root `DBSe` chunk at EOF.

### 2.3 Top-Level Voicebank Structure (`DBSe`)

```text
DBSe (db_version = 3, embedded PHDC + PHG2 phoneme dictionary)
├── DBV  "voice"
│   ├── ARR  "articulation"   (79 phoneme slots -> ART -> ARTu -> ARTp/ARTx)
│   ├── ARR  "stationary"     (STA -> STAu -> STAp)
│   ├── ARR  "note"           (NAT, NRL, NTN expression units)
│   └── ARR  "vibrato"        (VIB -> VIBu -> VIBp -> VIs)
└── TDB  "timbre"             (60 TMM timbre models -> TMF frames)
```

---

## 3. `.ddb` — Acoustic Payload Database (`FRM2` & `SND `)

`.ddb` is a flat concatenation of self-sized chunks addressed directly by the 64-bit
offsets stored in `.ddi` unit parts. Two chunk types dominate voicebank files:

### 3.1 `FRM2` (`CSMSFrame` — Sinusoidal Modeling Synthesis Frame)

Unencrypted IEEE-754 float (or optional 8-bit quantized) sinusoidal + residual frames:

| Offset | Type | Field |
| --- | --- | --- |
| `0x00` | `[u8; 4]` | `"FRM2"` (or legacy `"FRM "` with 32-bit mask) |
| `0x04` | `u32` | Total chunk size in bytes |
| `0x08` | `u32` | Frame ID / flags |
| `0x0c` | `f64` | Timestamp / frame info |
| `0x14` | `u32` | `mask_lo` — bitmask controlling present fields |
| `0x18` | `u32` | `mask_hi` — extended bitmask (`FRM2` only) |

Key `mask_lo` / `mask_hi` fields parsed in order:

- `mask_lo & 0x07 != 0`: `i32 num_harmonics` followed by:
  - `mask_lo & 0x02`: `num_harmonics × f32` **harmonic frequencies (Hz)** (or delta-coded `u8` when bit `30` is set)
  - `mask_lo & 0x01`: `num_harmonics × f32` **harmonic amplitudes (dB)**
  - `mask_lo & 0x04`: `num_harmonics × f32` **harmonic phases (radians `[-π, π]`)**
- `mask_lo & 0x30 != 0`: residual spectrum magnitudes and phases (`i32 n_res` + arrays)
- `mask_lo & 0x40 != 0`: optional inline waveform (`i32 n_wav` + `n_wav × i16`)
- `mask_lo & 0x200 != 0`: **`f32 f0_hz`** — fundamental frequency in Hz (or cents relative to 440 Hz if bit `31` is set)
- `mask_hi & 0x20 != 0`: embedded `CEnvelope` (`ENV `) #1 (`92` XY float pairs in `IA.ddb`)
- `mask_lo & 0x0020_0000 != 0`: `RESO_1` — `i32 count` + `count × (f64 freq_hz, f64 gain_db, f64 bandwidth_hz)` (**EpR vocal-tract resonances**, e.g. 22 resonances including F1/F2/F3/singer's formant)
- `mask_lo & 0x0040_0000 != 0`: `RESO_2` — EpR glottal excitation source (`f32 gain_db, f32 slope_db, f32 slope_exp, i32 count` + `count × (f64, f64, f64)`)
- `mask_lo & 0x0080_0000 != 0`: embedded `CEnvelope` (`ENV `) #2 (`736` XY float pairs spanning `0..Nyquist` — **high-resolution EpR differential spectral envelope**, terminating at exact chunk EOF!)

### 3.2 `SND ` (Raw PCM Waveform Segment)

| Offset | Type | Field |
| --- | --- | --- |
| `0x00` | `[u8; 4]` | `"SND "` |
| `0x04` | `u32` | Total chunk size (`18 + 2 * sample_count`) |
| `0x08` | `u32` | Sample rate in Hz (e.g., `44100`) |
| `0x0c` | `u16` | Channel count (`1` = mono) |
| `0x0e` | `u32` | `sample_count` |
| `0x12..` | `[i16]` | Little-endian signed 16-bit PCM samples |

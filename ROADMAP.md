# Roadmap

Strategy: **Outer-to-inner bring-up, driven by differential oracle verification.**  
We first achieve an audible end-to-end clean-room pipeline using real local VOCALOID3 voicebanks and VSQX files, then progressively close the spectral and perceptual gap against the original `DSE3.dll` reference outputs.

---

## Phase 0 — Differential Oracle & Headless RE Harness (Foundation)

**Goal:** Establish repeatable ground truth from the original 32-bit Windows DLLs and zero-GUI headless IDA Pro 9.3 workflows.

- [x] Scaffold modular Rust workspace (`v3-core` .. `v3-cli`, `v3-dse-ffi`) with compiling vertical slice.
- [x] Verify autonomous headless IDA Pro 9.3 (`idat.exe -A -S...`) from WSL2 via `scripts/ida-headless.sh`.
- [x] Build initial 32-bit x86 Windows C oracle (`oracle/src/oracle_probe.c`) and Python STFT comparator (`tools/dsp_diff/compare_wav.py`).
- [x] Run batch IDA export/function inventory on `dbm3.dll`, `g2pa3_JPN.dll`, `DSCL3.dll`, and `DSE3.dll`.
- [x] Pin exact calling conventions and parameter structs for all 24 C exports in `DSE3.dll` (see `docs/reverse-engineering/01-dse3-abi.md`, `03-dse3-synthesis-and-nrpn.md`, and `crates/dse-ffi`).
- [x] Establish multi-song **Quantitative Judge v2** (`tools/dsp_diff/benchmark_suite.py` + `compare_wav.py`) measuring 12+ objective acoustic metrics (Lag, linear & log-dB EnvR, Dynamic Range, F0med/P90, `<=25c`/`<=50c`, V/UV F1, MCD, overall/envelope/steady/transient LSD, 6-band spectral bias, CentroidΔ, RTF throughput, CI regression gate) across **4 core tracks** and an **extended 13-track (~25 min) multi-genre dry vocal corpus**, plus a **14-check synthetic acoustic & live Windows DLL verification suite** (`tools/dsp_diff/verify_suite.py`).

**Exit Gate:** Every subsequent phase has both intermediate binary dumps (`.ddi` lookups, `CDaisyMidiBuffer` bytes) and reference WAVs to diff against.

---

## Phase 1 — Project & Phoneme Front-End (`v3-vsqx` + `v3-g2p`)

**Goal:** Losslessly parse real VSQ3/VSQ4 projects and map Japanese lyrics to VOCALOID3 phonemes without `Vsq3.dll` or `g2pa3_JPN.dll`.

- [x] Replace `v3-vsqx` smoke inspector with a full XML parser covering:
  - Master track: `preMeasure`, piecewise tempo map (`tempo`), meter map (`timeSig`)
  - Voice table (`vVoiceTable`): `vBS`, `vPC`, `compID`, `vVoiceName`
  - Tracks & parts (`vsTrack`, `musicalPart`/`vsPart`): notes, locked phonemes, singers, and all controller curves (`DYN`, `BRE`, `BRI`, `CLE`, `OPE`, `GEN`, `POR`, `PBS`, `PIT` / VSQ4 short codes)
  - Mixer units (`v3` pan `0..127` with `64 = center`)
  - [x] Note styles (`accent`, `decay`, `opening`, `bendDep`, `bendLen`, `risePort`, `fallPort`, `vibLen`, `vibType`) & vibrato depth/rate sequences (XML writer pending)
- [x] Implement full Japanese hiragana/katakana/digraph/romaji G2P rules in `v3-g2p` wired as fallback into `v3-daisy`, verified differentially at **100% parity** against real Yamaha `g2pa3_JPN.dll` (`oracle_probe.exe --test-g2p` + `tools/dsp_diff/verify_g2p.py`).

**Exit Gate:** Parse real multi-track VSQ3/VSQ4 projects cleanly and match `g2pa3_JPN.dll` outputs on 100% of Japanese kana test vectors.

---

## Phase 2 — Voicebank & Expression DB Reader (`v3-dbm`)

**Goal:** Clean-room read-only parsing of `.vvd`, `.ddi`, `.ddb`, and `expdbdir` (`expa2.ddi/ddb`, `.ved`, `.aic`).

- [x] Reverse engineer `dbm3.dll` (28 C exports, 144 KB) and the DB reader routines inside `DSE3.dll`.
- [x] Document the exact binary formats under `docs/reverse-engineering/02-vvd-ddi-ddb-format.md`:
  - `.vvd` voicebank metadata header & CompID mapping
  - `.ddi` hierarchical index tree (stationary units, articulation / diphone / triphone transitions, pitch/velocity bins, offsets into `.ddb`)
  - `.ddb` acoustic frame storage (`FRM2` sinusoidal-modeling frames & `SND ` raw PCM)
  - [x] `expdbdir/vexp1` (`vexp1.ved`, `*.aic`, and binary `expa2.ddi` `TMM`/`VIB`/`ENV ` curves in `crates/dbm/src/exp.rs`, inspectable via `v3-reimpl inspect-exp`)
- [x] Implement clean-room readers in `v3-dbm` (`vvd`, `ddi`, `ddb`) and add `v3-reimpl inspect-db --tree --unit <phoneme>`.

**Exit Gate:** Dump the full unit tree of a local voicebank (e.g. `IA.ddi`) to JSON and extract/plot the acoustic frames of a single stationary vowel `a` from `IA.ddb`.

---

## Phase 3 — Score-to-Daisy Event Compiler (`v3-daisy`)

**Goal:** Compile parsed VSQX parts into the exact event stream expected by DSE (`DSCL3.dll` replacement).

- [x] Reverse engineer `DSCL3.dll` (`CRtSynthesis::DoSynthesis` / `CreateDSE`) and `DSE3.dll` (`sub_10049840`, `sub_10048660`, `sub_10026FE0`) MIDI NRPN packet protocol (`docs/reverse-engineering/03-dse3-synthesis-and-nrpn.md`).
- [x] Implement exact piecewise `TempoMap` (tick <-> milliseconds across tempo changes).
- [x] Implement note/phoneme compilation (`compile_musical_part`, `compile_project_track`) plus 8-byte `DseMidiPacket` NRPN encoder/decoder (`DaisyNrpnDecoder`) in `v3-daisy`.

**Exit Gate:** Differential comparison against `DSCL3.dll` oracle dumps confirms matching event timestamps, phoneme sequences, and controller values on the Golden Reference Corpus.

---

## Phase 4 — Core Synthesis Engine (`v3-dse` — "Sing First, Then Converge")

**Goal:** Replace `DSE3.dll` + `DSE3_DFT.dll` (Intel MKL DFTI → `rustfft`/`realfft`) with a fast, modular Rust DSP pipeline.

### Stage 4A — First Audible Voice ("Run End-to-End First")
- [x] Implement unit lookup and pitch-layer selection for stationary (`STAp`) and articulation (`ARTp`) units from `.ddi`/`.ddb`.
- [x] Implement formant-preserving SMS sinusoidal synthesis (spectral-envelope dB interpolation + continuous harmonic phases across 256-sample hops) + aligned residual PCM (`SND `) mixing.
- [x] Milestone: **Intelligible singing voice** on vowels, consonants (`k a`, `s a`, `4 a`, `n a`), and full real `.vsqx` songs via `v3-reimpl sing` and `v3-reimpl render-vsqx`.

### Stage 4B — Concatenation, Consonants & Articulation
- [x] Implement diphone / articulation unit selection (`ARTp`), consonant pre-onset alignment, lookahead `V -> C` closing transitions + plosive oral-closure damping, velocity-driven time-scaling, `ARTp -> STAp` cross-fading, and inter-unit spectral continuity smoothing (`0.85^n` dB decay).
- [x] Implement continuous F0 contour tracking (`PIT`/`PBS`, legato portamento, `vibLen`/`vibType`/`vibDep`/`vibRate` vibrato curves backed by `vexp1` presets).
- [x] Milestone: **Full Japanese lyrics singing clearly** from any VSQX via `v3-reimpl render-vsqx` (`F0med = 11.5 cents`, `V/UV F1 = 96.8%`, `EnvR = 0.762`, `MCD = 57.87 dB`, `LSD = 13.33 dB`).

### Stage 4C — Timbre Controls, Expression & Fidelity Convergence
- [x] Reverse engineer `DSE3.dll` (`sub_10012D90`, `sub_10016930`, `sub_1000FB50`, `sub_1006B7E0`) and implement full `FRM2` EpR (`RESO_1`/`RESO_2`/`ENV_2`) decoding, zero-dependency radix-2 FFT + cepstral minimum-phase reconstruction, 512-pt IFFT COLA, dual pitch-layer log-Hz morphing, PCHIP cubic formant envelopes, and authentic pitch-free `SND ` stochastic residual extraction (`R = X_src - H_src`).
- [x] Implement `DYN` (`log10(1 + 9*x)` + vocal-effort spectral tilt), `BRI`, energy-compensated `CLE`, `GEN` (coherent harmonic + residual vocal-tract warping), `OPE` + per-note `opening`, `BRE` (residual airiness + upper-harmonic softening), `POR`/`bendDep`/`bendLen`/`risePort`/`fallPort` pitch gestures, accent/decay phrasing envelopes, peak-refined residual harmonic subtraction, anti-looping phase decorrelation, and complex-phasor oscillator optimization, gated by automated Quantitative Judge v2 benchmarks (see `docs/dsp-optimizations-and-experiments.md`).
- [x] Implement symmetric lookahead legato portamento (`POR`), `DSE3.dll` `sub_10048660` minimum `bendLen >= 8` attack inflection, and `DSE3.dll` `sub_10012D90` incoherent upper-band OLA energy compensation — pushing 4-track `MCD` to **`54.1 dB`** (`hatsuyuki_lead 49.7 dB`), `LSD` below **`12.9 dB`**, and `<=50c` above **`91.8%`**, while cutting `IA` (`kaze`) `MCD` by `-3.7..-3.8 dB` and fast-rock `hanairo` `MCD` by `-3.1 dB`.

**Exit Gate:** Full song VSQX renders cleanly from CLI with intelligible, expressive vocals and tracked LSD/SNR metrics against the oracle.

---

## Phase 5 — Drop-In `DSE3.dll` & Ecosystem Integration

**Goal:** Make the engine genuinely useful both standalone and inside existing hosts.

- [x] Cross-compile `v3-dse-ffi` to 32-bit Windows `i686-pc-windows-gnu` (`build/dll/DSE3.dll`) via `scripts/build-dse3-dll.sh` with all 27 verified `.def` exports and exact struct layouts.
- [x] Wire live VOCALOID3 NRPN decoding (`DaisyNrpnDecoder`) and real-time voicebank singing synthesis (`StreamingSmsEngine`) into `v3-dse-ffi` and verify end-to-end audio rendering on Windows host via `oracle_probe.exe --test-dse`.
- [x] End-to-end drop-in test of `build/dll/DSE3.dll` directly underneath real Yamaha `DSCL3.dll` (`CRtSynthesis::OpenSynthesizer -> DoSynthesis -> CWaveFile`) with `DSESetVVoiceTable` CompID routing verified on Windows host (`oracle_probe.exe --test-dscl`).
- [x] Expose clean reusable engine, session, and batch/streaming APIs for downstream consumers:
  - High-level `VocaloidSession`, `RenderStats`, and `discover_voicebanks` facade in `v3-dse` (`crates/dse/src/session.rs`) with both `i16` and normalized `f32` buffers + cached `VoiceBank` reuse
  - Fast CLI (`v3-reimpl render-vsqx --json`, `list-voices --json`, `g2p`, `inspect-exp`, `inspect-db`, `sing`) ready for MCP / Node / Python / CI integration
  - Ready for future modern GUI front-end (`egui` / Tauri) or DAW plugin (`nih-plug` / CLAP) without touching `v3-dse` internals.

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
- [x] Pin exact calling conventions and parameter structs for all 24 C exports in `DSE3.dll` (see `docs/reverse-engineering/01-dse3-abi.md` and `crates/dse-ffi`).
- [ ] Generate a minimal **Golden Reference Corpus** (stored locally outside git):
  1. Single sustained vowel (`a`, C4, 1 s, neutral controls)
  2. Two-note legato transition (`a -> i`, C4 -> E4)
  3. Consonant-vowel phrase (`k a`, `4 a`, `s a`)
  4. Expressive phrase with `DYN`, `PIT`/`PBS`, `BRI`, `GEN`, and vibrato

**Exit Gate:** Every subsequent phase has both intermediate binary dumps (`.ddi` lookups, `CDaisyMidiBuffer` bytes) and reference WAVs to diff against.

---

## Phase 1 — Project & Phoneme Front-End (`v3-vsqx` + `v3-g2p`)

**Goal:** Losslessly parse real VSQ3/VSQ4 projects and map Japanese lyrics to VOCALOID3 phonemes without `Vsq3.dll` or `g2pa3_JPN.dll`.

- [x] Replace `v3-vsqx` smoke inspector with a full XML parser covering:
  - Master track: `preMeasure`, piecewise tempo map (`tempo`), meter map (`timeSig`)
  - Voice table (`vVoiceTable`): `vBS`, `vPC`, `compID`, `vVoiceName`
  - Tracks & parts (`vsTrack`, `musicalPart`/`vsPart`): notes, locked phonemes, singers, and all controller curves (`DYN`, `BRE`, `BRI`, `CLE`, `OPE`, `GEN`, `POR`, `PBS`, `PIT` / VSQ4 short codes)
  - Mixer units (`v3` pan `0..127` with `64 = center`)
  - [ ] Note styles (`accent`, `bendDep`, `bendLen`, `decay`, `fallPort`, `opening`, `risePort`, `vibLen`, `vibType`) & vibrato depth/rate sequences + XML writer
- [ ] Reverse engineer `g2pa3_JPN.dll` (10 C exports, 124 KB) and implement full Japanese kana/romaji G2P rules in `v3-g2p`, verified against oracle calls to `g2paPut`/`g2paGet`.

**Exit Gate:** Parse real multi-track VSQ3/VSQ4 projects cleanly and match `g2pa3_JPN.dll` outputs on 100% of Japanese kana test vectors.

---

## Phase 2 — Voicebank & Expression DB Reader (`v3-dbm`)

**Goal:** Clean-room read-only parsing of `.vvd`, `.ddi`, `.ddb`, and `expdbdir` (`expa2.ddi/ddb`, `.ved`, `.aic`).

- [x] Reverse engineer `dbm3.dll` (28 C exports, 144 KB) and the DB reader routines inside `DSE3.dll`.
- [x] Document the exact binary formats under `docs/reverse-engineering/02-vvd-ddi-ddb-format.md`:
  - `.vvd` voicebank metadata header & CompID mapping
  - `.ddi` hierarchical index tree (stationary units, articulation / diphone / triphone transitions, pitch/velocity bins, offsets into `.ddb`)
  - `.ddb` acoustic frame storage (`FRM2` sinusoidal-modeling frames & `SND ` raw PCM)
  - [ ] `expdbdir/vexp1` (`expa2.ddi`/`ddb`, `.ved`, `.aic`) expression templates
- [x] Implement clean-room readers in `v3-dbm` (`vvd`, `ddi`, `ddb`) and add `v3-reimpl inspect-db --tree --unit <phoneme>`.

**Exit Gate:** Dump the full unit tree of a local voicebank (e.g. `IA.ddi`) to JSON and extract/plot the acoustic frames of a single stationary vowel `a` from `IA.ddb`.

---

## Phase 3 — Score-to-Daisy Event Compiler (`v3-daisy`)

**Goal:** Compile parsed VSQX parts into the exact event stream expected by DSE (`DSCL3.dll` replacement).

- [ ] Reverse engineer `CxDaisyMidiFile::EncodeMusicalPart` and `WriteMusicalPartDaisyMidiTrack` in `DSCL3.dll`.
- [ ] Implement exact piecewise `tagSequenceTimeMap` (tick ↔ milliseconds/samples across tempo changes).
- [ ] Implement note/phoneme tokenization, legato/portamento scheduling, vibrato envelope expansion, and controller quantization into `DaisyStream` (plus raw binary `CDaisyMidiBuffer` serializer for `v3-dse-ffi`).

**Exit Gate:** Differential comparison against `DSCL3.dll` oracle dumps confirms matching event timestamps, phoneme sequences, and controller values on the Golden Reference Corpus.

---

## Phase 4 — Core Synthesis Engine (`v3-dse` — "Sing First, Then Converge")

**Goal:** Replace `DSE3.dll` + `DSE3_DFT.dll` (Intel MKL DFTI → `rustfft`/`realfft`) with a fast, modular Rust DSP pipeline.

### Stage 4A — First Audible Voice ("Run End-to-End First")
- [x] Implement unit lookup and pitch-layer selection for stationary (`STAp`) and articulation (`ARTp`) units from `.ddi`/`.ddb`.
- [x] Implement formant-preserving SMS sinusoidal synthesis (spectral-envelope dB interpolation + continuous harmonic phases across 256-sample hops) + aligned residual PCM (`SND `) mixing.
- [x] Milestone: **Intelligible singing voice** on vowels, consonants (`k a`, `s a`, `4 a`, `n a`), and full real `.vsqx` songs via `v3-reimpl sing` and `v3-reimpl render-vsqx`.

### Stage 4B — Concatenation, Consonants & Articulation
- [ ] Implement diphone / articulation unit selection and boundary cross-fading/time-scaling between consonants and vowels (`k a`, `4 a`, `s a`, `N\`).
- [ ] Implement continuous F0 contour tracking (`PIT`/`PBS`, portamento `POR`, vibrato curves).
- [ ] Milestone: **Full Japanese lyrics singing clearly** from any VSQX via `v3-reimpl render`.

### Stage 4C — Timbre Controls, Expression & Fidelity Convergence
- [ ] Reverse engineer and match `DSE3.dll`'s spectral envelope / EpR (Excitation plus Resonances) filters for `DYN`, `BRI`, `CLE`, `GEN`, `OPE`, and `BRE` (aperiodic/noise component).
- [ ] Integrate `expdbdir` attack/release/vibrato expression models.
- [ ] Run automated `tools/dsp_diff/compare_wav.py` benchmarks on the Golden Reference Corpus to iteratively drive STFT Log-Spectral Distance (LSD) and F0 error down toward original `DSE3.dll`.

**Exit Gate:** Full song VSQX renders cleanly from CLI with intelligible, expressive vocals and tracked LSD/SNR metrics against the oracle.

---

## Phase 5 — Drop-In `DSE3.dll` & Ecosystem Integration

**Goal:** Make the engine genuinely useful both standalone and inside existing hosts.

- [ ] Cross-compile `v3-dse-ffi` to 32-bit Windows `i686-pc-windows-gnu` (`dse3.dll`) with verified `.def` exports and exact struct layouts.
- [ ] Smoke-test our drop-in `DSE3.dll` inside the 32-bit oracle harness and against `DSCL3.dll` / `VOCALOID3.exe`.
- [ ] Expose clean streaming & batch APIs for downstream consumers:
  - Fast CLI (`v3-reimpl render project.vsqx --voice <dir> -o out.wav`)
  - Optional MCP / Node (`napi-rs`) or C-API integration
  - Ready for future modern GUI front-end (`egui` / Tauri) or DAW plugin (`nih-plug` / CLAP) without touching `v3-dse` internals.

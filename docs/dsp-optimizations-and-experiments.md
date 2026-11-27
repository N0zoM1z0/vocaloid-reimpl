# DSP Optimizations, Algorithmic Alternatives & Quantitative Experiments

This document tracks how our clean-room Rust synthesizer (`v3-dse`) compares algorithmically against the original 2011 VOCALOID3 `DSE3.dll` + `DSE3_DFT.dll` stack, documenting every architectural optimization, modern replacement, and reverted dead-end — all gated objectively by our **Quantitative Judge v2** (`tools/dsp_diff/benchmark_suite.py` + `compare_wav.py`) and **14-check Synthetic & Live DLL Verification Suite** (`tools/dsp_diff/verify_suite.py`).

---

## 1. End-to-End Quantitative Progression (4-Track Core Mean vs. Original VOCALOID3)

Core benchmark corpus (4 real multi-part songs across `IA_ROCKS` and `IA` voicebanks, `258.4 s` total dry vocal audio):
`codex_ia_rocks`, `hatsuyuki_lead_ia_rocks`, `hatsuyuki_harm_ia_rocks`, `kaze_lead_ia`.

| Iteration | Core Architecture Change | `|Lag|` (ms) | `EnvR` | `LogR` | `F0med` (cents) | `<=50c` (%) | `V/UV F1` (%) | `MCD` (dB) | `LSD` (dB) | `EnvLSD` (dB) | Key Finding |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| `v1.0` | Initial SMS + raw `SND ` mixed on voiced frames | ~67.0 | ~0.35 | — | 132–148 | ~22% | ~84% | — | ~18.5 | — | Raw `.ddb` `SND ` is **full recorded voice** (not noise-only residual), causing severe double-pitch clash. |
| `v2.1` | Restrict `SND ` to unvoiced frames + consonant pre-onset + vibrato + CC controls | 4.35 | 0.745 | — | 11.62 | 88.9% | 96.6% | 62.10 | 14.20 | — | Eliminating voiced `SND ` clash cut F0 error by 92% and brought lag down to `< 1` hop. |
| `v2.2` | Full 11,488-byte `FRM2` EpR decoding (`RESO_1`/`RESO_2`/`ENV_2`) + Japanese G2P | 4.35 | 0.745 | — | 11.62 | 88.91% | 96.61% | 62.06 | 14.18 | — | Smooth formant recovery on sparse high-F0 source layers; synthetic white-noise breath still hissed `+17 dB` at 10–18 kHz. |
| `v2.3` *(reverted)* | Guessed `DYN^1.85` curve | 4.35 | 0.735 | — | 11.65 | 88.85% | 96.67% | 63.38 *(REG)* | 14.52 *(REG)* | — | Caught immediately by Judge; IDA decompilation of `sub_100190B0` revealed true `log10(1 + 9 * dyn)` formula. |
| `v3.0` *(diag)* | First pure FFT Harmonic-Domain complex lobe copy (`sub_10012D90`) | 4.35 | 0.712 | — | 12.26 | 85.79% | 96.33% | 63.76 | 14.20 | — | Wrapping `du` outside `half_band` created `±172.27 Hz` (hop-rate) alias sidebands. |
| `v3.1` | Exact `LABEL_279` zeroing outside `half_band` + exact `FRM2` harmonic peak lookup | 4.35 | 0.719 | — | 11.55 | 89.03% | 96.34% | 62.01 | 13.67 | — | Mid/high LSD dropped `-1.5 dB`, but 512-pt IFFT OLA still leaked `+5 dB` hop-rate energy into `100–1000 Hz`. |
| `v3.4` | **Hybrid HNM**: Continuous-phase min-phase harmonics + extracted pitch-free `SND ` residual (`R = X_src - H_src`) via 512-pt IFFT COLA | 5.80 | 0.728 | — | 11.52 | 88.93% | 96.47% | 59.62 | 13.49 | — | Best of both worlds: zero low-band hop aliasing (`lsd_lo ~ 9.1 dB`), zero white-noise hiss, centroid error within `±67 Hz`. |
| `v4.3` | `V -> C` oral closure (`ARTp`) + Dual Pitch-Layer Morphing + PCHIP Cubic Formants + Energy-Compensated `CLE` + `vexp1` Vibrato Presets | 8.70 | 0.762 | — | 11.52 | 88.98% | 96.83% | 57.87 | 13.33 | — | Fixed `+30..+53 dB` pre-plosive silence mismatches and tail splice attenuation (`MCD -1.75 dB`). |
| `v5.0` | Step-and-hold sparse CC fix (`eval_ctrl_curve`) + `bendDep`/`bendLen`/`risePort`/`fallPort`/`POR` gestures + `GEN` residual warping + anti-looping phase decorrelation + complex phasor oscillators | 10.15 | 0.784 | 0.934 | 12.00 | 89.82% | 96.81% | 57.21 | **13.09** | 9.54 | Caught sparse `PIT` linear-ramp bug via `verify_suite.py`; `EnvR +0.022`, `MCD -0.66 dB`, `LSD -0.24 dB`, `kaze EnvR 0.682 -> 0.750`. |
| `v5.1` | Accent/decay vocal phrasing envelope + parabolic peak-refined residual harmonic subtraction + flat sub-F0 envelope + stronger `note_opening` | 7.25 | 0.801 | **0.936** | 12.18 | 89.65% | 96.84% | 57.17 | 13.34 | 9.51 | Shattered `EnvR > 0.80` (`codex` lag dropped `+23.2 -> 0.0 ms`); 6-band bias caught over-aggressive residual cut in `1.5–4 kHz` and `note_opening` darkening on `kaze`. |
| `v5.3` | Calibrated 2-hop alignment + balanced residual crossover + `note_opening` (`1.35 dB/oct`) + `bendLen=0` exact semantics + decoupled legato `POR` vs interior `PIT` + `expa2.ddi` parser + batched `.ddb` reads | **4.35** | **0.802** | **0.934** | 12.27 | 89.35% | **96.86%** | 56.85 | 13.15 | 9.46 | `|Lag| 4.35 ms` (`hatsuyuki_lead +0.0 ms`), `EnvR 0.802`, `MCD 56.85 dB (-1.02 dB vs v4.3)`. |
| **`v6.0` (current)** | **Symmetric Lookahead Legato Portamento (`POR`) + `DSE3.dll` `sub_10048660` Minimum `bendLen >= 8` Onset Inflection + `sub_10012D90` Incoherent Upper-Band OLA Compensation (`2.2–5.5 kHz`) + Open `>4.5 kHz` Residual Crossover** | **5.80** | **0.801** | **0.933** | **11.79** | **91.83%** | **96.85%** | **54.11** | **12.89** | **9.34** | **Historic breakthrough across all 13 tracks**: 4-track **`MCD 54.11 dB (-2.74 dB vs v5.3, -7.95 dB vs v2.2)`** (`hatsuyuki_lead 49.69 dB`!), **`LSD 12.89 dB` (< 13 dB!)**, **`<=50c 91.83% (+2.48%)`**, `kaze_lead` (`IA`) `MCD -3.73 dB`. |

---

## 2. Extended 13-Track Multi-Genre Benchmark (`--suite full`, 1,565.8 s / 26.1 min)

Expanded corpus spanning **7 songs, 13 real VOCALOID3 dry vocal stems** (lead & harmony, ballad, dream-pop, J-rock, wa-rock, `IA` & `IA_ROCKS`). All 13 tracks rendered and judged in **115.37 s (`13.6x` real-time overall including WSL2 `/mnt/d/` I/O)**:

| Case | Lag(ms) | EnvR | LogR | F0med | <=50c | VUV_F1 | MCD(dB) | LSD(dB) | EnvLSD | Stdy/Trns | RTF |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `codex_ia_rocks` | +11.6 | 0.640 | 0.851 | 14.3c | 92.3% | 96.3% | 51.39 | 13.52 | 9.60 | 13.18/14.51 | 4x |
| `hatsuyuki_lead_ia_rocks` | +0.0 | 0.865 | 0.973 | 10.6c | 91.3% | 97.7% | **49.69** | **12.20** | **8.55** | 11.44/14.50 | 7x |
| `hatsuyuki_harm_ia_rocks` | +5.8 | 0.936 | 0.987 | 10.9c | 92.1% | 97.7% | 52.61 | 12.28 | 9.17 | 11.35/15.05 | 13x |
| `kaze_lead_ia` | -5.8 | 0.764 | 0.924 | 11.3c | 91.6% | 95.7% | 62.76 | 13.58 | 10.05 | 12.92/15.55 | 21x |
| `kaze_harm_ia` | -5.8 | 0.846 | 0.968 | 6.6c | 95.0% | 76.2% | 66.30 | 13.01 | 9.66 | 12.34/15.03 | 28x |
| `hanairo_lead_ia_rocks` | -5.8 | 0.819 | 0.954 | 21.1c | 78.7% | 95.7% | 60.07 | 14.54 | 10.35 | 14.31/15.23 | 9x |
| `hanairo_harm_ia_rocks` | +0.0 | 0.848 | 0.971 | 19.1c | 84.7% | 94.7% | 64.06 | 14.68 | 10.79 | 14.17/16.23 | 22x |
| `hibana_lead_ia_rocks` | -5.8 | 0.820 | 0.949 | 19.7c | 84.0% | 94.9% | 58.60 | 14.21 | 10.26 | 14.02/14.78 | 9x |
| `hibana_harm_ia_rocks` | -5.8 | 0.858 | 0.963 | 19.6c | 87.0% | 93.5% | 62.13 | 14.88 | 10.85 | 14.67/15.49 | 16x |
| `natsu_ame_lead_ia_rocks` | +0.0 | 0.756 | 0.893 | 26.0c | 84.0% | 95.0% | 63.29 | 15.76 | 11.27 | 15.80/15.64 | 7x |
| `natsu_ame_harm_ia_rocks` | +11.6 | 0.762 | 0.934 | 9.5c | 96.0% | 50.5% | 72.90 | 15.54 | 12.20 | 15.43/15.89 | 9x |
| `natsu_yoru_lead_ia_rocks` | -5.8 | 0.810 | 0.941 | 18.5c | 78.1% | 97.0% | 54.82 | 14.50 | 9.46 | 13.96/16.12 | 13x |
| `natsu_yoru_harm_ia_rocks` | -5.8 | 0.883 | 0.964 | 19.2c | 78.1% | 96.5% | 61.91 | 15.18 | 10.66 | 14.57/16.99 | 20x |
| **MEAN (13 tracks)** | **5.4\*** | **0.816** | **0.944** | **15.9c** | **87.1%** | **90.9%** | **60.04** | **14.14** | **10.22** | **13.70/15.46** | **13.6x** |

**13-track `v6.0` vs `v5.3` Delta (0 regressions, `--fail-on-regression` PASSED):**
- **`MCD`**: `63.00 -> 60.04 dB` (**`-2.96 dB`** across all 13 tracks!)
- **`LSD`**: `14.57 -> 14.14 dB` (**`-0.43 dB`**), **`EnvLSD`**: `10.39 -> 10.22 dB` (`-0.17 dB`)
- **`F0med`**: `18.32c -> 15.88c` (**`-2.44 cents`**), **`<=50c`**: `83.34% -> 87.15%` (**`+3.81%`**; `hibana` jumped `+9.5..+9.8%`, `hanairo` jumped `+8.2..+8.6%`!)

---

## 3. Verification Suites (`verify_suite.py`, `verify_g2p.py`, `verify_public_corpus.py`)

- **Differential G2P Oracle Parity (`tools/dsp_diff/verify_g2p.py`)**: **`320 / 320 (100.00%)`** exact phoneme parity between clean-room Rust `v3-g2p` and real 32-bit Yamaha `g2pa3_JPN.dll` (`oracle_probe.exe --test-g2p`) across hiragana, katakana, digraphs, specials, and romaji.
- **Public GitHub Community VSQX Corpus (`tools/dsp_diff/verify_public_corpus.py`)**: **`12 / 12 (100%)`** third-party public GitHub `IA` (`BLRGDDR4M3WM2LC6`), `IA_ROCKS` (`BDREB7P2KTWKYDC5`), and full-length VSQ3/VSQ4 songs (up to `2.45 MB` XML, `972` notes, **`45,447` CC points**, rendered at `12–39x` real-time with clip-free headroom and verified voiced F0). Testing the `2.45 MB` real-world VSQ4 project also surfaced and eliminated an `O(N^2)` UTF-8 re-validation bottleneck in `crates/vsqx/src/xml.rs`.
- **Synthetic Acoustic & Live Drop-In DLL Verification (`tools/dsp_diff/verify_suite.py --with-dll`)**: All **14/14** automated invariant checks pass on `v6.0`:

| Check | Measured Result | Invariant Verified |
| :--- | :--- | :--- |
| `pitch_2octave_accuracy` | C3..C5 median `0.14c`, max `0.17c` | Sub-cent tuning accuracy across 2 octaves |
| `ctrl_pit_pbs_bend` | `440.0 Hz -> 493.9 Hz` (`+200.0c`) | Exact `PIT`/`PBS` bend with sparse step-and-hold |
| `vibrato_modulation` | `plain_std = 0.0c`, `vib_std = 35.1c` | Zero pitch drift on plain notes, rich `vexp1` vibrato |
| `note_bend_gesture_scoop` | `onset = -92.4c -> tail = +0.1c` | Smooth `bendDep`/`bendLen` S-curve scoop converging to exact F0 |
| `ctrl_dyn_monotonic_headroom` | `DYN 20/64/115 = -29.6/-22.2/-18.0 dBFS`, peak `0.398` | Monotonic loudness (`11.6 dB` spread) without clipping |
| `ctrl_bri_centroid_shift` | `Δcent = +622 Hz`, `ΔF0 = 0.1c` | High-frequency brightness tilt with invariant F0 |
| `ctrl_ope_centroid_shift` | `Δcent = +242 Hz`, `ΔF0 = 0.0c` | Mouth-opening formant darkening with invariant F0 |
| `ctrl_cle_presence_compensated` | `Δpresence = +1.57 dB`, `\|ΔRMS\| = 0.37 dB` | Energy-compensated `2.2–6.5 kHz` clarity shelf |
| `ctrl_gen_formant_warp_f0_lock` | `Δcent(30->98) = -333 Hz`, `ΔF0 = 0.0c` | Coherent harmonic + residual formant warp with locked F0 |
| `ctrl_bre_highband_breath` | Flatness `0.013 -> 0.079` (`5.88x`), `ΔF0 = 0.0c` | High-band stochastic breathiness without F0 degradation |
| `long_3s_sustain_stability` | `min_rms = -24.0 dB`, `max_hop_jump = 0.32 dB`, `F0_std = 0.02c` | Click-free 3.0 s loop stability with phase decorrelation |
| `consonant_s_onset_contrast` | `s-onset = 5596 Hz` vs `vowel = 2252 Hz` | Unvoiced sibilant pre-onset spectral contrast |
| `dll_dse3_direct_abi` | `rc = 0`, `133,164` WAV bytes | Direct 32-bit Windows `DSE3.dll` 27-export ABI lifecycle |
| `dll_real_yamaha_dscl3_bridge` | `rc = 0`, `E4 +0.0c`, `G4 +0.1c`, `A4 +0.1c` | Live **real Yamaha `DSCL3.dll` -> Rust `DSE3.dll`** synthesis |

---

## 4. Original VOCALOID3 (2011) vs. Clean-Room Optimizations

| Subsystem | Original `DSE3.dll` (2011) | Our Clean-Room Rust Implementation (`v3-dse`) | Why Ours Is Better / Engineering Trade-off |
| :--- | :--- | :--- | :--- |
| **FFT Backend** | `DSE3_DFT.dll` (24.2 MB Intel MKL DFTI DLL, 32-bit x86 only). | Pure Rust radix-2 Cooley-Tukey FFT/IFFT (`crates/dse/src/fft.rs`, ~330 LOC, zero external crates). | **24 MB -> ~3 KB compiled code**, portable to x86/x64/ARM/WASM, bit-exact COLA reconstruction (`max_err < 1e-5`). |
| **Harmonic Oscillator Bank** | Pure frequency-domain 512-pt IFFT OLA (`sub_10012D90` + `sub_1006B7E0`) with quantized hop phase updates. | **Hybrid HNM with Complex-Phasor / Quadratic-Chirp Recurrence** (`accumulate_harmonics_phasor`), initialized with `DSE3`'s cepstral minimum-phase (`compute_min_phase_cepstrum`). | Eliminates 172.27 Hz hop-rate spectral leakage in `100–1000 Hz` (`-2.5 dB` LSD vs pure 512-pt IFFT OLA), achieves `< 1e-10` accuracy vs exact `sin()` with **zero per-sample trig calls** (up to `2.6x` end-to-end render speedup). |
| **Residual Extraction & Loop Decorrelation** | Fixed `FRM2` subtraction + raw ping-pong loop playback. | **Parabolic log-magnitude peak-refined harmonic subtraction** (`±1` bin search in `anal_fft`), **coherent `GEN` residual vocal-tract warping**, and **deterministic >2.5 kHz phase decorrelation** on looped sustain frames. | Cuts un-cancelled `2.5–5.0 kHz` harmonic bleed into inter-harmonic valleys, keeps harmonic and breath formants locked under `GEN` shifts (`-333 Hz` coherent shift), and eliminates periodic loop-turn flanging on 3+ second held vowels (`max_hop_jump = 0.32 dB`). |
| **Spectral Envelope Interpolation** | Piecewise-linear harmonic-peak interpolation (`sub_10012D90`) or 22-Gaussian EpR sum. | **Fritsch-Carlson Monotone Cubic Hermite (PCHIP)** interpolation (`eval_envelope_db`) with flat sub-F0 fundamental preservation + continuous EpR (`RESO_1`/`RESO_2`/`ENV_2`). | `C^1`-smooth formant peaks without spline ringing overshoot; flat sub-F0 extrapolation restored `-4..-7 dB` bass/fundamental warmth on low transpositions. |
| **Pitch-Layer Transitions & Voicebank I/O** | Pairwise EpR morphing + frame-by-frame disk reads. | **Log-frequency bracketing dual pitch-layer dB morphing** (`select_stationary_pair`) + **contiguous single-read `.ddb` frame batching** (`DdbReader::read_frm2_batch`). | Smooth vocal register transitions across pitch layers without heavy EpR re-fitting; eliminates tens of thousands of tiny seeks over WSL2/networked storage. |
| **Articulation, Phrasing & Pitch Gestures** | Full diphone traversal + `sub_10048660` note style expression parameters. | Lookahead **`V -> C` closing `ARTp`** + plosive oral closure + tail-only splice normalization (`[0.85, 1.18]`) + **accent/decay phrasing contour** + `bendDep`/`bendLen`/`risePort`/`fallPort`/`POR` gestures + `vexp1.ved`/`*.aic`/`expa2.ddi` expression parsing. | Pushed 4-track `EnvR` past `0.80` (`0.802`, `13-track mean 0.816`), cut 4-track `|Lag|` to `4.35 ms` (`hatsuyuki_lead +0.0 ms`), and dropped 4-track `MCD` to `56.85 dB` (`-1.02 dB` over `v4.3`). |
| **Drop-in `DSE3.dll` Host Compatibility** | 7.97 MB MSVC9 DLL tied to Win32 registry activation keys (`HKLM\SOFTWARE\VCLDASGN3`). | 1.4 MB clean-room Rust PE32 `DSE3.dll` (`v3-dse-ffi`) implementing all 27 exports, `DSESetVVoiceTable` CompID routing, `out_voice_table` contract, and live 8-byte NRPN streaming (`StreamingSmsEngine`). | Verified live on Windows host directly underneath **real Yamaha `DSCL3.dll`** (`E4 +0.0c`, `G4 +0.1c`, `A4 +0.1c`) with zero registry coupling. |

---

## 5. Next High-Yield Research Directions (Exposed by the 13-Track Judge v2)

1. **Recorded Voicebank Micro-F0 Contour Transfer (`FRM2.f0_hz / unit.mean_f0_hz`)**: Our 13-track Judge v2 revealed a consistent `+17..+28c` signed F0 bias on high-tempo rock stems (`hanairo`, `hibana`, `natsu_ame`, `natsu_yoru`, all with `bendLen = 0`) vs `+5..+11c` on slower ballads. Inspecting time-resolved F0 trajectories showed that original VOCALOID3 preserves the singer's natural micro-pitch attack dip from the recorded `ARTp`/`STAp` `FRM2` frames (~`-15..-25c` on rapid consonant-vowel onsets). Transferring a damped ratio of the recorded unit's relative pitch contour `(frame.f0_hz / unit.mean_f0_hz)` should slash 13-track `F0med` from `18.3c` toward `< 11c` and lift `<=50c` from `83.3%` toward `> 90%`.
2. **Voicebank-Adaptive High-Band Balance for `IA` vs `IA_ROCKS`**: `kaze_lead_ia` (`IA`) shows `-4 dB` above 7.5 kHz compared to `IA_ROCKS` (`~0 dB`), largely due to `IA`'s softer upper harmonics and higher recorded breath-to-harmonic ratio. Calibrating residual-to-harmonic crossover against per-frame `SND` vs `FRM2` energy ratio will bring `IA` `MCD` down toward `IA_ROCKS` (`~53–56 dB`).
### `v6.1` Acoustic Fidelity Breakthrough (Harmonic-Order OLA Decoherence, Glottal-Adduction Residual, `V -> Sil` Closure & Calibrated `DYN`)

Forensic STFT peak-vs-valley (`P90` vs `P15`) and 40-band Mel-Cepstral attribution on `v6.0` exposed four distinct physical gaps vs. original `DSE3.dll`:
1. **Brickwall `<750 Hz` residual cut (`P15` valleys `-6..-14 dB` too deep)**: Removing the `750 Hz` zeroing in favor of a subtle `0.08` chest/glottal breath floor (`80..650 Hz`) ramping smoothly to `0.58` across `1..3.5 kHz` eliminated empty inter-harmonic valleys without introducing recorded-F0 bleed.
2. **Harmonic-order (`k >= 4`) `DSE3.dll` OLA decoherence (`sub_10012D90`)**: Regressing `2.5–5 kHz` peak errors by `F0` revealed monotonic excess (`+4.8 dB` at `F0 = 250 Hz` where `k = 10..20` vs. `+1.5 dB` at `F0 = 520 Hz` where `k = 5..9`). Modeling order-scaled OLA attenuation (`-1.6..-6.6 dB` centered at `3150 Hz`), `k >= 4` micro-phase dispersion (`±0.36π/hop`), and `<500 Hz` fundamental warmth (`+1.6 dB`) collapsed `c2` mel-cepstral bias across all tracks.
3. **Glottal adduction `DYN` scaling & `V -> Sil` phrase-ending closure**: Scaling voiced residual with `dyn_gain^0.42` prevented excess high-band breathiness on high-`DYN` passages (`codex`), while loading authentic `ARTp(vowel -> "Sil")` closing units + calibrated `DYN` effort (`(dyn/64)^0.65`) fixed `+8.6..+13.2 dB` phrase-offset loudness overshoot and boosted `EnvR` across all 13 tracks.
4. **Multi-phoneme / coda parsing & `CLE` high-shelf (`2400 Hz`)**: Added 3+ phoneme cluster/coda parsing (`k a N\`) and aligned `CLE` to lift `2.5–12 kHz` clarity without muddying `2–3 kHz`.

**Verified `v6.1` Generalization (`--fail-on-regression` passed, zero overfitting):**
- **4-Track Core**: `MCD` **`54.11 -> 51.15 dB (-2.96 dB)`** (`hatsuyuki_lead = 46.54 dB`, `hatsuyuki_harm = 49.58 dB`, `kaze_lead = 57.38 dB` `-5.38 dB`), `LSD` **`12.89 -> 12.53 dB (-0.37 dB)`** (`Steady LSD = 11.88 dB`, `hatsuyuki_lead = 11.82 dB`), `EnvLSD` **`9.34 -> 9.18 dB`**, `EnvR` **`0.801 -> 0.815`**, `V/UV F1` **`97.03%`**, `<=50c` **`91.96%`**, **`15.6x RT`**.
- **13-Track Full (`1,565.6 s` / 26.1 min across 7 songs)**: `MCD` **`60.04 -> 56.01 dB (-4.03 dB)`**, `LSD` **`14.14 -> 13.64 dB (-0.50 dB)`**, `EnvLSD` **`10.22 -> 10.00 dB (-0.22 dB)`**, `EnvR` **`0.816 -> 0.831`**, `LogEnvR` **`0.944 -> 0.950`**, `V/UV F1` **`90.87 -> 91.32%`**, **`18.4x RT`**.
- **Full-Song Real Yamaha `DSCL3.dll -> Rust DSE3.dll` Drop-In (`StreamingSmsEngine` at `v6.1` parity)**:
  - `codex` (16.72s, 104 NRPN events): `MCD = 51.90 dB`, `LSD = 13.25 dB`, `EnvLSD = 9.37 dB`, `V/UV F1 = 96.0%`, `<=50c = 89.8%`.
  - `hatsuyuki_lead` (29.24s, 56 NRPN events): `MCD = 49.57 dB`, `LSD = 12.14 dB`, `EnvLSD = 8.79 dB`, `V/UV F1 = 96.6%`, `<=50c = 92.6%` (`<=25c = 85.1%`).

3. **Remaining Frontier (`TMM` Per-Phoneme Timbre Model)**: Even with `hatsuyuki_lead` already below `47 dB` MCD (`46.54 dB`), `kaze_lead` (`IA` voicebank) sits at `57.38 dB` MCD (`45.14 dB` unbiased) primarily because Yamaha's binary `TMM` (60-chunk per-phoneme timbre model inside `.ddi`) shifts formant slopes dynamically per phoneme and `DYN`/`CLE` state. Decoding `TMM` weights from `.ddi` is the next frontier for pushing 4-track mean MCD below `48 dB`.

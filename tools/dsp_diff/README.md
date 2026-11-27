# DSP Differential Verification Lab (`tools/dsp_diff/`)

Quantitative verification tools (`numpy` + `scipy`) for judging our clean-room Rust
synthesis output against original VOCALOID3 Editor dry vocal stems.

## Single-Track Comparator (`compare_wav.py`)

```bash
python3 tools/dsp_diff/compare_wav.py --auto-align reference.wav candidate.wav
```

Metrics reported:
- **Timing**: Envelope cross-correlation at 0 ms and optimal lag (ms / 256-sample hops)
- **Pitch & Voicing**: F0 median/mean error (cents), `<= 50 cents` hit rate (%), Voiced/Unvoiced (V/UV) decision F1 (%)
- **Timbre**: Mel-Cepstral Distortion (MCD, dB over MFCC 1..13), STFT Log-Spectral Distance (LSD, dB overall and across `100-1k`, `1k-4k`, `4k-10k Hz`), and spectral centroid delta (Hz)

## Multi-Song Quantitative Judge (`benchmark_suite.py`)

Runs the full local dry-stem corpus (spanning `IA` and `IA_ROCKS` lead + harmony tracks)
and compares against a saved baseline JSON:

```bash
python3 tools/dsp_diff/benchmark_suite.py --save-json build/bench/baseline.json
python3 tools/dsp_diff/benchmark_suite.py --baseline build/bench/baseline.json
```

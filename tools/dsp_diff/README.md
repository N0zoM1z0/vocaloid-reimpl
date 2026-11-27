# DSP Differential Verification Lab (`tools/dsp_diff/`)

Python utilities (`numpy` + `scipy`) for measuring how closely our clean-room Rust
synthesis output matches reference WAV audio produced by the original VOCALOID3
engine.

## Usage

```bash
python3 tools/dsp_diff/compare_wav.py reference.wav candidate.wav
```

Metrics reported:
- Sample rate, channel count, duration delta
- Peak & RMS dBFS for both files
- Time-domain SNR (dB) on the overlapping window
- Mean STFT Log-Spectral Distance (LSD, dB) — robust to small phase offsets during
  early frequency-domain engine bring-up

#!/usr/bin/env python3
"""Compare a reference WAV against a candidate WAV in time and STFT domains."""

import argparse
import sys
import numpy as np
from scipy.io import wavfile
from scipy.signal import stft


def to_mono_float(data: np.ndarray) -> np.ndarray:
    if data.dtype == np.int16:
        x = data.astype(np.float64) / 32768.0
    elif data.dtype == np.int32:
        x = data.astype(np.float64) / 2147483648.0
    else:
        x = data.astype(np.float64)
    if x.ndim == 2:
        x = x.mean(axis=1)
    return x


def dbfs(val: float) -> float:
    return 20.0 * np.log10(max(val, 1e-12))


def compute_lsd(ref: np.ndarray, cand: np.ndarray, sr: int) -> float:
    _, _, z_ref = stft(ref, fs=sr, nperseg=1024, noverlap=768)
    _, _, z_cand = stft(cand, fs=sr, nperseg=1024, noverlap=768)
    eps = 1e-8
    mag_ref = 20.0 * np.log10(np.abs(z_ref) + eps)
    mag_cand = 20.0 * np.log10(np.abs(z_cand) + eps)
    diff_sq = (mag_ref - mag_cand) ** 2
    return float(np.mean(np.sqrt(np.mean(diff_sq, axis=0))))


def main() -> int:
    parser = argparse.ArgumentParser(description="Differential WAV comparator")
    parser.add_argument("reference", help="Reference WAV (original VOCALOID3 output)")
    parser.add_argument("candidate", help="Candidate WAV (reimpl output)")
    args = parser.parse_args()

    sr_ref, raw_ref = wavfile.read(args.reference)
    sr_cand, raw_cand = wavfile.read(args.candidate)

    ref = to_mono_float(raw_ref)
    cand = to_mono_float(raw_cand)

    print(f"Reference : sr={sr_ref} Hz, samples={len(ref)} ({len(ref)/sr_ref:.3f}s)")
    print(f"Candidate : sr={sr_cand} Hz, samples={len(cand)} ({len(cand)/sr_cand:.3f}s)")
    if sr_ref != sr_cand:
        print("ERROR: sample rate mismatch", file=sys.stderr)
        return 1

    n = min(len(ref), len(cand))
    if n == 0:
        print("ERROR: empty audio", file=sys.stderr)
        return 1

    ref_s = ref[:n]
    cand_s = cand[:n]

    ref_rms = float(np.sqrt(np.mean(ref_s**2)))
    cand_rms = float(np.sqrt(np.mean(cand_s**2)))
    ref_peak = float(np.max(np.abs(ref_s)))
    cand_peak = float(np.max(np.abs(cand_s)))

    err = ref_s - cand_s
    sig_pow = float(np.mean(ref_s**2)) + 1e-12
    err_pow = float(np.mean(err**2)) + 1e-12
    snr_db = 10.0 * np.log10(sig_pow / err_pow)
    lsd_db = compute_lsd(ref_s, cand_s, sr_ref)

    print(f"Ref peak/RMS  : {dbfs(ref_peak):.2f} dBFS / {dbfs(ref_rms):.2f} dBFS")
    print(f"Cand peak/RMS : {dbfs(cand_peak):.2f} dBFS / {dbfs(cand_rms):.2f} dBFS")
    print(f"Overlap len   : {n} samples (delta={len(cand) - len(ref):+d} samples)")
    print(f"Time-dom SNR  : {snr_db:.2f} dB")
    print(f"STFT LSD      : {lsd_db:.2f} dB (lower is closer)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

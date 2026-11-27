#!/usr/bin/env python3
"""Quantitative differential verifier comparing original VOCALOID3 WAV vs reimpl WAV.

Reports:
  - Duration, peak/RMS dBFS, and active audio window
  - Envelope cross-correlation & optimal timing lag (ms)
  - Voiced F0 pitch tracking error (median & mean cents, within-50c hit rate)
  - Voiced-region STFT Log-Spectral Distance (LSD, dB) overall and per formant band
"""

import argparse
import sys
import numpy as np
from scipy.io import wavfile
from scipy.signal import correlate, stft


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


def frame_rms_env(x: np.ndarray, hop: int = 256) -> np.ndarray:
    n_frames = len(x) // hop
    if n_frames == 0:
        return np.zeros(1)
    blocks = x[: n_frames * hop].reshape(n_frames, hop)
    return np.sqrt(np.mean(blocks**2, axis=1))


def estimate_f0_track(x: np.ndarray, sr: int, hop: int = 512, win: int = 2048) -> np.ndarray:
    """Simple autocorrelation F0 estimator (80..1100 Hz) for quantitative pitch diffing."""
    min_lag = int(sr / 1100.0)
    max_lag = int(sr / 80.0)
    n_frames = max(0, (len(x) - win) // hop + 1)
    f0 = np.zeros(n_frames, dtype=np.float64)
    hann = np.hanning(win)
    for i in range(n_frames):
        seg = x[i * hop : i * hop + win]
        rms = np.sqrt(np.mean(seg**2))
        if rms < 0.006:
            continue
        seg = (seg - np.mean(seg)) * hann
        ac = np.correlate(seg, seg, mode="full")[win - 1 :]
        if ac[0] <= 1e-12:
            continue
        ac /= ac[0]
        sub = ac[min_lag : min(max_lag, len(ac))]
        if len(sub) == 0:
            continue
        best_idx = int(np.argmax(sub))
        if sub[best_idx] < 0.35:
            continue
        lag = min_lag + best_idx
        # Parabolic interpolation around peak
        if 1 <= lag < len(ac) - 1:
            y0, y1, y2 = ac[lag - 1], ac[lag], ac[lag + 1]
            denom = y0 - 2.0 * y1 + y2
            if abs(denom) > 1e-12:
                lag = lag + 0.5 * (y0 - y2) / denom
        f0[i] = sr / lag
    return f0


def compute_band_lsd(
    ref: np.ndarray, cand: np.ndarray, sr: int
) -> tuple[float, float, float, float]:
    """Compute mean STFT LSD (dB) on RMS-normalized active frames overall and by band."""
    # RMS-normalize both signals so LSD measures spectral shape/timbre rather than gain offset.
    ref_n = ref / (np.sqrt(np.mean(ref**2)) + 1e-12)
    cand_n = cand / (np.sqrt(np.mean(cand**2)) + 1e-12)

    freqs, _, z_ref = stft(ref_n, fs=sr, nperseg=1024, noverlap=768)
    _, _, z_cand = stft(cand_n, fs=sr, nperseg=1024, noverlap=768)

    # Select frames where reference has meaningful energy
    frame_pow = np.mean(np.abs(z_ref) ** 2, axis=0)
    active = frame_pow > (np.max(frame_pow) * 1e-4)
    if not np.any(active):
        return (99.0, 99.0, 99.0, 99.0)

    eps = 1e-5
    m_ref = 20.0 * np.log10(np.abs(z_ref[:, active]) + eps)
    m_cand = 20.0 * np.log10(np.abs(z_cand[:, active]) + eps)
    diff_sq = (m_ref - m_cand) ** 2

    def band_lsd(f_lo: float, f_hi: float) -> float:
        mask = (freqs >= f_lo) & (freqs <= f_hi)
        return float(np.mean(np.sqrt(np.mean(diff_sq[mask, :], axis=0))))

    return (
        band_lsd(80.0, 12000.0),
        band_lsd(100.0, 1000.0),
        band_lsd(1000.0, 4000.0),
        band_lsd(4000.0, 10000.0),
    )


def main() -> int:
    parser = argparse.ArgumentParser(description="Quantitative VOCALOID WAV comparator")
    parser.add_argument("reference", help="Reference WAV (original VOCALOID3 output)")
    parser.add_argument("candidate", help="Candidate WAV (reimpl output)")
    parser.add_argument(
        "--auto-align",
        action="store_true",
        help="Also report metrics after shifting candidate by optimal lag",
    )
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

    # Envelope lag analysis
    hop = 256
    e_ref = frame_rms_env(ref, hop)
    e_cand = frame_rms_env(cand, hop)
    e_ref_z = e_ref - np.mean(e_ref)
    e_cand_z = e_cand - np.mean(e_cand)
    cc = correlate(e_cand_z, e_ref_z, mode="full")
    lags = np.arange(-(len(e_ref_z) - 1), len(e_cand_z))
    best_i = int(np.argmax(cc))
    best_lag_hops = int(lags[best_i])
    best_lag_ms = best_lag_hops * hop * 1000.0 / sr_ref
    norm_denom = (np.linalg.norm(e_ref_z) * np.linalg.norm(e_cand_z)) + 1e-12
    best_corr = float(cc[best_i] / norm_denom)

    # Zero-lag correlation
    n_env = min(len(e_ref_z), len(e_cand_z))
    zero_corr = float(
        np.dot(e_ref_z[:n_env], e_cand_z[:n_env])
        / ((np.linalg.norm(e_ref_z[:n_env]) * np.linalg.norm(e_cand_z[:n_env])) + 1e-12)
    )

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

    print(f"Ref peak/RMS   : {dbfs(ref_peak):.2f} dBFS / {dbfs(ref_rms):.2f} dBFS")
    print(f"Cand peak/RMS  : {dbfs(cand_peak):.2f} dBFS / {dbfs(cand_rms):.2f} dBFS")
    print(f"Env corr (0ms) : {zero_corr:.4f}")
    print(f"Best lag       : {best_lag_ms:+.1f} ms ({best_lag_hops:+d} hops) -> env corr={best_corr:.4f}")

    def report_block(label: str, r: np.ndarray, c: np.ndarray) -> None:
        m = min(len(r), len(c))
        r, c = r[:m], c[:m]
        lsd_all, lsd_lo, lsd_mid, lsd_hi = compute_band_lsd(r, c, sr_ref)
        f0_r = estimate_f0_track(r, sr_ref)
        f0_c = estimate_f0_track(c, sr_ref)
        k = min(len(f0_r), len(f0_c))
        both = (f0_r[:k] > 0) & (f0_c[:k] > 0)
        voiced_ref = int(np.sum(f0_r[:k] > 0))
        voiced_both = int(np.sum(both))
        if voiced_both > 0:
            cents = np.abs(1200.0 * np.log2(f0_c[:k][both] / f0_r[:k][both]))
            med_c = float(np.median(cents))
            mean_c = float(np.mean(cents))
            hit50 = float(np.mean(cents <= 50.0) * 100.0)
        else:
            med_c, mean_c, hit50 = 999.0, 999.0, 0.0
        print(f"--- {label} ---")
        print(
            f"  F0 overlap   : {voiced_both}/{voiced_ref} voiced frames | "
            f"median={med_c:.1f} cents, mean={mean_c:.1f} cents, <=50c={hit50:.1f}%"
        )
        print(
            f"  STFT LSD     : overall={lsd_all:.2f} dB "
            f"(100-1k={lsd_lo:.2f}, 1k-4k={lsd_mid:.2f}, 4k-10k={lsd_hi:.2f})"
        )

    report_block("Zero-lag metrics", ref_s, cand_s)

    if args.auto_align and best_lag_hops != 0:
        shift = best_lag_hops * hop
        if shift > 0:
            r_al, c_al = ref, cand[shift:]
        else:
            r_al, c_al = ref[-shift:], cand
        report_block(f"Lag-aligned ({best_lag_ms:+.1f} ms)", r_al, c_al)

    return 0


if __name__ == "__main__":
    raise SystemExit(main())

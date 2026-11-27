#!/usr/bin/env python3
"""Quantitative differential verifier comparing original VOCALOID3 WAV vs reimpl WAV.

Metrics reported (human-readable and optional --json):
  1. Duration, peak/RMS dBFS
  2. Timing lag (ms & hops) and zero-lag / aligned envelope correlation
  3. Voiced F0 pitch error (median & mean cents, <=50c hit rate %)
  4. Voiced/Unvoiced (V/UV) decision F1 (%)
  5. Voiced-region STFT Log-Spectral Distance (LSD, dB) overall + 3 formant bands
  6. Mel-Cepstral Distortion (MCD, dB) over MFCC 1..13 (standard SVS timbre metric)
  7. Spectral centroid delta (Hz) on voiced regions (brightness balance)
"""

import argparse
import json
import sys
import numpy as np
from scipy.fft import dct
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
    """Autocorrelation F0 tracker (80..1100 Hz) with parabolic peak refinement."""
    min_lag = int(sr / 1100.0)
    max_lag = int(sr / 80.0)
    n_frames = max(0, (len(x) - win) // hop + 1)
    f0 = np.zeros(n_frames, dtype=np.float64)
    hann = np.hanning(win)
    # Use adaptive RMS threshold relative to global RMS so quiet stems (e.g. -30 dBFS) track cleanly
    global_rms = float(np.sqrt(np.mean(x**2))) + 1e-12
    rms_thr = max(0.002, global_rms * 0.12)
    for i in range(n_frames):
        seg = x[i * hop : i * hop + win]
        rms = np.sqrt(np.mean(seg**2))
        if rms < rms_thr:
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
        if 1 <= lag < len(ac) - 1:
            y0, y1, y2 = ac[lag - 1], ac[lag], ac[lag + 1]
            denom = y0 - 2.0 * y1 + y2
            if abs(denom) > 1e-12:
                lag = lag + 0.5 * (y0 - y2) / denom
        f0[i] = sr / lag
    return f0


def mel_filterbank(sr: int, n_fft: int, n_mels: int = 40, fmin: float = 80.0, fmax: float = 12000.0) -> np.ndarray:
    def hz_to_mel(hz: float) -> float:
        return 2595.0 * np.log10(1.0 + hz / 700.0)

    def mel_to_hz(mel: float) -> float:
        return 700.0 * (10.0 ** (mel / 2595.0) - 1.0)

    mel_pts = np.linspace(hz_to_mel(fmin), hz_to_mel(min(fmax, sr / 2.0)), n_mels + 2)
    hz_pts = np.array([mel_to_hz(m) for m in mel_pts])
    bins = np.floor((n_fft + 1) * hz_pts / sr).astype(int)
    fb = np.zeros((n_mels, n_fft // 2 + 1), dtype=np.float64)
    for m in range(1, n_mels + 1):
        b_l, b_c, b_r = bins[m - 1], bins[m], bins[m + 1]
        if b_c > b_l:
            for k in range(b_l, b_c):
                fb[m - 1, k] = (k - b_l) / (b_c - b_l)
        if b_r > b_c:
            for k in range(b_c, b_r):
                fb[m - 1, k] = (b_r - k) / (b_r - b_c)
    return fb


def compute_spectral_metrics(ref: np.ndarray, cand: np.ndarray, sr: int) -> dict:
    ref_n = ref / (np.sqrt(np.mean(ref**2)) + 1e-12)
    cand_n = cand / (np.sqrt(np.mean(cand**2)) + 1e-12)

    n_fft = 1024
    freqs, _, z_ref = stft(ref_n, fs=sr, nperseg=n_fft, noverlap=768)
    _, _, z_cand = stft(cand_n, fs=sr, nperseg=n_fft, noverlap=768)

    mag_ref = np.abs(z_ref)
    mag_cand = np.abs(z_cand)
    frame_pow = np.mean(mag_ref**2, axis=0)
    active = frame_pow > (np.max(frame_pow) * 1e-4)
    if not np.any(active):
        return {
            "lsd_all": 99.0,
            "lsd_100_1k": 99.0,
            "lsd_1k_4k": 99.0,
            "lsd_4k_10k": 99.0,
            "mcd_db": 99.0,
            "centroid_ref_hz": 0.0,
            "centroid_cand_hz": 0.0,
            "centroid_delta_hz": 0.0,
        }

    eps = 1e-5
    db_ref = 20.0 * np.log10(mag_ref[:, active] + eps)
    db_cand = 20.0 * np.log10(mag_cand[:, active] + eps)
    diff_sq = (db_ref - db_cand) ** 2

    def band_lsd(f_lo: float, f_hi: float) -> float:
        mask = (freqs >= f_lo) & (freqs <= f_hi)
        return float(np.mean(np.sqrt(np.mean(diff_sq[mask, :], axis=0))))

    # Mel-Cepstral Distortion (MCD, dB) over cepstral coefficients 1..13 (excluding C0 gain)
    fb = mel_filterbank(sr, n_fft, n_mels=40, fmin=80.0, fmax=12000.0)
    mel_ref = np.log(fb @ (mag_ref[:, active] ** 2) + 1e-10)
    mel_cand = np.log(fb @ (mag_cand[:, active] ** 2) + 1e-10)
    mfcc_ref = dct(mel_ref, type=2, axis=0, norm="ortho")[1:14, :]
    mfcc_cand = dct(mel_cand, type=2, axis=0, norm="ortho")[1:14, :]
    mcd_const = (10.0 * np.sqrt(2.0)) / np.log(10.0)
    mcd_db = float(np.mean(mcd_const * np.sqrt(np.sum((mfcc_ref - mfcc_cand) ** 2, axis=0))))

    # Mean spectral centroid on active frames (80..12000 Hz)
    mask_c = (freqs >= 80.0) & (freqs <= 12000.0)
    fc = freqs[mask_c, None]
    mr = mag_ref[mask_c, :][:, active]
    mc = mag_cand[mask_c, :][:, active]
    cent_ref = float(np.mean(np.sum(fc * mr, axis=0) / (np.sum(mr, axis=0) + 1e-12)))
    cent_cand = float(np.mean(np.sum(fc * mc, axis=0) / (np.sum(mc, axis=0) + 1e-12)))

    return {
        "lsd_all": round(band_lsd(80.0, 12000.0), 3),
        "lsd_100_1k": round(band_lsd(100.0, 1000.0), 3),
        "lsd_1k_4k": round(band_lsd(1000.0, 4000.0), 3),
        "lsd_4k_10k": round(band_lsd(4000.0, 10000.0), 3),
        "mcd_db": round(mcd_db, 3),
        "centroid_ref_hz": round(cent_ref, 1),
        "centroid_cand_hz": round(cent_cand, 1),
        "centroid_delta_hz": round(cent_cand - cent_ref, 1),
    }


def evaluate_pair(ref: np.ndarray, cand: np.ndarray, sr: int) -> dict:
    m = min(len(ref), len(cand))
    r, c = ref[:m], cand[:m]
    spec = compute_spectral_metrics(r, c, sr)

    f0_r = estimate_f0_track(r, sr)
    f0_c = estimate_f0_track(c, sr)
    k = min(len(f0_r), len(f0_c))
    vr = f0_r[:k] > 0
    vc = f0_c[:k] > 0
    both = vr & vc

    tp = int(np.sum(both))
    fp = int(np.sum(~vr & vc))
    fn = int(np.sum(vr & ~vc))
    vuv_f1 = (2.0 * tp / (2.0 * tp + fp + fn) * 100.0) if (2 * tp + fp + fn) > 0 else 0.0

    if tp > 0:
        cents = np.abs(1200.0 * np.log2(f0_c[:k][both] / f0_r[:k][both]))
        med_c = float(np.median(cents))
        mean_c = float(np.mean(cents))
        hit50 = float(np.mean(cents <= 50.0) * 100.0)
    else:
        med_c, mean_c, hit50 = 999.0, 999.0, 0.0

    return {
        "voiced_both": tp,
        "voiced_ref": int(np.sum(vr)),
        "vuv_f1_pct": round(vuv_f1, 2),
        "f0_median_cents": round(med_c, 2),
        "f0_mean_cents": round(mean_c, 2),
        "f0_within_50c_pct": round(hit50, 2),
        **spec,
    }


def compare_files(ref_path: str, cand_path: str, auto_align: bool = False) -> dict:
    sr_ref, raw_ref = wavfile.read(ref_path)
    sr_cand, raw_cand = wavfile.read(cand_path)
    if sr_ref != sr_cand:
        raise ValueError(f"sample rate mismatch: {sr_ref} vs {sr_cand}")

    ref = to_mono_float(raw_ref)
    cand = to_mono_float(raw_cand)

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

    n_env = min(len(e_ref_z), len(e_cand_z))
    zero_corr = float(
        np.dot(e_ref_z[:n_env], e_cand_z[:n_env])
        / ((np.linalg.norm(e_ref_z[:n_env]) * np.linalg.norm(e_cand_z[:n_env])) + 1e-12)
    )

    n = min(len(ref), len(cand))
    ref_s, cand_s = ref[:n], cand[:n]

    result = {
        "sample_rate": sr_ref,
        "ref_dur_s": round(len(ref) / sr_ref, 3),
        "cand_dur_s": round(len(cand) / sr_cand, 3),
        "ref_peak_dbfs": round(dbfs(float(np.max(np.abs(ref_s)))), 2),
        "ref_rms_dbfs": round(dbfs(float(np.sqrt(np.mean(ref_s**2)))), 2),
        "cand_peak_dbfs": round(dbfs(float(np.max(np.abs(cand_s)))), 2),
        "cand_rms_dbfs": round(dbfs(float(np.sqrt(np.mean(cand_s**2)))), 2),
        "env_corr_zero_lag": round(zero_corr, 4),
        "best_lag_ms": round(best_lag_ms, 2),
        "best_lag_hops": best_lag_hops,
        "env_corr_best_lag": round(best_corr, 4),
        "zero_lag": evaluate_pair(ref_s, cand_s, sr_ref),
    }

    if auto_align and best_lag_hops != 0:
        shift = best_lag_hops * hop
        r_al, c_al = (ref, cand[shift:]) if shift > 0 else (ref[-shift:], cand)
        result["aligned"] = evaluate_pair(r_al, c_al, sr_ref)

    return result


def print_report(res: dict) -> None:
    print(f"Reference  : sr={res['sample_rate']} Hz, dur={res['ref_dur_s']:.3f}s, peak={res['ref_peak_dbfs']:.2f} dBFS, rms={res['ref_rms_dbfs']:.2f} dBFS")
    print(f"Candidate  : sr={res['sample_rate']} Hz, dur={res['cand_dur_s']:.3f}s, peak={res['cand_peak_dbfs']:.2f} dBFS, rms={res['cand_rms_dbfs']:.2f} dBFS")
    print(f"Timing     : env_corr(0ms)={res['env_corr_zero_lag']:.4f} | best_lag={res['best_lag_ms']:+.1f} ms ({res['best_lag_hops']:+d} hops, corr={res['env_corr_best_lag']:.4f})")
    for key, label in [("zero_lag", "Zero-lag"), ("aligned", f"Lag-aligned ({res['best_lag_ms']:+.1f} ms)")]:
        if key not in res:
            continue
        m = res[key]
        print(f"--- {label} ---")
        print(
            f"  Pitch/VUV : F0 median={m['f0_median_cents']:.1f}c, mean={m['f0_mean_cents']:.1f}c, "
            f"<=50c={m['f0_within_50c_pct']:.1f}% | V/UV F1={m['vuv_f1_pct']:.1f}% ({m['voiced_both']}/{m['voiced_ref']})"
        )
        print(
            f"  Timbre    : MCD={m['mcd_db']:.2f} dB | LSD={m['lsd_all']:.2f} dB "
            f"(100-1k={m['lsd_100_1k']:.2f}, 1k-4k={m['lsd_1k_4k']:.2f}, 4k-10k={m['lsd_4k_10k']:.2f}) | "
            f"centroid={m['centroid_cand_hz']:.0f}Hz (ref {m['centroid_ref_hz']:.0f}Hz, {m['centroid_delta_hz']:+.0f}Hz)"
        )


def main() -> int:
    parser = argparse.ArgumentParser(description="Quantitative VOCALOID WAV comparator")
    parser.add_argument("reference", help="Reference WAV (original VOCALOID3 output)")
    parser.add_argument("candidate", help="Candidate WAV (reimpl output)")
    parser.add_argument("--auto-align", action="store_true", help="Also report lag-aligned metrics")
    parser.add_argument("--json", action="store_true", help="Emit JSON metrics")
    args = parser.parse_args()

    res = compare_files(args.reference, args.candidate, auto_align=args.auto_align)
    if args.json:
        print(json.dumps(res, indent=2))
    else:
        print_report(res)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

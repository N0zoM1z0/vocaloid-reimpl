#!/usr/bin/env python3
"""Quantitative differential verifier (Judge v2) comparing original VOCALOID3 WAV vs reimpl WAV.

Metrics reported (human-readable and optional --json):
  1. Duration, peak/RMS dBFS, and active dynamic range (P95 - P20 dB)
  2. Timing lag (ms & hops), zero-lag linear & log-dB envelope correlation
  3. Voiced F0 pitch error (median, mean, P90 cents; <=25c and <=50c hit rates %)
  4. Voiced/Unvoiced (V/UV) decision F1 (%)
  5. Voiced-region STFT Log-Spectral Distance (LSD, dB):
       - Overall + 3 formant bands (100-1k, 1k-4k, 4k-10k)
       - Smoothed spectral-envelope LSD (~300 Hz bandwidth, pure vocal-tract timbre)
       - Steady-state vs. Transient LSD (split at P75 spectral flux)
       - Signed 6-band spectral bias (cand - ref dB: 100-400, 400-1k, 1k-2.5k, 2.5k-5k, 5k-10k, 10k-18k)
  6. Mel-Cepstral Distortion (MCD, dB) over MFCC 1..13 (both power-log legacy `mcd_db` and standard `mcd_std_db`)
  7. Spectral centroid delta (Hz) on voiced regions (brightness balance)
"""

import argparse
import json
import numpy as np
from scipy.fft import dct
from scipy.io import wavfile
from scipy.ndimage import uniform_filter1d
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
    """Fast vectorized FFT autocorrelation F0 tracker (80..1100 Hz) with parabolic refinement."""
    min_lag = int(sr / 1100.0)
    max_lag = int(sr / 80.0)
    n_frames = max(0, (len(x) - win) // hop + 1)
    if n_frames == 0:
        return np.zeros(0, dtype=np.float64)

    # Zero-copy strided frame matrix: shape (n_frames, win)
    stride = x.strides[0]
    frames = np.lib.stride_tricks.as_strided(
        x, shape=(n_frames, win), strides=(hop * stride, stride)
    )
    rms = np.sqrt(np.mean(frames * frames, axis=1))
    global_rms = float(np.sqrt(np.mean(x * x))) + 1e-12
    rms_thr = max(0.002, global_rms * 0.12)
    active_idx = np.nonzero(rms >= rms_thr)[0]

    f0 = np.zeros(n_frames, dtype=np.float64)
    if len(active_idx) == 0:
        return f0

    hann = np.hanning(win)
    n_fft = 1 << (2 * win - 1).bit_length()  # 4096 for win=2048 -> linear autocorrelation
    hi_lag = min(max_lag, win)

    # Process in chunks to keep memory compact even on 5-minute stems.
    chunk_sz = 2048
    for c0 in range(0, len(active_idx), chunk_sz):
        idxs = active_idx[c0 : c0 + chunk_sz]
        segs = frames[idxs]
        segs = (segs - np.mean(segs, axis=1, keepdims=True)) * hann[None, :]
        spec = np.fft.rfft(segs, n=n_fft, axis=1)
        ac = np.fft.irfft(spec.real * spec.real + spec.imag * spec.imag, n=n_fft, axis=1)[:, :win]
        ac0 = ac[:, 0]
        valid0 = ac0 > 1e-12
        if not np.any(valid0):
            continue
        ac = ac[valid0] / ac0[valid0, None]
        idxs_v = idxs[valid0]

        sub = ac[:, min_lag:hi_lag]
        if sub.shape[1] == 0:
            continue
        best_rel = np.argmax(sub, axis=1)
        best_val = sub[np.arange(len(best_rel)), best_rel]
        voiced = best_val >= 0.35
        if not np.any(voiced):
            continue

        lags = (min_lag + best_rel[voiced]).astype(np.float64)
        ac_v = ac[voiced]
        li = lags.astype(int)
        can_refine = (li >= 1) & (li < win - 1)
        if np.any(can_refine):
            rows = np.nonzero(can_refine)[0]
            l_ref = li[can_refine]
            y0 = ac_v[rows, l_ref - 1]
            y1 = ac_v[rows, l_ref]
            y2 = ac_v[rows, l_ref + 1]
            denom = y0 - 2.0 * y1 + y2
            ok = np.abs(denom) > 1e-12
            lags[rows[ok]] += 0.5 * (y0[ok] - y2[ok]) / denom[ok]

        f0[idxs_v[voiced]] = sr / lags

    return f0


def mel_filterbank(
    sr: int, n_fft: int, n_mels: int = 40, fmin: float = 80.0, fmax: float = 12000.0
) -> np.ndarray:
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
            "env_lsd_db": 99.0,
            "lsd_steady_db": 99.0,
            "lsd_transient_db": 99.0,
            "band_bias_db": {
                "100_400": 0.0,
                "400_1k": 0.0,
                "1k_2k5": 0.0,
                "2k5_5k": 0.0,
                "5k_10k": 0.0,
                "10k_18k": 0.0,
            },
            "mcd_db": 99.0,
            "mcd_std_db": 99.0,
            "centroid_ref_hz": 0.0,
            "centroid_cand_hz": 0.0,
            "centroid_delta_hz": 0.0,
        }

    eps = 1e-5
    db_ref = 20.0 * np.log10(mag_ref[:, active] + eps)
    db_cand = 20.0 * np.log10(mag_cand[:, active] + eps)
    diff = db_cand - db_ref
    diff_sq = diff**2

    def band_lsd(f_lo: float, f_hi: float) -> float:
        mask = (freqs >= f_lo) & (freqs <= f_hi)
        return float(np.mean(np.sqrt(np.mean(diff_sq[mask, :], axis=0))))

    # Smoothed spectral-envelope LSD (~300 Hz bandwidth: 7 bins at 43.07 Hz/bin).
    env_ref = uniform_filter1d(db_ref, size=7, axis=0, mode="nearest")
    env_cand = uniform_filter1d(db_cand, size=7, axis=0, mode="nearest")
    mask_all = (freqs >= 80.0) & (freqs <= 12000.0)
    env_lsd = float(np.mean(np.sqrt(np.mean((env_cand[mask_all, :] - env_ref[mask_all, :]) ** 2, axis=0))))

    # Steady-state vs. transient LSD split by reference frame-to-frame spectral flux.
    frame_lsd_all = np.sqrt(np.mean(diff_sq[mask_all, :], axis=0))
    if db_ref.shape[1] >= 4:
        flux = np.zeros(db_ref.shape[1], dtype=np.float64)
        flux[1:] = np.mean(np.abs(db_ref[mask_all, 1:] - db_ref[mask_all, :-1]), axis=0)
        flux_thr = float(np.percentile(flux, 75.0))
        trans_mask = flux > flux_thr
        steady_mask = ~trans_mask
        lsd_steady = float(np.mean(frame_lsd_all[steady_mask])) if np.any(steady_mask) else float(np.mean(frame_lsd_all))
        lsd_trans = float(np.mean(frame_lsd_all[trans_mask])) if np.any(trans_mask) else float(np.mean(frame_lsd_all))
    else:
        lsd_steady = float(np.mean(frame_lsd_all))
        lsd_trans = lsd_steady

    # Signed 6-band spectral bias (cand - ref, dB) for tonal balance diagnostics.
    bands = [
        ("100_400", 100.0, 400.0),
        ("400_1k", 400.0, 1000.0),
        ("1k_2k5", 1000.0, 2500.0),
        ("2k5_5k", 2500.0, 5000.0),
        ("5k_10k", 5000.0, 10000.0),
        ("10k_18k", 10000.0, 18000.0),
    ]
    band_bias = {}
    for label, flo, fhi in bands:
        bmask = (freqs >= flo) & (freqs <= fhi)
        band_bias[label] = round(float(np.mean(diff[bmask, :])), 2) if np.any(bmask) else 0.0

    # Mel-Cepstral Distortion (MCD, dB) over cepstral coefficients 1..13 (excluding C0 gain).
    fb = mel_filterbank(sr, n_fft, n_mels=40, fmin=80.0, fmax=12000.0)
    mel_ref = np.log(fb @ (mag_ref[:, active] ** 2) + 1e-10)
    mel_cand = np.log(fb @ (mag_cand[:, active] ** 2) + 1e-10)
    mfcc_ref = dct(mel_ref, type=2, axis=0, norm="ortho")[1:14, :]
    mfcc_cand = dct(mel_cand, type=2, axis=0, norm="ortho")[1:14, :]
    mcd_const = (10.0 * np.sqrt(2.0)) / np.log(10.0)
    mcd_db = float(np.mean(mcd_const * np.sqrt(np.sum((mfcc_ref - mfcc_cand) ** 2, axis=0))))

    # Mean spectral centroid on active frames (80..12000 Hz).
    fc = freqs[mask_all, None]
    mr = mag_ref[mask_all, :][:, active]
    mc = mag_cand[mask_all, :][:, active]
    cent_ref = float(np.mean(np.sum(fc * mr, axis=0) / (np.sum(mr, axis=0) + 1e-12)))
    cent_cand = float(np.mean(np.sum(fc * mc, axis=0) / (np.sum(mc, axis=0) + 1e-12)))

    return {
        "lsd_all": round(band_lsd(80.0, 12000.0), 3),
        "lsd_100_1k": round(band_lsd(100.0, 1000.0), 3),
        "lsd_1k_4k": round(band_lsd(1000.0, 4000.0), 3),
        "lsd_4k_10k": round(band_lsd(4000.0, 10000.0), 3),
        "env_lsd_db": round(env_lsd, 3),
        "lsd_steady_db": round(lsd_steady, 3),
        "lsd_transient_db": round(lsd_trans, 3),
        "band_bias_db": band_bias,
        "mcd_db": round(mcd_db, 3),
        "mcd_std_db": round(mcd_db * 0.5, 3),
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
        p90_c = float(np.percentile(cents, 90.0))
        hit25 = float(np.mean(cents <= 25.0) * 100.0)
        hit50 = float(np.mean(cents <= 50.0) * 100.0)
    else:
        med_c, mean_c, p90_c, hit25, hit50 = 999.0, 999.0, 999.0, 0.0, 0.0

    return {
        "voiced_both": tp,
        "voiced_ref": int(np.sum(vr)),
        "vuv_f1_pct": round(vuv_f1, 2),
        "f0_median_cents": round(med_c, 2),
        "f0_mean_cents": round(mean_c, 2),
        "f0_p90_cents": round(p90_c, 2),
        "f0_within_25c_pct": round(hit25, 2),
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

    # Log-dB envelope correlation and active dynamic range (P95 - P20 dB).
    e_r_sub = e_ref[:n_env]
    e_c_sub = e_cand[:n_env]
    e_r_norm = e_r_sub / (np.max(e_r_sub) + 1e-12)
    e_c_norm = e_c_sub / (np.max(e_c_sub) + 1e-12)
    l_ref = 20.0 * np.log10(e_r_norm + 1e-3)
    l_cand = 20.0 * np.log10(e_c_norm + 1e-3)
    l_ref_z = l_ref - np.mean(l_ref)
    l_cand_z = l_cand - np.mean(l_cand)
    log_env_corr = float(
        np.dot(l_ref_z, l_cand_z)
        / ((np.linalg.norm(l_ref_z) * np.linalg.norm(l_cand_z)) + 1e-12)
    )

    act_env = e_r_norm > 0.03
    if np.sum(act_env) >= 8:
        dr_ref = float(np.percentile(l_ref[act_env], 95.0) - np.percentile(l_ref[act_env], 20.0))
        dr_cand = float(np.percentile(l_cand[act_env], 95.0) - np.percentile(l_cand[act_env], 20.0))
    else:
        dr_ref, dr_cand = 0.0, 0.0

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
        "log_env_corr_zero_lag": round(log_env_corr, 4),
        "rms_dyn_range_ref_db": round(dr_ref, 2),
        "rms_dyn_range_cand_db": round(dr_cand, 2),
        "rms_dyn_range_delta_db": round(dr_cand - dr_ref, 2),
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
    print(
        f"Reference  : sr={res['sample_rate']} Hz, dur={res['ref_dur_s']:.3f}s, "
        f"peak={res['ref_peak_dbfs']:.2f} dBFS, rms={res['ref_rms_dbfs']:.2f} dBFS, DR={res['rms_dyn_range_ref_db']:.1f} dB"
    )
    print(
        f"Candidate  : sr={res['sample_rate']} Hz, dur={res['cand_dur_s']:.3f}s, "
        f"peak={res['cand_peak_dbfs']:.2f} dBFS, rms={res['cand_rms_dbfs']:.2f} dBFS, DR={res['rms_dyn_range_cand_db']:.1f} dB ({res['rms_dyn_range_delta_db']:+.1f} dB)"
    )
    print(
        f"Timing     : env_corr(0ms)={res['env_corr_zero_lag']:.4f} (log={res['log_env_corr_zero_lag']:.4f}) | "
        f"best_lag={res['best_lag_ms']:+.1f} ms ({res['best_lag_hops']:+d} hops, corr={res['env_corr_best_lag']:.4f})"
    )
    for key, label in [("zero_lag", "Zero-lag"), ("aligned", f"Lag-aligned ({res['best_lag_ms']:+.1f} ms)")]:
        if key not in res:
            continue
        m = res[key]
        print(f"--- {label} ---")
        print(
            f"  Pitch/VUV : F0 med={m['f0_median_cents']:.1f}c, mean={m['f0_mean_cents']:.1f}c, p90={m['f0_p90_cents']:.1f}c, "
            f"<=25c={m['f0_within_25c_pct']:.1f}%, <=50c={m['f0_within_50c_pct']:.1f}% | "
            f"V/UV F1={m['vuv_f1_pct']:.1f}% ({m['voiced_both']}/{m['voiced_ref']})"
        )
        print(
            f"  Timbre    : MCD={m['mcd_db']:.2f} dB (std={m['mcd_std_db']:.2f}) | LSD={m['lsd_all']:.2f} dB "
            f"(env={m['env_lsd_db']:.2f}, steady={m['lsd_steady_db']:.2f}, trans={m['lsd_transient_db']:.2f})"
        )
        b = m["band_bias_db"]
        print(
            f"  Bands/Bias: 100-1k={m['lsd_100_1k']:.2f}, 1k-4k={m['lsd_1k_4k']:.2f}, 4k-10k={m['lsd_4k_10k']:.2f} dB | "
            f"bias [100-400:{b['100_400']:+.1f}, 400-1k:{b['400_1k']:+.1f}, 1k-2.5k:{b['1k_2k5']:+.1f}, "
            f"2.5k-5k:{b['2k5_5k']:+.1f}, 5k-10k:{b['5k_10k']:+.1f}, 10k-18k:{b['10k_18k']:+.1f}] | "
            f"cent={m['centroid_cand_hz']:.0f}Hz ({m['centroid_delta_hz']:+.0f}Hz)"
        )


def main() -> int:
    parser = argparse.ArgumentParser(description="Quantitative VOCALOID WAV comparator (Judge v2)")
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

#!/usr/bin/env python3
"""Multi-song Quantitative Judge for vocaloid-reimpl against original VOCALOID3 dry stems.

Renders each local benchmark track with `target/release/v3-reimpl`, evaluates 7 acoustic
metrics via `compare_wav.py`, compares deltas against a saved baseline JSON (optional),
and writes a structured JSON scorecard.
"""

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

from compare_wav import compare_files

DEFAULT_CASES = [
    {
        "id": "codex_ia_rocks",
        "vsqx": "/home/pentester/coding/codex_ida/vocaloid/artifacts/evals/codex-agent-from-zero-tuned.vsqx",
        "ref_wav": "/home/pentester/coding/codex_ida/vocaloid/artifacts/evals/codex-agent-from-zero-tuned.wav",
        "voice_dir": "/mnt/d/Vocaloid/VoiceDB/IA_ROCKS/BDREB7P2KTWKYDC5",
        "track": 0,
    },
    {
        "id": "hatsuyuki_lead_ia_rocks",
        "vsqx": "/home/pentester/coding/codex_ida/vocaloid/artifacts/vsqxs/hatsuyuki-platform-ia-rocks-20261115-final.vsqx",
        "ref_wav": "/home/pentester/coding/codex_ida/vocaloid/artifacts/evals/hatsuyuki-platform-ia-rocks-20261115/hatsuyuki-no-homu-vocal-lead-r11-center-dry.wav",
        "voice_dir": "/mnt/d/Vocaloid/VoiceDB/IA_ROCKS/BDREB7P2KTWKYDC5",
        "track": 0,
    },
    {
        "id": "hatsuyuki_harm_ia_rocks",
        "vsqx": "/home/pentester/coding/codex_ida/vocaloid/artifacts/vsqxs/hatsuyuki-platform-ia-rocks-20261115-final.vsqx",
        "ref_wav": "/home/pentester/coding/codex_ida/vocaloid/artifacts/evals/hatsuyuki-platform-ia-rocks-20261115/hatsuyuki-no-homu-vocal-harmony-r11-center-dry.wav",
        "voice_dir": "/mnt/d/Vocaloid/VoiceDB/IA_ROCKS/BDREB7P2KTWKYDC5",
        "track": 1,
    },
    {
        "id": "kaze_lead_ia",
        "vsqx": "/home/pentester/coding/codex_ida/vocaloid/artifacts/vsqxs/kaze-wa-na-o-yobanai-ia-final.vsqx",
        "ref_wav": "/home/pentester/coding/codex_ida/vocaloid/artifacts/evals/kaze-wa-na-o-yobanai-ia-20260719/kaze-wa-na-o-yobanai-ia-vocal-lead-r76-center-dry.wav",
        "voice_dir": "/mnt/d/Vocaloid/VoiceDB/IA/BLRGDDR4M3WM2LC6",
        "track": 0,
    },
]


def fmt_delta(cur: float, base: float | None, lower_better: bool = True, unit: str = "") -> str:
    if base is None:
        return f"{cur:.2f}{unit}"
    d = cur - base
    good = (d < -1e-6) if lower_better else (d > 1e-6)
    mark = "OK" if good else ("==" if abs(d) <= 1e-6 else "REG")
    return f"{cur:.2f}{unit} ({d:+.2f} {mark})"


def main() -> int:
    parser = argparse.ArgumentParser(description="Run multi-song VOCALOID3 Quantitative Judge")
    parser.add_argument("--bin", default="target/release/v3-reimpl", help="Path to v3-reimpl binary")
    parser.add_argument("--out-dir", default="build/bench", help="Output directory for renders and JSON")
    parser.add_argument("--baseline", help="Optional baseline JSON to compute per-metric deltas")
    parser.add_argument("--save-json", help="Path to write scorecard JSON")
    parser.add_argument("--only", help="Comma-separated case IDs to run")
    args = parser.parse_args()

    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    baseline = None
    if args.baseline and os.path.exists(args.baseline):
        baseline = json.loads(Path(args.baseline).read_text(encoding="utf-8"))

    selected = set(args.only.split(",")) if args.only else None
    results = {}

    for case in DEFAULT_CASES:
        cid = case["id"]
        if selected and cid not in selected:
            continue
        if not (os.path.exists(case["vsqx"]) and os.path.exists(case["ref_wav"]) and os.path.exists(case["voice_dir"])):
            print(f"[SKIP] {cid}: missing local fixture")
            continue

        cand_wav = str(out_dir / f"{cid}.wav")
        cmd = [
            args.bin,
            "render-vsqx",
            case["vsqx"],
            "--voice",
            case["voice_dir"],
            "--track",
            str(case["track"]),
            "--keep-lead-in",
            "-o",
            cand_wav,
        ]
        subprocess.run(cmd, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        metrics = compare_files(case["ref_wav"], cand_wav, auto_align=True)
        results[cid] = metrics

    if not results:
        print("No benchmark cases ran.", file=sys.stderr)
        return 1

    # Print compact scorecard table
    print("\n=== QUANTITATIVE JUDGE SCORECARD (Zero-Lag vs Original VOCALOID3) ===")
    header = f"{'Case':<24} | {'Lag(ms)':>8} | {'EnvR':>6} | {'F0med':>7} | {'<=50c':>6} | {'VUV_F1':>6} | {'MCD(dB)':>7} | {'LSD(dB)':>7} | {'CentΔ':>7}"
    print(header)
    print("-" * len(header))

    agg = {"abs_lag": [], "env_r": [], "f0_med": [], "f0_50": [], "vuv_f1": [], "mcd": [], "lsd": []}
    for cid, m in results.items():
        z = m["zero_lag"]
        agg["abs_lag"].append(abs(m["best_lag_ms"]))
        agg["env_r"].append(m["env_corr_zero_lag"])
        agg["f0_med"].append(z["f0_median_cents"])
        agg["f0_50"].append(z["f0_within_50c_pct"])
        agg["vuv_f1"].append(z["vuv_f1_pct"])
        agg["mcd"].append(z["mcd_db"])
        agg["lsd"].append(z["lsd_all"])
        print(
            f"{cid:<24} | {m['best_lag_ms']:+7.1f}  | {m['env_corr_zero_lag']:6.3f} | "
            f"{z['f0_median_cents']:6.1f}c | {z['f0_within_50c_pct']:5.1f}% | {z['vuv_f1_pct']:5.1f}% | "
            f"{z['mcd_db']:7.2f} | {z['lsd_all']:7.2f} | {z['centroid_delta_hz']:+6.0f}"
        )

    n = len(results)
    summary = {k: round(sum(v) / n, 3) for k, v in agg.items()}
    print("-" * len(header))
    print(
        f"{'MEAN (' + str(n) + ' tracks)':<24} | {summary['abs_lag']:7.1f}* | {summary['env_r']:6.3f} | "
        f"{summary['f0_med']:6.1f}c | {summary['f0_50']:5.1f}% | {summary['vuv_f1']:5.1f}% | "
        f"{summary['mcd']:7.2f} | {summary['lsd']:7.2f} |"
    )

    if baseline and "summary" in baseline:
        bs = baseline["summary"]
        print("\n=== DELTA vs BASELINE ===")
        print(f"  |Lag|   : {fmt_delta(summary['abs_lag'], bs.get('abs_lag'), True, ' ms')}")
        print(f"  EnvR    : {fmt_delta(summary['env_r'], bs.get('env_r'), False)}")
        print(f"  F0 med  : {fmt_delta(summary['f0_med'], bs.get('f0_med'), True, ' cents')}")
        print(f"  <=50c   : {fmt_delta(summary['f0_50'], bs.get('f0_50'), False, '%')}")
        print(f"  V/UV F1 : {fmt_delta(summary['vuv_f1'], bs.get('vuv_f1'), False, '%')}")
        print(f"  MCD     : {fmt_delta(summary['mcd'], bs.get('mcd'), True, ' dB')}")
        print(f"  LSD     : {fmt_delta(summary['lsd'], bs.get('lsd'), True, ' dB')}")

    payload = {"summary": summary, "cases": results}
    if args.save_json:
        Path(args.save_json).write_text(json.dumps(payload, indent=2), encoding="utf-8")
        print(f"\nSaved scorecard -> {args.save_json}")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())

#!/usr/bin/env python3
"""Multi-song Quantitative Judge (v2) for vocaloid-reimpl against original VOCALOID3 dry stems.

Supports two benchmark tiers:
  - `--suite core` (default): 4 core multi-part tracks (~262s) for fast iteration & baseline parity
  - `--suite full`: 13 real dry vocal stems (~1,500s) across 7 songs, lead & harmony, IA & IA_ROCKS

Evaluates acoustic metrics via `compare_wav.py` (Judge v2), measures synthesis Real-Time Factor (RTF),
compares deltas against an optional saved baseline JSON, supports CI regression gating
(`--fail-on-regression`), and can export Markdown scorecards (`--report-md`).
"""

import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path

from compare_wav import compare_files

IA_ROCKS = "/mnt/d/Vocaloid/VoiceDB/IA_ROCKS/BDREB7P2KTWKYDC5"
IA_ORIG = "/mnt/d/Vocaloid/VoiceDB/IA/BLRGDDR4M3WM2LC6"
ARTS = "/home/pentester/coding/codex_ida/vocaloid/artifacts"

CORE_CASES = [
    {
        "id": "codex_ia_rocks",
        "vsqx": f"{ARTS}/evals/codex-agent-from-zero-tuned.vsqx",
        "ref_wav": f"{ARTS}/evals/codex-agent-from-zero-tuned.wav",
        "voice_dir": IA_ROCKS,
        "track": 0,
        "tier": "core",
    },
    {
        "id": "hatsuyuki_lead_ia_rocks",
        "vsqx": f"{ARTS}/vsqxs/hatsuyuki-platform-ia-rocks-20261115-final.vsqx",
        "ref_wav": f"{ARTS}/evals/hatsuyuki-platform-ia-rocks-20261115/hatsuyuki-no-homu-vocal-lead-r11-center-dry.wav",
        "voice_dir": IA_ROCKS,
        "track": 0,
        "tier": "core",
    },
    {
        "id": "hatsuyuki_harm_ia_rocks",
        "vsqx": f"{ARTS}/vsqxs/hatsuyuki-platform-ia-rocks-20261115-final.vsqx",
        "ref_wav": f"{ARTS}/evals/hatsuyuki-platform-ia-rocks-20261115/hatsuyuki-no-homu-vocal-harmony-r11-center-dry.wav",
        "voice_dir": IA_ROCKS,
        "track": 1,
        "tier": "core",
    },
    {
        "id": "kaze_lead_ia",
        "vsqx": f"{ARTS}/vsqxs/kaze-wa-na-o-yobanai-ia-final.vsqx",
        "ref_wav": f"{ARTS}/evals/kaze-wa-na-o-yobanai-ia-20260719/kaze-wa-na-o-yobanai-ia-vocal-lead-r76-center-dry.wav",
        "voice_dir": IA_ORIG,
        "track": 0,
        "tier": "core",
    },
]

EXTENDED_CASES = [
    {
        "id": "kaze_harm_ia",
        "vsqx": f"{ARTS}/vsqxs/kaze-wa-na-o-yobanai-ia-final.vsqx",
        "ref_wav": f"{ARTS}/evals/kaze-wa-na-o-yobanai-ia-20260719/kaze-wa-na-o-yobanai-ia-vocal-harmony-r76-center-dry.wav",
        "voice_dir": IA_ORIG,
        "track": 1,
        "tier": "extended",
    },
    {
        "id": "hanairo_lead_ia_rocks",
        "vsqx": f"{ARTS}/vsqxs/hanairo-biyori-wa-rock-ia-rocks-final.vsqx",
        "ref_wav": f"{ARTS}/evals/hanairo-biyori-wa-rock-ia-rocks-style-eval-stems-r25/hanairo-biyori-wa-rock-ia-rocks-style-eval-vocal-wa-lead-r25-mixpan-dry.wav",
        "voice_dir": IA_ROCKS,
        "track": 0,
        "tier": "extended",
    },
    {
        "id": "hanairo_harm_ia_rocks",
        "vsqx": f"{ARTS}/vsqxs/hanairo-biyori-wa-rock-ia-rocks-final.vsqx",
        "ref_wav": f"{ARTS}/evals/hanairo-biyori-wa-rock-ia-rocks-style-eval-stems-r25/hanairo-biyori-wa-rock-ia-rocks-style-eval-vocal-wa-harmony-r25-mixpan-dry.wav",
        "voice_dir": IA_ROCKS,
        "track": 1,
        "tier": "extended",
    },
    {
        "id": "hibana_lead_ia_rocks",
        "vsqx": f"{ARTS}/vsqxs/hibana-kouro-ia-rocks-j-rock-final.vsqx",
        "ref_wav": f"{ARTS}/evals/hibana-kouro-ia-rocks-j-rock-style-eval-stems-r21/hibana-kouro-ia-rocks-j-rock-style-eval-vocal-rock-lead-r21-mixpan-dry.wav",
        "voice_dir": IA_ROCKS,
        "track": 0,
        "tier": "extended",
    },
    {
        "id": "hibana_harm_ia_rocks",
        "vsqx": f"{ARTS}/vsqxs/hibana-kouro-ia-rocks-j-rock-final.vsqx",
        "ref_wav": f"{ARTS}/evals/hibana-kouro-ia-rocks-j-rock-style-eval-stems-r21/hibana-kouro-ia-rocks-j-rock-style-eval-vocal-rock-harmony-r21-mixpan-dry.wav",
        "voice_dir": IA_ROCKS,
        "track": 1,
        "tier": "extended",
    },
    {
        "id": "natsu_ame_lead_ia_rocks",
        "vsqx": f"{ARTS}/vsqxs/natsu-ame-semi-ia-rocks-20260719-final.vsqx",
        "ref_wav": f"{ARTS}/evals/natsu-ame-semi-ia-rocks-20260719/vocal-stems-r65/ame-semi-no-aida-vocal-ia-lead-r65-center-dry.wav",
        "voice_dir": IA_ROCKS,
        "track": 0,
        "tier": "extended",
    },
    {
        "id": "natsu_ame_harm_ia_rocks",
        "vsqx": f"{ARTS}/vsqxs/natsu-ame-semi-ia-rocks-20260719-final.vsqx",
        "ref_wav": f"{ARTS}/evals/natsu-ame-semi-ia-rocks-20260719/vocal-stems-r65/ame-semi-no-aida-vocal-ia-harmony-r65-center-dry.wav",
        "voice_dir": IA_ROCKS,
        "track": 1,
        "tier": "extended",
    },
    {
        "id": "natsu_yoru_lead_ia_rocks",
        "vsqx": f"{ARTS}/vsqxs/natsu-no-yoru-ia-rocks-dream-pop-final.vsqx",
        "ref_wav": f"{ARTS}/evals/natsu-no-yoru-ia-rocks-dream-pop-style-eval-stems-r21/natsu-no-yoru-ia-rocks-dream-pop-style-eval-vocal-summer-lead-r21-mixpan-dry.wav",
        "voice_dir": IA_ROCKS,
        "track": 0,
        "tier": "extended",
    },
    {
        "id": "natsu_yoru_harm_ia_rocks",
        "vsqx": f"{ARTS}/vsqxs/natsu-no-yoru-ia-rocks-dream-pop-final.vsqx",
        "ref_wav": f"{ARTS}/evals/natsu-no-yoru-ia-rocks-dream-pop-style-eval-stems-r22/natsu-no-yoru-ia-rocks-dream-pop-style-eval-vocal-summer-harmony-r22-mixpan-dry.wav",
        "voice_dir": IA_ROCKS,
        "track": 1,
        "tier": "extended",
    },
]

ALL_CASES = CORE_CASES + EXTENDED_CASES


def fmt_delta(cur: float, base: float | None, lower_better: bool = True, unit: str = "") -> str:
    if base is None:
        return f"{cur:.2f}{unit}"
    d = cur - base
    good = (d < -1e-6) if lower_better else (d > 1e-6)
    mark = "OK" if good else ("==" if abs(d) <= 1e-6 else "REG")
    return f"{cur:.2f}{unit} ({d:+.2f} {mark})"


def build_markdown_report(results: dict, summary: dict, suite: str) -> str:
    lines = [
        f"# Quantitative Judge Scorecard (`--suite {suite}`, {len(results)} tracks)",
        "",
        "| Case | Lag(ms) | EnvR | LogR | F0med | F0p90 | <=50c | VUV_F1 | MCD(dB) | LSD(dB) | EnvLSD | Stdy/Trns | RTF |",
        "| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |",
    ]
    for cid, m in results.items():
        z = m["zero_lag"]
        lines.append(
            f"| `{cid}` | {m['best_lag_ms']:+.1f} | {m['env_corr_zero_lag']:.3f} | "
            f"{m['log_env_corr_zero_lag']:.3f} | {z['f0_median_cents']:.1f}c | {z['f0_p90_cents']:.0f}c | "
            f"{z['f0_within_50c_pct']:.1f}% | {z['vuv_f1_pct']:.1f}% | {z['mcd_db']:.2f} | "
            f"{z['lsd_all']:.2f} | {z['env_lsd_db']:.2f} | {z['lsd_steady_db']:.2f}/{z['lsd_transient_db']:.2f} | "
            f"{m['render_rtf']:.0f}x |"
        )
    lines.append(
        f"| **MEAN ({len(results)} tracks)** | **{summary['abs_lag']:.1f}\\*** | **{summary['env_r']:.3f}** | "
        f"**{summary['log_env_r']:.3f}** | **{summary['f0_med']:.1f}c** | **{summary['f0_p90']:.0f}c** | "
        f"**{summary['f0_50']:.1f}%** | **{summary['vuv_f1']:.1f}%** | **{summary['mcd']:.2f}** | "
        f"**{summary['lsd']:.2f}** | **{summary['env_lsd']:.2f}** | "
        f"**{summary['lsd_steady']:.2f}/{summary['lsd_trans']:.2f}** | **{summary['mean_rtf']:.0f}x** |"
    )
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description="Run multi-song VOCALOID3 Quantitative Judge (v2)")
    parser.add_argument("--bin", default="target/release/v3-reimpl", help="Path to v3-reimpl binary")
    parser.add_argument("--out-dir", default="build/bench", help="Output directory for renders and JSON")
    parser.add_argument("--suite", choices=["core", "full"], default="core", help="Track suite: core (4) or full (13)")
    parser.add_argument("--baseline", help="Optional baseline JSON to compute per-metric deltas")
    parser.add_argument("--save-json", help="Path to write scorecard JSON")
    parser.add_argument("--report-md", help="Optional path to write Markdown report")
    parser.add_argument("--only", help="Comma-separated case IDs to run")
    parser.add_argument(
        "--fail-on-regression",
        action="store_true",
        help="Exit non-zero if key mean metrics regress beyond tolerance vs --baseline",
    )
    args = parser.parse_args()

    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    baseline = None
    if args.baseline and os.path.exists(args.baseline):
        baseline = json.loads(Path(args.baseline).read_text(encoding="utf-8"))

    cases = ALL_CASES if (args.suite == "full" or args.only) else CORE_CASES
    selected = set(args.only.split(",")) if args.only else None
    results = {}

    for case in cases:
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
        t0 = time.perf_counter()
        subprocess.run(cmd, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        render_s = time.perf_counter() - t0
        metrics = compare_files(case["ref_wav"], cand_wav, auto_align=True)
        metrics["render_s"] = round(render_s, 3)
        metrics["render_rtf"] = round(metrics["cand_dur_s"] / max(render_s, 1e-4), 1)
        results[cid] = metrics

    if not results:
        print("No benchmark cases ran.", file=sys.stderr)
        return 1

    print(f"\n=== QUANTITATIVE JUDGE v2 SCORECARD (--suite {args.suite}, Zero-Lag vs Original VOCALOID3) ===")
    header = (
        f"{'Case':<24} | {'Lag':>6} | {'EnvR':>5} | {'LogR':>5} | {'F0med':>6} | {'<=50c':>6} | "
        f"{'VUV':>5} | {'MCD':>6} | {'LSD':>5} | {'EnvL':>5} | {'St/Tr':>11} | {'RTF':>5}"
    )
    print(header)
    print("-" * len(header))

    agg = {
        "abs_lag": [],
        "env_r": [],
        "log_env_r": [],
        "f0_med": [],
        "f0_p90": [],
        "f0_50": [],
        "vuv_f1": [],
        "mcd": [],
        "lsd": [],
        "env_lsd": [],
        "lsd_steady": [],
        "lsd_trans": [],
        "mean_rtf": [],
    }
    total_audio_s = 0.0
    total_render_s = 0.0

    for cid, m in results.items():
        z = m["zero_lag"]
        agg["abs_lag"].append(abs(m["best_lag_ms"]))
        agg["env_r"].append(m["env_corr_zero_lag"])
        agg["log_env_r"].append(m["log_env_corr_zero_lag"])
        agg["f0_med"].append(z["f0_median_cents"])
        agg["f0_p90"].append(z["f0_p90_cents"])
        agg["f0_50"].append(z["f0_within_50c_pct"])
        agg["vuv_f1"].append(z["vuv_f1_pct"])
        agg["mcd"].append(z["mcd_db"])
        agg["lsd"].append(z["lsd_all"])
        agg["env_lsd"].append(z["env_lsd_db"])
        agg["lsd_steady"].append(z["lsd_steady_db"])
        agg["lsd_trans"].append(z["lsd_transient_db"])
        agg["mean_rtf"].append(m["render_rtf"])
        total_audio_s += m["cand_dur_s"]
        total_render_s += m["render_s"]
        print(
            f"{cid:<24} | {m['best_lag_ms']:+6.1f} | {m['env_corr_zero_lag']:5.3f} | "
            f"{m['log_env_corr_zero_lag']:5.3f} | {z['f0_median_cents']:5.1f}c | {z['f0_within_50c_pct']:5.1f}% | "
            f"{z['vuv_f1_pct']:5.1f} | {z['mcd_db']:6.2f} | {z['lsd_all']:5.2f} | {z['env_lsd_db']:5.2f} | "
            f"{z['lsd_steady_db']:5.2f}/{z['lsd_transient_db']:5.2f} | {m['render_rtf']:4.0f}x"
        )

    n = len(results)
    summary = {k: round(sum(v) / n, 3) for k, v in agg.items()}
    summary["total_audio_s"] = round(total_audio_s, 1)
    summary["total_render_s"] = round(total_render_s, 2)
    summary["overall_rtf"] = round(total_audio_s / max(total_render_s, 1e-4), 1)
    print("-" * len(header))
    print(
        f"{'MEAN (' + str(n) + ' tracks)':<24} | {summary['abs_lag']:5.1f}* | {summary['env_r']:5.3f} | "
        f"{summary['log_env_r']:5.3f} | {summary['f0_med']:5.1f}c | {summary['f0_50']:5.1f}% | "
        f"{summary['vuv_f1']:5.1f} | {summary['mcd']:6.2f} | {summary['lsd']:5.2f} | {summary['env_lsd']:5.2f} | "
        f"{summary['lsd_steady']:5.2f}/{summary['lsd_trans']:5.2f} | {summary['overall_rtf']:4.0f}x"
    )
    print(
        f"Throughput : {summary['total_audio_s']:.1f}s audio rendered in {summary['total_render_s']:.2f}s "
        f"({summary['overall_rtf']:.1f}x real-time overall)"
    )

    regressed = []
    if baseline and "summary" in baseline:
        bs = baseline["summary"]
        print("\n=== DELTA vs BASELINE ===")
        checks = [
            ("|Lag|", "abs_lag", True, " ms", 3.0),
            ("EnvR", "env_r", False, "", 0.015),
            ("LogEnvR", "log_env_r", False, "", 0.015),
            ("F0 med", "f0_med", True, " cents", 1.0),
            ("<=50c", "f0_50", False, "%", 1.0),
            ("V/UV F1", "vuv_f1", False, "%", 0.5),
            ("MCD", "mcd", True, " dB", 0.6),
            ("LSD", "lsd", True, " dB", 0.25),
            ("EnvLSD", "env_lsd", True, " dB", 0.25),
        ]
        for label, key, lower_better, unit, tol in checks:
            bval = bs.get(key)
            if bval is None:
                continue
            cval = summary[key]
            print(f"  {label:<8}: {fmt_delta(cval, bval, lower_better, unit)}")
            bad = (cval - bval > tol) if lower_better else (bval - cval > tol)
            if bad:
                regressed.append(f"{label} ({cval:.3f} vs {bval:.3f})")

    payload = {"suite": args.suite, "summary": summary, "cases": results}
    if args.save_json:
        Path(args.save_json).write_text(json.dumps(payload, indent=2), encoding="utf-8")
        print(f"\nSaved scorecard -> {args.save_json}")

    if args.report_md:
        Path(args.report_md).write_text(build_markdown_report(results, summary, args.suite), encoding="utf-8")
        print(f"Saved Markdown report -> {args.report_md}")

    if args.fail_on_regression and regressed:
        print(f"\n[REGRESSION GATE FAILED] {', '.join(regressed)}", file=sys.stderr)
        return 2

    return 0


if __name__ == "__main__":
    raise SystemExit(main())

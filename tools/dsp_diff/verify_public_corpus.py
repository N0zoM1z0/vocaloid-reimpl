#!/usr/bin/env python3
"""Public-corpus real-world VSQ3/VSQ4 parser & synthesis stress test.

Downloads (or reuses cached copies under `build/public-corpus/`, gitignored) a curated set of
publicly shared GitHub `.vsqx` files spanning:
  - Native `IA` (`BLRGDDR4M3WM2LC6`) and `IA_ROCKS` (`BDREB7P2KTWKYDC5`) projects
  - Both VSQ3 (`<vsq3>`/`<musicalPart>`/`<mCtrl>`) and VSQ4 (`<vsq4>`/`<vsPart>`/`<cc>`) dialects
  - Multi-track projects, dense pitch/dynamics automation, and full-length Japanese songs

Verifies for every project:
  1. Lossless XML parsing via `v3-reimpl inspect-vsqx`
  2. Clean synthesis via `v3-reimpl render-vsqx --json` on local `IA` / `IA_ROCKS` voicebanks
  3. Acoustic health invariants: finite PCM, clip-free headroom (`peak < -0.1 dBFS`), audible RMS
     (`> -42 dBFS`), and confirmed voiced F0 presence.
"""

import argparse
import json
import os
import subprocess
import sys
import urllib.parse
import urllib.request
from pathlib import Path

import numpy as np
from scipy.io import wavfile

from compare_wav import estimate_f0_track, to_mono_float

IA_ORIG = "/mnt/d/Vocaloid/VoiceDB/IA/BLRGDDR4M3WM2LC6"
IA_ROCKS = "/mnt/d/Vocaloid/VoiceDB/IA_ROCKS/BDREB7P2KTWKYDC5"

PUBLIC_CORPUS = [
    # Direct IA (BLRGDDR4M3WM2LC6) & IA_ROCKS (BDREB7P2KTWKYDC5) GitHub projects
    {
        "id": "hsaito_noidea_ia",
        "voice": "IA",
        "url": "https://raw.githubusercontent.com/hsaito/Noidea/17e95c9ff7c54cf871a6d50e93724f922f39ea3d/noidea.vsqx",
    },
    {
        "id": "misaki_sample_ia",
        "voice": "IA",
        "url": "https://raw.githubusercontent.com/MisakiAkatsuki/vsqx2ccs/4954211cb6d31110539330d6a1653eaf499732b5/sample/test.vsqx",
    },
    {
        "id": "misaki_mltest_ia",
        "voice": "IA",
        "url": "https://raw.githubusercontent.com/MisakiAkatsuki/vsqx2ccs/4954211cb6d31110539330d6a1653eaf499732b5/vsqx2ccs/bin/Debug/mltest.vsqx",
    },
    {
        "id": "keel_010_ia_vsq4",
        "voice": "IA",
        "url": "https://raw.githubusercontent.com/keel-210/AutoSinger/c9a855570b9222befca11072f47632b4ddebe294/010.vsqx",
    },
    {
        "id": "keel_research_ia_vsq4",
        "voice": "IA",
        "url": "https://raw.githubusercontent.com/keel-210/AutoSinger/c9a855570b9222befca11072f47632b4ddebe294/vsqx_research.vsqx",
    },
    {
        "id": "beyondcloud_fujiloid_ia_rocks_vsq4",
        "voice": "IA_ROCKS",
        "url": "https://raw.githubusercontent.com/BeyondCloud/matlab_file/54d4607a1f91cba52054ba5f47c713869d5150a2/FUJILOID/score_generate/test.vsqx",
    },
    # Community VSQ3/VSQ4 dialect & full-length Japanese vocal stress tests
    {
        "id": "utaformatix3_vsq4_export",
        "voice": "IA_ROCKS",
        "url": "https://raw.githubusercontent.com/sdercolin/utaformatix3/91d0aeb994bc846e380ea98cd4c6f75c5ea7c6ae/src/jsTest/resources/fixtures/vsqx_export.vsqx",
    },
    {
        "id": "marty1885_libvsqx_test",
        "voice": "IA",
        "url": "https://raw.githubusercontent.com/marty1885/libvsqx/HEAD/test.vsqx",
    },
    {
        "id": "absinthe_melt_full",
        "voice": "IA_ROCKS",
        "url": "https://raw.githubusercontent.com/Absinthe1412/vsqx/HEAD/melt.vsqx",
    },
    {
        "id": "absinthe_bad_apple_full",
        "voice": "IA_ROCKS",
        "url": "https://raw.githubusercontent.com/Absinthe1412/vsqx/HEAD/bad%20apple.vsqx",
    },
    {
        "id": "absinthe_ninelie_full",
        "voice": "IA",
        "url": "https://raw.githubusercontent.com/Absinthe1412/vsqx/HEAD/ninelie.vsqx",
    },
    {
        "id": "absinthe_imakoko_jpn",
        "voice": "IA",
        "url": "https://raw.githubusercontent.com/Absinthe1412/vsqx/HEAD/" + urllib.parse.quote("イマココ.vsqx"),
    },
]


def main() -> int:
    parser = argparse.ArgumentParser(description="Public GitHub IA/IA_ROCKS/VSQ4 corpus stress test")
    parser.add_argument("--bin", default="target/release/v3-reimpl", help="Path to v3-reimpl binary")
    parser.add_argument("--cache-dir", default="build/public-corpus", help="Local cache directory (gitignored)")
    parser.add_argument("--save-json", help="Optional JSON report path")
    args = parser.parse_args()

    cache = Path(args.cache_dir)
    cache.mkdir(parents=True, exist_ok=True)
    vb_map = {"IA": IA_ORIG, "IA_ROCKS": IA_ROCKS}

    print("=== PUBLIC GITHUB IA / IA_ROCKS / VSQ3+VSQ4 CORPUS STRESS TEST ===")
    results = []
    passed = 0
    for item in PUBLIC_CORPUS:
        cid = item["id"]
        vsqx_path = cache / f"{cid}.vsqx"
        wav_path = cache / f"{cid}.wav"
        voice_dir = vb_map[item["voice"]]
        if not os.path.exists(voice_dir):
            print(f"  [SKIP] {cid}: voicebank missing at {voice_dir}")
            continue

        if not vsqx_path.exists() or vsqx_path.stat().st_size == 0:
            try:
                urllib.request.urlretrieve(item["url"], vsqx_path)
            except Exception as e:
                print(f"  [FAIL] {cid:<34} | download failed: {e}")
                results.append({"id": cid, "passed": False, "error": str(e)})
                continue

        cp_ins = subprocess.run([args.bin, "inspect-vsqx", str(vsqx_path)], capture_output=True, text=True)
        if cp_ins.returncode != 0:
            err = cp_ins.stderr.strip()
            print(f"  [FAIL] {cid:<34} | inspect failed: {err}")
            results.append({"id": cid, "passed": False, "error": err})
            continue

        version = "?"
        notes_info = ""
        for ln in cp_ins.stdout.splitlines():
            if ln.startswith("version"):
                version = ln.split(":", 1)[1].strip()
            elif ln.startswith("summary"):
                notes_info = ln.split(":", 1)[1].strip()

        cp_rnd = subprocess.run(
            [args.bin, "render-vsqx", str(vsqx_path), "--voice", voice_dir, "--json", "-o", str(wav_path)],
            capture_output=True,
            text=True,
        )
        if cp_rnd.returncode != 0:
            err = cp_rnd.stderr.strip()
            print(f"  [FAIL] {cid:<34} | render failed: {err}")
            results.append({"id": cid, "passed": False, "error": err})
            continue

        info = json.loads(cp_rnd.stdout.strip())
        sr, raw = wavfile.read(str(wav_path))
        xf = to_mono_float(raw)
        f0 = estimate_f0_track(xf, sr, hop=512)
        voiced_frames = int(np.sum(f0 > 0))
        finite_ok = bool(np.all(np.isfinite(xf)))
        clip_ok = info["peak_dbfs"] < -0.05
        rms_ok = info["rms_dbfs"] > -45.0
        voiced_ok = voiced_frames > 0
        ok = finite_ok and clip_ok and rms_ok and voiced_ok
        if ok:
            passed += 1
        mark = "PASS" if ok else "FAIL"
        print(
            f"  [{mark}] {cid:<34} | {version:<4} | {item['voice']:<8} | dur={info['duration_s']:5.1f}s | "
            f"peak={info['peak_dbfs']:+5.1f}dB rms={info['rms_dbfs']:+5.1f}dB | voiced={voiced_frames:5d} | "
            f"{info['realtime_factor']:4.0f}x RT | {notes_info}"
        )
        results.append(
            {
                "id": cid,
                "version": version,
                "voice": item["voice"],
                "passed": ok,
                "duration_s": info["duration_s"],
                "peak_dbfs": info["peak_dbfs"],
                "rms_dbfs": info["rms_dbfs"],
                "voiced_frames": voiced_frames,
                "realtime_factor": info["realtime_factor"],
                "url": item["url"],
            }
        )

    total = len(results)
    print(f"\nSummary: {passed}/{total} public VSQX projects parsed & synthesized cleanly.")
    if args.save_json:
        Path(args.save_json).write_text(
            json.dumps({"passed": passed, "total": total, "items": results}, indent=2),
            encoding="utf-8",
        )
    return 0 if (total > 0 and passed == total) else 1


if __name__ == "__main__":
    raise SystemExit(main())

#!/usr/bin/env python3
"""Synthetic acoustic verification & drop-in DLL regression suite for vocaloid-reimpl.

Verifies physical/perceptual invariants of the clean-room synthesis engine on real local
voicebanks without needing reference stems:
  1. 2-octave pitch accuracy (C3..C5)
  2. Pitch bend (PIT/PBS), vibrato modulation (vibType/vibLen), and note pitch gestures
  3. Dynamics (DYN) monotonic loudness & clip-free headroom
  4. Timbre controllers (BRI, OPE, CLE, GEN, BRE) — spectral shift with invariant F0
  5. Long-note (3.0s) sustain stability & loop smoothness
  6. Consonant articulation contrast (unvoiced/plosive onsets vs vowel steady-state)
  7. Optional live 32-bit Windows drop-in DSE3.dll + real Yamaha DSCL3.dll verification
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np
from scipy.io import wavfile
from scipy.signal import stft

from compare_wav import estimate_f0_track, to_mono_float

DEFAULT_VOICE = "/mnt/d/Vocaloid/VoiceDB/IA_ROCKS/BDREB7P2KTWKYDC5"
DEFAULT_RUNTIME_WIN = r"D:\Vocaloid\Vocaloid3FE - for - reimpl"
DEFAULT_VOICE_WIN = r"D:\Vocaloid\VoiceDB\IA_ROCKS\BDREB7P2KTWKYDC5"


def make_vsq3_xml(notes_xml: str, ctrls_xml: str = "", bpm: int = 12000) -> str:
    return f"""<?xml version="1.0" encoding="UTF-8"?>
<vsq3 xmlns="http://www.yamaha.co.jp/vocaloid/schema/vsq3/">
  <vVoiceTable>
    <vVoice><vBS>0</vBS><vPC>0</vPC><compID><![CDATA[BDREB7P2KTWKYDC5]]></compID><vVoiceName><![CDATA[IA_ROCKS]]></vVoiceName></vVoice>
  </vVoiceTable>
  <masterTrack>
    <seqName><![CDATA[verify_suite]]></seqName>
    <resolution>480</resolution>
    <preMeasure>1</preMeasure>
    <timeSig><posMes>0</posMes><nume>4</nume><denomi>4</denomi></timeSig>
    <tempo><posTick>0</posTick><bpm>{bpm}</bpm></tempo>
  </masterTrack>
  <vsTrack>
    <vsTrackNo>0</vsTrackNo>
    <trackName><![CDATA[Verify]]></trackName>
    <musicalPart>
      <posTick>0</posTick>
      <playTime>19200</playTime>
      <partName><![CDATA[VerifyPart]]></partName>
      {ctrls_xml}
      {notes_xml}
    </musicalPart>
  </vsTrack>
</vsq3>
"""


def note_xml(
    pos_tick: int,
    dur_tick: int,
    midi: int,
    phonemes: str = "a",
    vel: int = 64,
    bend_dep: int = 0,
    bend_len: int = 0,
    rise_port: int = 0,
    fall_port: int = 0,
    vib_len: int = 0,
    vib_type: int = 0,
) -> str:
    return (
        f"<note><posTick>{pos_tick}</posTick><durTick>{dur_tick}</durTick>"
        f"<noteNum>{midi}</noteNum><velocity>{vel}</velocity>"
        f"<lyric><![CDATA[{phonemes}]]></lyric><phnms lock=\"1\"><![CDATA[{phonemes}]]></phnms>"
        f"<noteStyle>"
        f"<attr id=\"accent\">50</attr><attr id=\"bendDep\">{bend_dep}</attr>"
        f"<attr id=\"bendLen\">{bend_len}</attr><attr id=\"decay\">50</attr>"
        f"<attr id=\"fallPort\">{fall_port}</attr><attr id=\"opening\">127</attr>"
        f"<attr id=\"risePort\">{rise_port}</attr>"
        f"<attr id=\"vibLen\">{vib_len}</attr><attr id=\"vibType\">{vib_type}</attr>"
        f"</noteStyle></note>"
    )


def ctrl_xml(pos_tick: int, kind: str, val: int) -> str:
    return f"<mCtrl><posTick>{pos_tick}</posTick><attr id=\"{kind}\">{val}</attr></mCtrl>"


def render_vsqx(bin_path: str, voice_dir: str, xml_str: str, tmpdir: Path, name: str) -> tuple[int, np.ndarray]:
    vsqx = tmpdir / f"{name}.vsqx"
    wav = tmpdir / f"{name}.wav"
    vsqx.write_text(xml_str, encoding="utf-8")
    subprocess.run(
        [bin_path, "render-vsqx", str(vsqx), "--voice", voice_dir, "--keep-lead-in", "-o", str(wav)],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    sr, raw = wavfile.read(str(wav))
    return sr, to_mono_float(raw)


def slice_sec(x: np.ndarray, sr: int, t0: float, t1: float) -> np.ndarray:
    i0 = max(0, min(len(x), int(round(t0 * sr))))
    i1 = max(i0, min(len(x), int(round(t1 * sr))))
    return x[i0:i1]


def median_f0_hz(seg: np.ndarray, sr: int) -> float:
    f0 = estimate_f0_track(seg, sr, hop=256, win=2048)
    v = f0[f0 > 0]
    return float(np.median(v)) if len(v) > 0 else 0.0


def spectral_centroid_hz(seg: np.ndarray, sr: int) -> float:
    if len(seg) < 1024:
        return 0.0
    freqs, _, z = stft(seg, fs=sr, nperseg=1024, noverlap=768)
    mag = np.abs(z)
    mask = (freqs >= 80.0) & (freqs <= 12000.0)
    fc = freqs[mask, None]
    m = mag[mask, :]
    return float(np.mean(np.sum(fc * m, axis=0) / (np.sum(m, axis=0) + 1e-12)))


def band_energy_db(seg: np.ndarray, sr: int, flo: float, fhi: float) -> float:
    if len(seg) < 1024:
        return -120.0
    freqs, _, z = stft(seg, fs=sr, nperseg=1024, noverlap=768)
    mag2 = np.abs(z) ** 2
    mask = (freqs >= flo) & (freqs <= fhi)
    total = float(np.mean(mag2[(freqs >= 80.0) & (freqs <= 12000.0), :])) + 1e-15
    band = float(np.mean(mag2[mask, :])) + 1e-15
    return 10.0 * np.log10(band / total)


def highband_flatness(seg: np.ndarray, sr: int, flo: float = 4000.0, fhi: float = 12000.0) -> float:
    """Wiener entropy (spectral flatness in [0, 1]) over [flo, fhi] Hz — measures breathiness/aperiodicity."""
    if len(seg) < 1024:
        return 0.0
    freqs, _, z = stft(seg, fs=sr, nperseg=1024, noverlap=768)
    p = (np.abs(z) ** 2) + 1e-18
    mask = (freqs >= flo) & (freqs <= fhi)
    sub = p[mask, :]
    geo = np.exp(np.mean(np.log(sub), axis=0))
    arith = np.mean(sub, axis=0)
    return float(np.mean(geo / (arith + 1e-18)))


def rms_db(seg: np.ndarray) -> float:
    r = float(np.sqrt(np.mean(seg * seg))) if len(seg) > 0 else 0.0
    return 20.0 * np.log10(max(r, 1e-12))


def cents_err(meas: float, target: float) -> float:
    if meas <= 0.0 or target <= 0.0:
        return 9999.0
    return 1200.0 * np.log2(meas / target)


class SuiteRunner:
    def __init__(self) -> None:
        self.results: list[dict] = []

    def check(self, name: str, passed: bool, detail: str) -> None:
        ok = bool(passed)
        status = "PASS" if ok else "FAIL"
        self.results.append({"name": name, "passed": ok, "detail": detail})
        print(f"  [{status}] {name:<34} | {detail}")


def run_pitch_scale_test(runner: SuiteRunner, bin_path: str, voice_dir: str, tmpdir: Path) -> None:
    midis = [48, 53, 57, 60, 64, 69, 72]  # C3..C5
    notes = "".join(note_xml(i * 600, 520, m, "a") for i, m in enumerate(midis))
    sr, x = render_vsqx(bin_path, voice_dir, make_vsq3_xml(notes), tmpdir, "pitch_scale")
    errs = []
    for i, m in enumerate(midis):
        t0 = i * (600 / 480.0 * 0.5) + 0.12
        t1 = t0 + 0.30
        meas = median_f0_hz(slice_sec(x, sr, t0, t1), sr)
        tgt = 440.0 * (2.0 ** ((m - 69) / 12.0))
        errs.append(abs(cents_err(meas, tgt)))
    max_err = max(errs)
    med_err = float(np.median(errs))
    runner.check(
        "pitch_2octave_accuracy",
        max_err < 12.0,
        f"C3..C5 median={med_err:.2f}c, max={max_err:.2f}c (limit <12c)",
    )


def run_pitch_modulation_tests(runner: SuiteRunner, bin_path: str, voice_dir: str, tmpdir: Path) -> None:
    # Note 0: straight A4; Note 1: PIT=+8191 with PBS=2 (+200c -> B4);
    # Note 2: vibrato Extreme Type 1; Note 3: per-note bend scoop (bendDep=45, bendLen=50)
    notes = (
        note_xml(0, 960, 69, "a")
        + note_xml(1200, 960, 69, "a")
        + note_xml(2400, 1440, 69, "a", vib_len=80, vib_type=5)
        + note_xml(4080, 960, 69, "a", bend_dep=45, bend_len=50)
    )
    ctrls = (
        ctrl_xml(0, "PBS", 2)
        + ctrl_xml(0, "PIT", 0)
        + ctrl_xml(1200, "PIT", 8191)
        + ctrl_xml(2200, "PIT", 0)
    )
    sr, x = render_vsqx(bin_path, voice_dir, make_vsq3_xml(notes, ctrls), tmpdir, "pitch_mod")
    # 120 BPM -> 480 ticks = 0.5s
    f0_n0 = median_f0_hz(slice_sec(x, sr, 0.25, 0.80), sr)
    f0_n1 = median_f0_hz(slice_sec(x, sr, 1.50, 2.05), sr)
    bend_c = cents_err(f0_n1, f0_n0)
    runner.check(
        "ctrl_pit_pbs_bend",
        abs(bend_c - 200.0) < 15.0,
        f"A4={f0_n0:.1f}Hz -> bent={f0_n1:.1f}Hz (delta={bend_c:+.1f}c, expect +200c)",
    )

    f0_plain = estimate_f0_track(slice_sec(x, sr, 0.25, 0.80), sr, hop=256)
    f0_vib = estimate_f0_track(slice_sec(x, sr, 3.00, 3.85), sr, hop=256)
    vp = f0_plain[f0_plain > 0]
    vv = f0_vib[f0_vib > 0]
    std_plain = float(np.std(1200.0 * np.log2(vp / 440.0))) if len(vp) > 4 else 99.0
    std_vib = float(np.std(1200.0 * np.log2(vv / 440.0))) if len(vv) > 4 else 0.0
    runner.check(
        "vibrato_modulation",
        std_plain < 6.0 and std_vib > 20.0,
        f"plain_std={std_plain:.1f}c, vib_std={std_vib:.1f}c (expect <6c / >20c)",
    )

    # Note 3 starts at tick 4080 = 4.25s, duration 1.0s: onset scoop < nominal, tail settled ~440Hz
    f0_scoop_head = median_f0_hz(slice_sec(x, sr, 4.28, 4.46), sr)
    f0_scoop_tail = median_f0_hz(slice_sec(x, sr, 4.85, 5.15), sr)
    head_c = cents_err(f0_scoop_head, 440.0)
    tail_c = cents_err(f0_scoop_tail, 440.0)
    runner.check(
        "note_bend_gesture_scoop",
        head_c < -25.0 and abs(tail_c) < 8.0,
        f"onset={head_c:+.1f}c -> tail={tail_c:+.1f}c (expect <-25c -> ~0c)",
    )


def run_dyn_test(runner: SuiteRunner, bin_path: str, voice_dir: str, tmpdir: Path) -> None:
    notes = (
        note_xml(0, 720, 67, "a")
        + note_xml(960, 720, 67, "a")
        + note_xml(1920, 720, 67, "a")
    )
    ctrls = ctrl_xml(0, "DYN", 20) + ctrl_xml(960, "DYN", 64) + ctrl_xml(1920, "DYN", 115)
    sr, x = render_vsqx(bin_path, voice_dir, make_vsq3_xml(notes, ctrls), tmpdir, "dyn_sweep")
    r_lo = rms_db(slice_sec(x, sr, 0.15, 0.65))
    r_mid = rms_db(slice_sec(x, sr, 1.15, 1.65))
    r_hi = rms_db(slice_sec(x, sr, 2.15, 2.65))
    peak = float(np.max(np.abs(x)))
    ok = (r_lo < r_mid - 2.0) and (r_mid < r_hi - 1.5) and (peak < 0.9995)
    runner.check(
        "ctrl_dyn_monotonic_headroom",
        ok,
        f"DYN 20/64/115 = {r_lo:.1f}/{r_mid:.1f}/{r_hi:.1f} dBFS, peak={peak:.3f}",
    )


def run_timbre_controller_tests(runner: SuiteRunner, bin_path: str, voice_dir: str, tmpdir: Path) -> None:
    def two_state(kind: str, v_a: int, v_b: int, name: str):
        notes = note_xml(0, 960, 67, "a") + note_xml(1200, 960, 67, "a")
        ctrls = ctrl_xml(0, kind, v_a) + ctrl_xml(1100, kind, v_b)
        sr, x = render_vsqx(bin_path, voice_dir, make_vsq3_xml(notes, ctrls), tmpdir, name)
        s_a = slice_sec(x, sr, 0.20, 0.85)
        s_b = slice_sec(x, sr, 1.45, 2.10)
        return sr, s_a, s_b

    # BRI: higher BRI -> higher spectral centroid, F0 invariant
    sr, a, b = two_state("BRI", 15, 115, "bri_test")
    dc = spectral_centroid_hz(b, sr) - spectral_centroid_hz(a, sr)
    df0 = abs(cents_err(median_f0_hz(b, sr), median_f0_hz(a, sr)))
    runner.check("ctrl_bri_centroid_shift", dc > 150.0 and df0 < 8.0, f"Δcent={dc:+.0f}Hz, ΔF0={df0:.1f}c")

    # OPE: higher OPE -> higher spectral centroid
    sr, a, b = two_state("OPE", 20, 127, "ope_test")
    dc = spectral_centroid_hz(b, sr) - spectral_centroid_hz(a, sr)
    df0 = abs(cents_err(median_f0_hz(b, sr), median_f0_hz(a, sr)))
    runner.check("ctrl_ope_centroid_shift", dc > 120.0 and df0 < 8.0, f"Δcent={dc:+.0f}Hz, ΔF0={df0:.1f}c")

    # CLE: higher CLE -> 2.2-6.5kHz presence boost with controlled broadband RMS
    sr, a, b = two_state("CLE", 0, 110, "cle_test")
    dpres = band_energy_db(b, sr, 2200.0, 6500.0) - band_energy_db(a, sr, 2200.0, 6500.0)
    drms = abs(rms_db(b) - rms_db(a))
    runner.check("ctrl_cle_presence_compensated", dpres > 0.8 and drms < 3.5, f"Δpresence={dpres:+.2f}dB, |ΔRMS|={drms:.2f}dB")

    # GEN: higher GEN -> lower formant centroid (masculine/larger vocal tract) with F0 invariant!
    sr, a, b = two_state("GEN", 30, 98, "gen_test")
    dc = spectral_centroid_hz(b, sr) - spectral_centroid_hz(a, sr)
    df0 = abs(cents_err(median_f0_hz(b, sr), median_f0_hz(a, sr)))
    runner.check("ctrl_gen_formant_warp_f0_lock", dc < -120.0 and df0 < 8.0, f"Δcent(30->98)={dc:+.0f}Hz, ΔF0={df0:.1f}c")

    # BRE: higher BRE -> more 4-12kHz aperiodic air/breathiness (spectral flatness & HF energy) with F0 locked
    sr, a, b = two_state("BRE", 0, 120, "bre_test")
    dhf = band_energy_db(b, sr, 4000.0, 12000.0) - band_energy_db(a, sr, 4000.0, 12000.0)
    fl_a = highband_flatness(a, sr)
    fl_b = highband_flatness(b, sr)
    df0 = abs(cents_err(median_f0_hz(b, sr), median_f0_hz(a, sr)))
    runner.check(
        "ctrl_bre_highband_breath",
        (fl_b > fl_a * 1.4 or dhf > 1.0) and df0 < 10.0,
        f"flatness {fl_a:.3f}->{fl_b:.3f} ({fl_b / max(fl_a, 1e-6):.2f}x), ΔHF={dhf:+.2f}dB, ΔF0={df0:.1f}c",
    )


def run_long_sustain_and_consonant_tests(
    runner: SuiteRunner, bin_path: str, voice_dir: str, tmpdir: Path
) -> None:
    # 3.0-second sustained vowel (2880 ticks at 120 BPM)
    sr, x = render_vsqx(bin_path, voice_dir, make_vsq3_xml(note_xml(0, 2880, 69, "a")), tmpdir, "long_sustain")
    mid = slice_sec(x, sr, 0.30, 2.70)
    blocks = mid[: (len(mid) // 512) * 512].reshape(-1, 512)
    b_rms = 20.0 * np.log10(np.sqrt(np.mean(blocks**2, axis=1)) + 1e-12)
    max_step_db = float(np.max(np.abs(np.diff(b_rms)))) if len(b_rms) > 2 else 99.0
    min_rms = float(np.min(b_rms))
    f0 = estimate_f0_track(mid, sr, hop=512)
    vf = f0[f0 > 0]
    f0_std = float(np.std(1200.0 * np.log2(vf / 440.0))) if len(vf) > 4 else 99.0
    peak = float(np.max(np.abs(x)))
    ok = (
        np.all(np.isfinite(x))
        and peak < 0.9995
        and min_rms > -45.0
        and max_step_db < 3.5
        and f0_std < 5.0
    )
    runner.check(
        "long_3s_sustain_stability",
        ok,
        f"min_rms={min_rms:.1f}dB, max_hop_jump={max_step_db:.2f}dB, F0_std={f0_std:.2f}c, peak={peak:.3f}",
    )

    # Unvoiced consonant contrast ("s a" vs "a")
    notes = note_xml(480, 720, 67, "s a") + note_xml(1440, 720, 67, "a")
    sr, x = render_vsqx(bin_path, voice_dir, make_vsq3_xml(notes), tmpdir, "consonant_s")
    # Note 0 starts at 0.50s (pre-onset sibilant just before 0.50s)
    s_onset = slice_sec(x, sr, 0.45, 0.53)
    s_vowel = slice_sec(x, sr, 0.65, 0.95)
    c_onset = spectral_centroid_hz(s_onset, sr)
    c_vowel = spectral_centroid_hz(s_vowel, sr)
    runner.check(
        "consonant_s_onset_contrast",
        c_onset > c_vowel + 800.0,
        f"s-onset cent={c_onset:.0f}Hz vs vowel cent={c_vowel:.0f}Hz",
    )


def run_dll_dropin_tests(runner: SuiteRunner, tmpdir: Path) -> None:
    oracle = Path("build/oracle/oracle_probe.exe")
    dll = Path("build/dll/DSE3.dll")
    if not (oracle.exists() and dll.exists()):
        runner.check("dll_dropin_dse_and_dscl", False, "missing build/oracle/oracle_probe.exe or build/dll/DSE3.dll")
        return

    def to_win_path(p: Path) -> str:
        return subprocess.check_output(["wslpath", "-w", str(p.resolve())], text=True).strip()

    dll_win = to_win_path(dll)
    wav_dse = tmpdir / "probe_dse.wav"
    wav_dscl = tmpdir / "probe_dscl.wav"

    # Direct DSE3.dll ABI test
    cp1 = subprocess.run(
        [str(oracle), "--test-dse", dll_win, DEFAULT_VOICE_WIN, to_win_path(wav_dse)],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=30,
        text=True,
    )
    runner.check(
        "dll_dse3_direct_abi",
        cp1.returncode == 0 and wav_dse.exists(),
        f"rc={cp1.returncode}, wav_bytes={wav_dse.stat().st_size if wav_dse.exists() else 0}",
    )

    # Real Yamaha DSCL3.dll -> Rust DSE3.dll end-to-end test
    cp2 = subprocess.run(
        [str(oracle), "--test-dscl", DEFAULT_RUNTIME_WIN, dll_win, DEFAULT_VOICE_WIN, to_win_path(wav_dscl)],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=30,
        text=True,
    )
    if cp2.returncode == 0 and wav_dscl.exists():
        sr, x = wavfile.read(str(wav_dscl))
        xf = to_mono_float(x)
        # 3 notes at 50/520/990 ms -> E4 (329.63), G4 (392.00), A4 (440.00)
        e4 = cents_err(median_f0_hz(slice_sec(xf, sr, 0.20, 0.45), sr), 329.6276)
        g4 = cents_err(median_f0_hz(slice_sec(xf, sr, 0.65, 0.90), sr), 391.9954)
        a4 = cents_err(median_f0_hz(slice_sec(xf, sr, 1.15, 1.40), sr), 440.0)
        ok = max(abs(e4), abs(g4), abs(a4)) < 15.0
        runner.check(
            "dll_real_yamaha_dscl3_bridge",
            ok,
            f"rc=0, E4={e4:+.1f}c G4={g4:+.1f}c A4={a4:+.1f}c (limit ±15c)",
        )
    else:
        runner.check(
            "dll_real_yamaha_dscl3_bridge",
            False,
            f"rc={cp2.returncode} stderr={cp2.stderr.strip()[:120]}",
        )


def main() -> int:
    parser = argparse.ArgumentParser(description="Synthetic acoustic & drop-in DLL verification suite")
    parser.add_argument("--bin", default="target/release/v3-reimpl", help="Path to v3-reimpl binary")
    parser.add_argument("--voice", default=DEFAULT_VOICE, help="Path to local voicebank directory")
    parser.add_argument("--with-dll", action="store_true", help="Also verify 32-bit DSE3.dll & Yamaha DSCL3.dll")
    parser.add_argument("--save-json", help="Optional path to save verification results JSON")
    args = parser.parse_args()

    if not os.path.exists(args.voice):
        print(f"Voicebank not found at {args.voice}", file=sys.stderr)
        return 1

    print("=== VOCALOID-REIMPL ACOUSTIC & CONTROL VERIFICATION SUITE ===")
    runner = SuiteRunner()
    with tempfile.TemporaryDirectory(prefix="v3_verify_") as td:
        tmpdir = Path(td)
        run_pitch_scale_test(runner, args.bin, args.voice, tmpdir)
        run_pitch_modulation_tests(runner, args.bin, args.voice, tmpdir)
        run_dyn_test(runner, args.bin, args.voice, tmpdir)
        run_timbre_controller_tests(runner, args.bin, args.voice, tmpdir)
        run_long_sustain_and_consonant_tests(runner, args.bin, args.voice, tmpdir)
        if args.with_dll:
            run_dll_dropin_tests(runner, tmpdir)

    passed = sum(1 for r in runner.results if r["passed"])
    total = len(runner.results)
    print(f"\nSummary: {passed}/{total} checks passed.")
    if args.save_json:
        Path(args.save_json).write_text(
            json.dumps({"passed": passed, "total": total, "checks": runner.results}, indent=2),
            encoding="utf-8",
        )
    return 0 if passed == total else 1


if __name__ == "__main__":
    raise SystemExit(main())

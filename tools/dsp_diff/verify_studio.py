#!/usr/bin/env python3
"""Automated HTTP/API smoke verification for `v3-reimpl studio` GUI backend."""

import json
import os
import socket
import subprocess
import sys
import time
import urllib.request

VOICE_ROOT = "/mnt/d/Vocaloid/VoiceDB"


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def http_req(url: str, data: bytes | None = None, content_type: str = "application/json"):
    req = urllib.request.Request(url, data=data, method="POST" if data is not None else "GET")
    if data is not None:
        req.add_header("Content-Type", content_type)
    with urllib.request.urlopen(req, timeout=15) as resp:
        return resp.status, dict(resp.headers), resp.read()


def main() -> int:
    binary = sys.argv[1] if len(sys.argv) > 1 else "target/release/v3-reimpl"
    port = free_port()
    base = f"http://127.0.0.1:{port}"
    cmd = [binary, "studio", "--host", "127.0.0.1", "--port", str(port)]
    if os.path.isdir(VOICE_ROOT):
        cmd += ["--voice-dir", VOICE_ROOT]

    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        for _ in range(30):
            try:
                st, _, _ = http_req(f"{base}/api/health")
                if st == 200:
                    break
            except Exception:
                time.sleep(0.1)
        else:
            raise RuntimeError("Studio server failed to start in time")

        # 1. GET /
        st, _, html = http_req(f"{base}/")
        assert st == 200 and b"v3-reimpl Studio" in html and b"rollCanvas" in html
        print(f"[PASS] GET / ({len(html)} bytes embedded Studio UI)")

        # 2. GET /api/voices
        st, _, raw = http_req(f"{base}/api/voices")
        voices = json.loads(raw)["voices"]
        print(f"[PASS] GET /api/voices ({len(voices)} voicebanks)")

        # 3. POST /api/g2p
        st, _, raw = http_req(f"{base}/api/g2p", json.dumps({"lyrics": ["さ", "く", "ら"]}).encode("utf-8"))
        ph = json.loads(raw)["phonemes"]
        assert ph == ["s a", "k M", "4 a"], ph
        print(f"[PASS] POST /api/g2p -> {ph}")

        # 4. POST /api/vsqx/export -> POST /api/vsqx/parse roundtrip
        sample_proj = {
            "seq_name": "Studio Test",
            "bpm": 124,
            "tracks": [{
                "track_no": 0, "name": "Lead", "pan": 64, "vol": 0, "mute": False, "solo": False,
                "notes": [
                    {"tick": 0, "duration": 460, "note": 64, "lyric": "さ", "phonemes": "s a"},
                    {"tick": 480, "duration": 460, "note": 67, "lyric": "く", "phonemes": "k M"},
                    {"tick": 960, "duration": 460, "note": 69, "lyric": "ら", "phonemes": "4 a"},
                ],
                "controls": [{"tick": 0, "kind": "DYN", "value": 80}],
            }],
        }
        st, _, xml_bytes = http_req(f"{base}/api/vsqx/export", json.dumps(sample_proj).encode("utf-8"))
        assert st == 200 and b"<vsq3" in xml_bytes
        st, _, parsed_raw = http_req(f"{base}/api/vsqx/parse", xml_bytes, content_type="application/xml")
        parsed = json.loads(parsed_raw)
        assert parsed["seq_name"] == "Studio Test" and len(parsed["tracks"][0]["notes"]) == 3
        print("[PASS] POST /api/vsqx/export <-> /api/vsqx/parse roundtrip")

        # 5. POST /api/render (if local VoiceDB available)
        if voices:
            sample_proj["voice_dir"] = voices[0]["root_dir"]
            st, hdrs, wav_bytes = http_req(f"{base}/api/render", json.dumps(sample_proj).encode("utf-8"))
            assert st == 200 and wav_bytes[:4] == b"RIFF" and wav_bytes[8:12] == b"WAVE"
            print(f"[PASS] POST /api/render -> {len(wav_bytes)} B WAV (rtf={hdrs.get('X-Render-Rtf')}x, ms={hdrs.get('X-Render-Ms')})")

        print("\nSTUDIO GUI BACKEND VERIFICATION: ALL PASSED")
        return 0
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()


if __name__ == "__main__":
    raise SystemExit(main())

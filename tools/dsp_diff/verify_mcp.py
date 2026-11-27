#!/usr/bin/env python3
"""End-to-end stdio JSON-RPC 2.0 protocol verification for `v3-reimpl mcp`."""

import json
import os
import subprocess
import sys
import tempfile
import wave
from pathlib import Path

VOICE_ROOT = "/mnt/d/Vocaloid/VoiceDB"
IA_ROCKS = "/mnt/d/Vocaloid/VoiceDB/IA_ROCKS/BDREB7P2KTWKYDC5"
SAMPLE_VSQX = "/home/pentester/coding/codex_ida/vocaloid/artifacts/evals/codex-agent-from-zero-tuned.vsqx"


def rpc(proc: subprocess.Popen, req: dict) -> dict:
    proc.stdin.write(json.dumps(req) + "\n")
    proc.stdin.flush()
    line = proc.stdout.readline()
    if not line:
        raise RuntimeError(f"MCP server closed stdout unexpectedly (stderr={proc.stderr.read()})")
    return json.loads(line)


def main() -> int:
    binary = sys.argv[1] if len(sys.argv) > 1 else "target/release/v3-reimpl"
    cmd = [binary, "mcp"]
    if os.path.isdir(VOICE_ROOT):
        cmd += ["--voice-dir", VOICE_ROOT]

    proc = subprocess.Popen(
        cmd,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
    )
    try:
        # 1. initialize
        r1 = rpc(proc, {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05"}})
        assert r1["result"]["serverInfo"]["name"] == "vocaloid-reimpl", r1
        proc.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
        proc.stdin.flush()
        print("[PASS] initialize handshake")

        # 2. tools/list
        r2 = rpc(proc, {"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
        names = {t["name"] for t in r2["result"]["tools"]}
        expected = {"list_voices", "g2p_japanese", "inspect_vsqx", "render_vsqx", "render_mix", "sing_phrase", "create_vsqx"}
        assert expected.issubset(names), f"missing tools: {expected - names}"
        print(f"[PASS] tools/list ({len(names)} tools)")

        # 3. g2p_japanese
        r3 = rpc(proc, {
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "g2p_japanese", "arguments": {"lyrics": ["さ", "く", "ら", "を", "しゃ"]}},
        })
        assert not r3["result"]["isError"], r3
        g2p_out = json.loads(r3["result"]["content"][0]["text"])
        got_ph = [item["phonemes"] for item in g2p_out["items"]]
        assert got_ph == ["s a", "k M", "4 a", "o", "S a"], got_ph
        print(f"[PASS] g2p_japanese -> {got_ph}")

        # 4. create_vsqx (+ optional render if VoiceDB present)
        with tempfile.TemporaryDirectory() as td:
            out_vsqx = str(Path(td) / "mcp_test.vsqx")
            out_wav = str(Path(td) / "mcp_test.wav")
            args = {
                "out_vsqx": out_vsqx,
                "seq_name": "MCP Song",
                "bpm": 128,
                "notes": [
                    {"tick": 0, "duration": 460, "note": 64, "lyric": "さ"},
                    {"tick": 480, "duration": 460, "note": 67, "lyric": "く"},
                    {"tick": 960, "duration": 460, "note": 69, "lyric": "ら"},
                ],
                "controls": [{"tick": 0, "kind": "DYN", "value": 84}],
            }
            if os.path.isdir(IA_ROCKS):
                args["out_wav"] = out_wav
                args["voice_dir"] = IA_ROCKS
            r4 = rpc(proc, {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "create_vsqx", "arguments": args}})
            assert not r4["result"]["isError"], r4
            res4 = json.loads(r4["result"]["content"][0]["text"])
            assert res4["notes"] == 3 and os.path.isfile(out_vsqx), res4
            if os.path.isdir(IA_ROCKS):
                with wave.open(out_wav, "rb") as w:
                    assert w.getframerate() == 44100 and w.getnframes() > 40000
                print(f"[PASS] create_vsqx + render WAV ({res4['render']['realtime_factor']}x RT, peak={res4['render']['peak_dbfs']} dBFS)")
            else:
                print("[PASS] create_vsqx (XML verified)")

            # 5. inspect_vsqx on the just-created file
            r5 = rpc(proc, {"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "inspect_vsqx", "arguments": {"vsqx_path": out_vsqx}}})
            assert not r5["result"]["isError"], r5
            res5 = json.loads(r5["result"]["content"][0]["text"])
            assert res5["seq_name"] == "MCP Song" and res5["total_notes"] == 3, res5
            print("[PASS] inspect_vsqx roundtrip")

            # 6. list_voices & render_mix if local VoiceDB + multi-track VSQX exist
            if os.path.isdir(VOICE_ROOT):
                r6 = rpc(proc, {"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "list_voices", "arguments": {}}})
                assert not r6["result"]["isError"], r6
                vlist = json.loads(r6["result"]["content"][0]["text"])["voices"]
                assert len(vlist) >= 1, vlist
                print(f"[PASS] list_voices ({len(vlist)} voicebanks)")

            if os.path.isfile(SAMPLE_VSQX) and os.path.isdir(IA_ROCKS):
                mix_wav = str(Path(td) / "mcp_mix.wav")
                r7 = rpc(proc, {
                    "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                    "params": {"name": "render_mix", "arguments": {"vsqx_path": SAMPLE_VSQX, "voice_dir": IA_ROCKS, "out_wav": mix_wav}},
                })
                assert not r7["result"]["isError"], r7
                res7 = json.loads(r7["result"]["content"][0]["text"])
                with wave.open(mix_wav, "rb") as w:
                    assert w.getnchannels() == 2 and w.getframerate() == 44100 and w.getnframes() > 200000
                print(f"[PASS] render_mix stereo ({res7['duration_s']}s, {res7['realtime_factor']}x RT)")

        print("\nMCP SERVER VERIFICATION: ALL PASSED")
        return 0
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()


if __name__ == "__main__":
    raise SystemExit(main())

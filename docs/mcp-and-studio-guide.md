# MCP Server, Studio GUI & Drop-In `DSE3.dll` Integration Guide

`vocaloid-reimpl` ships as a **single zero-dependency Rust binary (`v3-reimpl`)** plus a **32-bit Windows drop-in `DSE3.dll`** (`build/dll/DSE3.dll`), all sharing the same `v3-dse` (`SMS v6.1`) synthesis engine and `v3-g2p` (100% `g2pa3_JPN.dll` parity) front-end.

---

## 1. Built-In Cross-Platform Studio GUI (`v3-reimpl studio`)

Launch the lightweight modern DAW Studio UI with a single command (zero Electron/Node/npm dependencies, `<10 ms` startup, works identically on Linux, WSL2, macOS, and Windows):

```bash
target/release/v3-reimpl studio --port 7860 --voice-dir /mnt/d/Vocaloid/VoiceDB
```

Then open **`http://127.0.0.1:7860`** in any modern browser (on WSL2, Windows Chrome/Edge automatically forwards `127.0.0.1:7860` with full WebAudio playback).

### Key Features
- **Interactive HTML5 Canvas Piano Roll**:
  - **Click** empty grid to add notes (snapped to `1/16`, `1/8`, or `1/4`).
  - **Drag** note body to transpose pitch / move timing; **drag right edge** to resize duration.
  - **Double-click** (or edit in the right-hand Note Inspector) to type Japanese hiragana, katakana, or romaji lyrics with **live `v3-g2p` X-SAMPA phoneme preview** (`さ -> s a`, `く -> k M`, `ら -> 4 a`).
  - Per-note expressive controls: `velocity`, `vibLen`, `vibType`, `bendDep`, `accent`, `decay`, `opening`.
- **Docked Expression / CC Automation Lane**:
  - Click-drag drawable curves for **`DYN`, `PIT`, `BRI`, `GEN`, `BRE`, `CLE`, `OPE`, `POR`** aligned directly to the Piano Roll timeline.
- **Full VSQ3/VSQ4 Roundtrip & Stereo Mix**:
  - **Import `.vsqx`** loads real multi-track VSQ3/VSQ4 projects directly into the Piano Roll with track switching.
  - **Save `.vsqx`** exports VOCALOID3 Editor-compatible VSQ3 XML (`VsqxProject::to_vsq3_xml`).
  - **Render & Play (`Space`)** / **Export `.wav`** renders via a persistent in-memory `VocaloidSession` (reusing cached voicebanks at `~12–26x` real-time) with live waveform visualization and optional **Stereo Mix** across all tracks.

### REST API Endpoints
| Endpoint | Method | Description |
| :--- | :---: | :--- |
| `/` | `GET` | Embedded single-page Studio GUI (`crates/cli/assets/studio.html`) |
| `/api/health` | `GET` | Engine health & version JSON |
| `/api/voices` | `GET` | Discover installed voicebanks under `--voice-dir` |
| `/api/g2p` | `POST` | Convert Japanese lyric(s) to VOCALOID3 X-SAMPA phonemes |
| `/api/vsqx/parse` | `POST` | Parse raw `.vsqx` XML into Studio track/note/CC JSON |
| `/api/vsqx/export` | `POST` | Export Studio JSON to valid VSQ3 `.vsqx` XML |
| `/api/render` | `POST` | Render mono track or stereo mix to `audio/wav` with `X-Render-Rtf` / `X-Peak-Dbfs` headers |

Automated API verification:
```bash
python3 tools/dsp_diff/verify_studio.py
```

---

## 2. Native Rust MCP Server (`v3-reimpl mcp`)

`v3-reimpl mcp` implements a standards-compliant **stdio JSON-RPC 2.0 Model Context Protocol (MCP)** server with zero external runtime dependencies and a persistent `VocaloidSession` voicebank cache.

### Available MCP Tools (7)
1. **`list_voices`** — Discover installed voicebanks (`voice_name`, `comp_id`, `root_dir`, `ddi_bytes`, `ddb_bytes`).
2. **`g2p_japanese`** — Batch Japanese hiragana/katakana/romaji → VOCALOID3 X-SAMPA conversion (`100%` `g2pa3_JPN.dll` parity).
3. **`inspect_vsqx`** — Inspect any VSQ3 or VSQ4 `.vsqx` (version, BPM, voices, tracks, note & CC counts).
4. **`render_vsqx`** — Render a specific vocal track to 44.1 kHz 16-bit mono WAV (`12–26x RT`).
5. **`render_mix`** — Render all active vocal tracks to an equal-power panned 44.1 kHz 16-bit **stereo WAV** honoring `<vsUnit>` `pan`, `vol` (`0.1 dB`), `mute`, `solo`, and auto-CompID resolution.
6. **`sing_phrase`** — Quick singing synthesis directly from `lyrics[]` + MIDI `notes[]` + `bpm`.
7. **`create_vsqx`** — Generate and write a valid VOCALOID3 Editor `.vsqx` file from JSON notes/CCs (with automatic G2P) and optionally render WAV in the same call.

### MCP Client Configuration (Claude Desktop / Codex / Cursor / Antigravity)

Add the following entry to your MCP client configuration (`mcpServers`):

```json
{
  "mcpServers": {
    "vocaloid-reimpl": {
      "command": "/path/to/vocaloid-reimpl/target/release/v3-reimpl",
      "args": ["mcp", "--voice-dir", "/mnt/d/Vocaloid/VoiceDB"]
    }
  }
}
```

### Integrating with `vocaloid-mcp` (Fast Native Render Backend)

If you use a legacy Windows GUI-automation MCP wrapper (such as `vocaloid-mcp` launching `VOCALOID3.exe` via PowerShell/Win32 dialogs), you can call `v3-reimpl` directly as a **fast headless preview / cross-platform render backend** (`12–26x RT`, no GUI lock or editor lease needed):

```bash
# Single track (machine-readable JSON summary)
v3-reimpl render-vsqx song.vsqx --voice /mnt/d/Vocaloid/VoiceDB/IA_ROCKS/BDREB7P2KTWKYDC5 \
  --track 0 --keep-lead-in --json -o lead.wav

# Multi-track stereo master mix (auto-resolves per-track CompID from <vVoiceTable>)
v3-reimpl render-mix song.vsqx --voice-dir /mnt/d/Vocaloid/VoiceDB \
  --keep-lead-in --json -o mix-stereo.wav
```

Automated MCP protocol verification:
```bash
python3 tools/dsp_diff/verify_mcp.py
```

---

## 3. Full-Song Real Yamaha `DSCL3.dll -> Rust DSE3.dll` Drop-In Verification

`build/dll/DSE3.dll` (compiled for `i686-pc-windows-gnu` with all 27 verified PE32 exports) embeds `StreamingSmsEngine`, which implements the full **`v6.1` DSP core** (dual pitch-layer morphing, `0.85^n` inter-unit continuity smoothing, `vexp1` vibrato, `bendDep`/`bendLen`/`risePort`/`fallPort` + lookahead `POR`, accent/decay phrasing, `V -> Sil` release, and harmonic-order OLA dispersion).

### Automated Full-Song Drop-In Test (Non-Destructive)

To run an entire real `.vsqx` song through **real Yamaha `DSCL3.dll` (`CRtSynthesis::OpenSynthesizer -> DoSynthesis -> CWaveFile`)** backed by our clean-room Rust `build/dll/DSE3.dll` without modifying your VOCALOID3 installation:

```bash
# 1. Dump compiled track events to binary VOCALOID3 NRPN packets
target/release/v3-reimpl dump-nrpn song.vsqx --track 0 --keep-lead-in -o build/bench/song_events.bin

# 2. Synthesize via real Yamaha DSCL3.dll -> Rust build/dll/DSE3.dll on Windows host
build/oracle/oracle_probe.exe --test-dscl-song \
  "D:\Vocaloid\Vocaloid3FE - for - reimpl" \
  "$(wslpath -w "$PWD/build/dll/DSE3.dll")" \
  "D:\Vocaloid\VoiceDB\IA_ROCKS\BDREB7P2KTWKYDC5" \
  "$(wslpath -w "$PWD/build/bench/song_events.bin")" \
  "$(wslpath -w "$PWD/build/bench/song_dscl_dropin.wav")" </dev/null

# 3. Quantitatively grade against original VOCALOID3 Editor reference WAV
python3 tools/dsp_diff/compare_wav.py reference.wav build/bench/song_dscl_dropin.wav --auto-align
```

### Verified Full-Song Drop-In Results (`DSCL3.dll -> Rust DSE3.dll` vs Original `DSE3.dll`)
| Song | Length | NRPN Events | F0 med | `<=50c` | V/UV F1 | MCD (dB) | LSD (dB) | EnvLSD (dB) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `codex-agent-from-zero-tuned` (`IA_ROCKS`) | 16.72s | 104 | `13.9c` | `89.8%` | `96.0%` | `51.90` | `13.25` | `9.37` |
| `hatsuyuki-platform` Lead (`IA_ROCKS`) | 29.24s | 56 | `10.6c` | `92.6%` | `96.6%` | `49.57` | `12.14` | `8.79` |

### Safe Manual Audition Inside `VOCALOID3.exe` (Optional)
If you wish to audition `build/dll/DSE3.dll` directly inside the Windows `VOCALOID3.exe` GUI:
1. **Always back up** your original `DSE3.dll` first (e.g. copy `DSE3.dll` -> `DSE3.dll.orig` in a separate working copy of the runtime folder, never overwrite your sole reference copy).
2. Copy `build/dll/DSE3.dll` alongside `VOCALOID3.exe` and `DSCL3.dll`.
3. Launch `VOCALOID3.exe`, open any `.vsqx`, and play/export. Restore `DSE3.dll.orig` when finished.

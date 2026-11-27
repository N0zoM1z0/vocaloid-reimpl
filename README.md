# vocaloid-reimpl

A clean-room **Rust** reimplementation of the **VOCALOID3** synthesis stack (`Vsq3` → `g2pa3` → `dbm3` → `DSCL3` → `DSE3` + `DSE3_DFT`), designed with two first-class delivery targets:

1. **Cross-platform headless CLI, native MCP server, Studio GUI & embeddable Rust library** (`v3-reimpl`) — fast offline/streaming synthesis (`15–26x RT`), multi-track stereo mix export, built-in zero-dependency dark-mode Piano Roll Studio (`v3-reimpl studio`), and stdio JSON-RPC 2.0 MCP server (`v3-reimpl mcp`) without the legacy 32-bit Windows MFC editor.
2. **Drop-in 32-bit Windows `DSE3.dll` compatibility shim** (`v3-dse-ffi`) — exposes all 27 verified PE32 C exports of `DSE3.dll` over the same `SMS v6.1` Rust DSP core, verified live underneath real Yamaha `DSCL3.dll` on full songs (`MCD = 49.57 dB`, `<=50c = 92.6%`, `V/UV F1 = 96.6%`).

> **Philosophy:** *Get a clean end-to-end vertical slice singing first, then converge iteratively toward original `DSE3.dll` fidelity using automated differential verification.*

## Workspace Layout

```text
vocaloid-reimpl/
├── crates/
│   ├── core/       # Shared domain model, timing, PCM WAV I/O, errors
│   ├── vsqx/       # VSQ3/VSQ4 project model & XML codec (replaces Vsq3.dll)
│   ├── g2p/        # Grapheme-to-phoneme conversion (replaces g2pa3_*.dll)
│   ├── dbm/        # Read-only .vvd/.ddi/.ddb/.ved/.aic parser (replaces dbm3.dll)
│   ├── daisy/      # Score -> Daisy MIDI event compiler (replaces DSCL3.dll)
│   ├── dse/        # Pull-based 256-sample DSP synthesis engine (replaces DSE3.dll + DSE3_DFT.dll)
│   ├── dse-ffi/    # 32-bit Windows DSE3.dll C-ABI cdylib + dse3.def
│   └── cli/        # Headless CLI binary (`v3-reimpl`)
├── oracle/         # Thin 32-bit x86 Windows C oracle harness (MinGW cross-compiled)
├── tools/
│   ├── ida/        # Autonomous headless IDA Pro 9.3 IDAPython batch scripts
│   └── dsp_diff/   # Python (numpy/scipy) time-domain SNR & STFT LSD audio comparator
├── scripts/        # WSL2 wrappers (`ida-headless.sh`, `build-oracle.sh`)
├── docs/           # Architecture, PE32 binary inventory, and clean-room RE notes
└── ROADMAP.md      # Phased implementation roadmap & verification gates
```

## Quick Start

### Build & Test (Linux / WSL2 / macOS / Windows)

```bash
cargo test --workspace
cargo run -p v3-cli -- info
cargo run -p v3-cli -- render-smoke /tmp/v3-smoke.wav
```

### Launch the Built-In Cross-Platform Studio GUI

```bash
cargo build --release --bin v3-reimpl
target/release/v3-reimpl studio --port 7860 --voice-dir /path/to/VoiceDB
# Open http://127.0.0.1:7860 in any browser (Piano Roll, CC curves, live G2P, VSQX load/save, WAV playback)
```

### Run the Native Stdio MCP Server

```bash
target/release/v3-reimpl mcp --voice-dir /path/to/VoiceDB
```

### Render Single Track or Multi-Track Stereo Mix

```bash
target/release/v3-reimpl render-vsqx song.vsqx --voice /path/to/VoiceDB/IA_ROCKS/BDREB7P2KTWKYDC5 -o lead.wav
target/release/v3-reimpl render-mix song.vsqx --voice-dir /path/to/VoiceDB -o mix-stereo.wav
```

### Inspect Local Projects & Voicebanks

```bash
cargo run -p v3-cli -- inspect-vsqx /path/to/song.vsqx
cargo run -p v3-cli -- inspect-db /path/to/VoiceDB/IA/<CompID>
```

### Build 32-bit Windows Differential Oracle (from WSL2)

```bash
./scripts/build-oracle.sh
```

### Run Headless IDA Pro 9.3 Analysis (from WSL2, no GUI)

```bash
mkdir -p re-cache
./scripts/ida-headless.sh \
  "/mnt/d/Vocaloid/Vocaloid3FE - for - reimpl/dbm3.dll" \
  tools/ida/dump_exports_and_funcs.py \
  "$(wslpath -w re-cache/dbm3-inventory.json)"
```

## Documentation

- [Roadmap](ROADMAP.md) — phased execution plan, milestones, and fidelity gates.
- [MCP Server, Studio GUI & Drop-In Guide](docs/mcp-and-studio-guide.md) — Studio UI, MCP client config, `render-mix`, and full-song `DSCL3.dll` drop-in verification.
- [DSP Optimizations & Experiments](docs/dsp-optimizations-and-experiments.md) — Quantitative Judge v2 benchmarks (`v6.1`: 4-track `MCD 51.15 dB`, 13-track `MCD 56.01 dB` at `18.4x RT`) and clean-room DSP analysis.
- [Architecture](docs/architecture.md) — crate dependency graph, real-time/GUI/FFI extension design, and original-module mapping.
- [Binary Inventory](docs/binary-inventory.md) — pinned PE32 SHA-256 fingerprints, export tables, and RE progress tracker.
- [Reverse Engineering Workflow](docs/reverse-engineering/README.md) — headless IDA Pro 9.3 workflow, differential oracle rules, and clean-room boundaries.

## Legal & Clean-Room Boundary

- This repository contains **zero** vendor binaries, voicebank data, activation artifacts, or raw decompiled vendor source code.
- Local voicebanks (`.vvd`/`.ddi`/`.ddb`) and target binaries are referenced read-only on the developer's own machine and excluded via `.gitignore`.
- No DRM, registry licensing checks, or activation mechanisms are bypassed or patched.

## License

[MIT](LICENSE)

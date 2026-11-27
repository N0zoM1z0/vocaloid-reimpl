# vocaloid-reimpl

A clean-room **Rust** reimplementation of the **VOCALOID3** synthesis stack (`Vsq3` → `g2pa3` → `dbm3` → `DSCL3` → `DSE3` + `DSE3_DFT`), designed with two first-class delivery targets:

1. **Cross-platform headless CLI & embeddable Rust library** (`v3-reimpl`) — fast offline/streaming synthesis without the legacy 32-bit Windows MFC editor, structured cleanly for future modern GUIs, DAW plugins (CLAP/VST3), or MCP backends.
2. **Drop-in 32-bit Windows `DSE3.dll` compatibility shim** (`v3-dse-ffi`) — exposes the 27 observed PE32 C exports of `DSE3.dll` over the same Rust DSP core.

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
- [Architecture](docs/architecture.md) — crate dependency graph, real-time/GUI/FFI extension design, and original-module mapping.
- [Binary Inventory](docs/binary-inventory.md) — pinned PE32 SHA-256 fingerprints, export tables, and RE progress tracker.
- [Reverse Engineering Workflow](docs/reverse-engineering/README.md) — headless IDA Pro 9.3 workflow, differential oracle rules, and clean-room boundaries.

## Legal & Clean-Room Boundary

- This repository contains **zero** vendor binaries, voicebank data, activation artifacts, or raw decompiled vendor source code.
- Local voicebanks (`.vvd`/`.ddi`/`.ddb`) and target binaries are referenced read-only on the developer's own machine and excluded via `.gitignore`.
- No DRM, registry licensing checks, or activation mechanisms are bypassed or patched.

## License

[MIT](LICENSE)

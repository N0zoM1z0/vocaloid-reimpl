# Architecture

## Design Goals

1. **CLI-first, GUI-ready core:** All score, database, compilation, and DSP logic lives in pure Rust library crates with zero UI or OS-specific registry coupling.
2. **Pull-based streaming DSP:** `v3-dse` exposes a `StepSynthesizer` trait rendering fixed 256-sample blocks (`DSE_FRAME_SAMPLES = 256`). This single abstraction simultaneously serves:
   - Offline batch rendering (`v3-cli`)
   - Drop-in 32-bit Windows `DSE3.dll` (`v3-dse-ffi` → `DSEDoStepSynthesis`)
   - Future real-time GUI playback, audio plugins (CLAP/VST3), or MCP backends
3. **Clean separation from reverse-engineering harnesses:** Platform-specific 32-bit Windows probes live under `oracle/`, headless IDA scripts under `tools/ida/`, and audio metrics under `tools/dsp_diff/`.

## Crate Dependency Graph

```text
                    ┌──────────────┐        ┌──────────────────┐
                    │    v3-cli    │        │    v3-dse-ffi    │
                    │ (CLI binary) │        │ (32-bit DSE3.dll)│
                    └──────┬───────┘        └────────┬─────────┘
                           │                         │
            ┌──────────────┼──────────┬──────────────┤
            ▼              ▼          ▼              ▼
      ┌──────────┐   ┌──────────┐  ┌──────────┐  ┌──────────┐
      │ v3-vsqx  │   │  v3-g2p  │  │ v3-daisy │  │  v3-dse  │
      └────┬─────┘   └────┬─────┘  └────┬─────┘  └────┬─────┘
           │              │             │             │
           │              │        ┌────┴─────────────┤
           │              │        ▼                  ▼
           │              │  ┌──────────┐       ┌──────────┐
           └──────────────┴─►│ v3-core  │◄──────│  v3-dbm  │
                             └──────────┘       └──────────┘
```

## Mapping to Original VOCALOID3 Modules

| Original Binary | Role | Replacement Crate | Notes |
| --- | --- | --- | --- |
| `Vsq3.dll` + `xerces-c_3_1.dll` | VSQ3/VSQ4 XML DOM & validation | `v3-vsqx` | Pure Rust XML codec; no MSVC9 `std::wstring` ABI dependency |
| `g2pa3_JPN.dll` (+ `ENG`/`CHS`/`KOR`/`ESP`) | Lyric-to-phoneme conversion | `v3-g2p` | Trait-based `Phonemizer`, Japanese first |
| `dbm3.dll` + DSE DB I/O | `.vvd` / `.ddi` / `.ddb` / `expdbdir` access | `v3-dbm` | Direct filesystem path loading; no Windows registry requirement |
| `DSCL3.dll` | `CxDaisyMidiFile` + `CRtSynthesis` | `v3-daisy` | Compiles musical parts & control curves into `DaisyStream` |
| `DSE3.dll` | Core concatenative & spectral DSP | `v3-dse` | Pull-based 256-sample `DseEngine` |
| `DSE3_DFT.dll` | Intel MKL DFTI (`DftiComputeForward/Backward`) | `v3-dse` (`realfft`/`rustfft`) | Eliminates 24 MB vendor FFT DLL |
| `DSE3.dll` PE32 C ABI | Export surface for `DSCL3.dll` / `VOCALOID3.exe` | `v3-dse-ffi` | `cdylib` + `dse3.def`, cross-compiled to `i686-pc-windows-gnu` |
| `VOCALOID3.exe` / `vedit3.dll` | Legacy MFC GUI | *Out of scope* | Replaced by `v3-cli`; future modern GUI can embed `v3-*` directly |

## Future Extension Points

- **Modern Desktop GUI (e.g. Tauri or `egui`)**: Depend directly on `v3-vsqx`, `v3-g2p`, `v3-dbm`, `v3-daisy`, and `v3-dse`; run `StepSynthesizer::render_frame` on an audio callback thread (`cpal`) fed by lock-free event rings.
- **MCP / Node Integration**: Add a thin `crates/napi` or invoke `v3-reimpl` as a fast stateless subprocess, replacing slow Windows GUI export automation.
- **DAW Plugin (CLAP / VST3)**: Wrap `v3-dse` inside `nih-plug` with zero changes to DSP code.

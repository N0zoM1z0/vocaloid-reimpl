# Reverse-Engineering Workflow & Clean-Room Rules

## Headless Analysis Stack

All binary inspection runs headlessly from WSL2 against the Windows host tools—no GUI
interaction is required:

1. **IDA Pro 9.3 (`idat.exe -A`)** via [`scripts/ida-headless.sh`](../../scripts/ida-headless.sh)
   and batch scripts in [`tools/ida/`](../../tools/ida/).
   - Works directly on existing `.i64` databases (`DSE3.dll.i64`, `DSCL3.dll.i64`,
     `Vsq3.dll.i64`) or raw `.dll` files (`dbm3.dll`, `g2pa3_JPN.dll`).
   - Supports switching targets with a single shell command.
2. **32-bit Windows Differential Oracle** (`oracle/src/oracle_probe.c`), cross-compiled
   with `i686-w64-mingw32-gcc` and executed directly on the Windows host from WSL2.
3. **Python DSP Diff Lab** (`tools/dsp_diff/compare_wav.py`) for quantitative SNR and
   STFT Log-Spectral Distance checks.

## Documentation & Clean-Room Policy

- **Raw decompiled pseudocode stays local** inside `re-cache/` (gitignored).
- **Committed notes in `docs/reverse-engineering/`** document only clean-room
  specifications: data layouts, state machines, mathematical DSP models, ABI calling
  conventions, and verification test vectors.
- **No DRM / activation tampering:** Never patch, spoof, or bypass vendor activation or
  licensing checks. Our clean-room engine reads legitimate local voicebank files directly
  by path.

## Planned Specification Notes

As each phase progresses, add focused specs here:

- `01-dse3-abi.md` — Exact x86 calling conventions and struct layouts for `DSE3.dll` exports
- `02-vvd-ddi-ddb-format.md` — Binary format of `.vvd`, `.ddi`, `.ddb`, and `expdbdir`
- `03-daisy-event-stream.md` — `CDaisyMidiBuffer` framing and `CxDaisyMidiFile` encoding rules
- `04-dse3-dsp-pipeline.md` — Unit selection, F0/expression modeling, spectral/EpR synthesis

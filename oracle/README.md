# Differential Oracle Harness (`oracle/`)

Thin 32-bit x86 Windows C programs compiled with `i686-w64-mingw32-gcc` from WSL2.

## Purpose

When reverse engineering `dbm3.dll`, `DSCL3.dll`, and `DSE3.dll`, we need repeatable
ground-truth artifacts from the original binaries on the Windows host:

- Exported function probes and struct-size checks
- `CDaisyMidiBuffer` byte dumps produced by `CxDaisyMidiFile::EncodeMusicalPart`
- Reference 256-sample PCM frame dumps produced by `DSEDoStepSynthesis`

The oracle harness is strictly read-only and never patches activation checks or
redistributes proprietary voice data.

## Build

```bash
./scripts/build-oracle.sh
```

Output binary: `build/oracle/oracle_probe.exe`.

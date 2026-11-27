# Headless IDA Pro 9.3 Automation (`tools/ida/`)

All reverse engineering in this repository runs headlessly via `idat.exe -A` from
WSL2 (no GUI clicks required).

## Scripts

- [`dump_exports_and_funcs.py`](dump_exports_and_funcs.py): Exports all entry points,
  function ranges, and demangled names to a JSON inventory.
- [`decompile_targets.py`](decompile_targets.py): Runs Hex-Rays batch decompilation
  on a comma-separated list of function names or hex addresses (`0x...`) and writes
  clean `.c` output.

## Examples

```bash
# Dump all exports and functions from dbm3.dll into re-cache/dbm3-inventory.json
mkdir -p re-cache
./scripts/ida-headless.sh \
  "/mnt/d/Vocaloid/Vocaloid3FE - for - reimpl/dbm3.dll" \
  tools/ida/dump_exports_and_funcs.py \
  "$(wslpath -w re-cache/dbm3-inventory.json)"

# Decompile specific exports from DSE3.dll.i64
./scripts/ida-headless.sh \
  "/mnt/d/Vocaloid/Vocaloid3FE - for - reimpl/DSE3.dll.i64" \
  tools/ida/decompile_targets.py \
  "$(wslpath -w re-cache/dse3-decompiled.c)" \
  "DSECreate,DSESetDBMPath,DSESetVVoiceTable,DSEDoStepSynthesis"
```

Keep raw decompiled dumps inside `re-cache/` (gitignored). Commit only clean-room
specifications and documented notes under `docs/reverse-engineering/`.

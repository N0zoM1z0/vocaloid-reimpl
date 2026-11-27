#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${ROOT_DIR}/build/oracle"
mkdir -p "${OUT_DIR}"

i686-w64-mingw32-gcc \
  -std=c11 \
  -O2 \
  -Wall \
  -Wextra \
  -Werror \
  -municode \
  -static \
  -o "${OUT_DIR}/oracle_probe.exe" \
  "${ROOT_DIR}/oracle/src/oracle_probe.c"

echo "Built ${OUT_DIR}/oracle_probe.exe"

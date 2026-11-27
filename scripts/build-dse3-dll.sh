#!/usr/bin/env bash
set -euo pipefail

# Cross-compile the drop-in 32-bit Windows DSE3.dll compatibility shim from WSL2/Linux.
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${ROOT_DIR}/build/dll"
mkdir -p "${OUT_DIR}"

cargo build --release -p v3-dse-ffi --target i686-pc-windows-gnu
cp "${ROOT_DIR}/target/i686-pc-windows-gnu/release/dse3.dll" "${OUT_DIR}/DSE3.dll"
file "${OUT_DIR}/DSE3.dll"
echo "Built drop-in 32-bit Windows DLL -> ${OUT_DIR}/DSE3.dll"

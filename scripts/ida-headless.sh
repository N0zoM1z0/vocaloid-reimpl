#!/usr/bin/env bash
set -euo pipefail

# Run IDA Pro 9.3 in autonomous headless mode (`idat.exe -A`) from WSL2.
#
# Usage:
#   ./scripts/ida-headless.sh <target.i64|target.dll> <script.py> [script args...]
#
# Environment overrides:
#   IDA_DIR   Path to IDA Pro 9.3 installation in WSL
#             (default: "/mnt/d/Sec-Tools/Reverse/IDA Pro 9.3")
#   IDA_LOG   Optional log path (default: build/ida/idat.log)

if [[ $# -lt 2 ]]; then
  echo "Usage: $0 <target.i64|target.dll> <script.py> [script args...]" >&2
  exit 2
fi

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IDA_DIR="${IDA_DIR:-/mnt/d/Sec-Tools/Reverse/IDA Pro 9.3}"
IDAT="${IDA_DIR}/idat.exe"

if [[ ! -x "${IDAT}" ]]; then
  echo "error: idat.exe not found at ${IDAT}" >&2
  exit 1
fi

TARGET_WSL="$1"
SCRIPT_WSL="$2"
shift 2

TARGET_WIN="$(wslpath -w "${TARGET_WSL}")"
SCRIPT_WIN="$(wslpath -w "${SCRIPT_WSL}")"

mkdir -p "${ROOT_DIR}/build/ida" "${ROOT_DIR}/re-cache"
LOG_WSL="${IDA_LOG:-${ROOT_DIR}/build/ida/idat.log}"
LOG_WIN="$(wslpath -w "${LOG_WSL}")"

EXTRA_ARGS=()
# If opening a raw binary instead of an existing .i64, store the generated .i64 in re-cache/
# so the reference installation directory stays clean.
if [[ "${TARGET_WSL,,}" != *.i64 ]]; then
  BASENAME="$(basename "${TARGET_WSL}")"
  IDB_WIN="$(wslpath -w "${ROOT_DIR}/re-cache/${BASENAME}.i64")"
  EXTRA_ARGS+=("-o${IDB_WIN}")
fi

# Build the -S argument string: "<script> arg1 arg2 ..."
SCRIPT_INVOCATION="${SCRIPT_WIN}"
for arg in "$@"; do
  SCRIPT_INVOCATION+=" ${arg}"
done

# Redirect stdin from /dev/null so WSL2 Windows interop never stalls waiting for console input.
exec "${IDAT}" -A "${EXTRA_ARGS[@]}" -L"${LOG_WIN}" -S"${SCRIPT_INVOCATION}" "${TARGET_WIN}" </dev/null

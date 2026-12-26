#!/usr/bin/env bash
set -euo pipefail

# Build release binary for Linux / macOS.
# Outputs dist/ffmpeg-client-<os>-<arch>
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
cd "${REPO_DIR}"

if ! command -v cargo >/dev/null 2>&1; then
  echo "error: cargo not found. Install Rust via https://rustup.rs" >&2
  exit 1
fi

OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
ARCH="$(uname -m)"
OUT_DIR="${REPO_DIR}/dist"
mkdir -p "${OUT_DIR}"

echo "Building ffmpeg-client (release) for ${OS}-${ARCH}..."
cargo build --release --locked 2>/dev/null || cargo build --release

BIN="target/release/ffmpeg-client"
DEST="${OUT_DIR}/ffmpeg-client-${OS}-${ARCH}"
cp "${BIN}" "${DEST}"
chmod +x "${DEST}"
echo "Done: ${DEST}"

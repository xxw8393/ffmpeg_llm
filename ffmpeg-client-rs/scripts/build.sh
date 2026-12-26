#!/usr/bin/env bash
set -euo pipefail

# Build release binary for Linux / macOS.
# Usage:
#   ./scripts/build.sh                 # lightweight single binary
#   ./scripts/build.sh --with-ffmpeg   # bundle full ffmpeg + ffprobe alongside binary
WITH_FFMPEG=0
for arg in "$@"; do
  case "$arg" in
    --with-ffmpeg) WITH_FFMPEG=1 ;;
  esac
done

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

if [ "${WITH_FFMPEG}" -eq 1 ]; then
  if ! command -v ffmpeg >/dev/null 2>&1 || ! command -v ffprobe >/dev/null 2>&1; then
    echo "error: --with-ffmpeg requires ffmpeg and ffprobe in PATH." >&2
    echo "  Linux: sudo apt-get install -y ffmpeg" >&2
    echo "  macOS: brew install ffmpeg" >&2
    exit 1
  fi
  BUNDLE_DIR="${OUT_DIR}/ffmpeg-client-${OS}-${ARCH}-with-ffmpeg"
  rm -rf "${BUNDLE_DIR}"
  mkdir -p "${BUNDLE_DIR}"
  cp "${BIN}" "${BUNDLE_DIR}/ffmpeg-client"
  cp "$(command -v ffmpeg)" "${BUNDLE_DIR}/ffmpeg"
  cp "$(command -v ffprobe)" "${BUNDLE_DIR}/ffprobe"
  chmod +x "${BUNDLE_DIR}/ffmpeg-client" "${BUNDLE_DIR}/ffmpeg" "${BUNDLE_DIR}/ffprobe"
  tar -czf "${BUNDLE_DIR}.tar.gz" -C "${OUT_DIR}" "ffmpeg-client-${OS}-${ARCH}-with-ffmpeg"
  echo "Done: ${BUNDLE_DIR}.tar.gz"
fi

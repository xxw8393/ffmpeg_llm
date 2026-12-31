#!/usr/bin/env bash
# Download a static full-featured FFmpeg for macOS or Linux and print its bin dir.
# stdout carries only that path; all progress goes to stderr.
set -euo pipefail

OUT_DIR="${1:-${TMPDIR:-/tmp}/ffmpeg-llm-full}"
mkdir -p "${OUT_DIR}"

need_filters=(subtitles drawtext delogo)

# Match in-process: `printf | grep -q` under pipefail reports a false miss
# when grep exits early on a long listing and printf gets SIGPIPE.
contains() {
  case "$1" in
    *"$2"*) return 0 ;;
    *) return 1 ;;
  esac
}

assert_full() {
  local bin_dir="$1"
  local ffmpeg="${bin_dir}/ffmpeg"
  local ffprobe="${bin_dir}/ffprobe"
  if [ ! -x "${ffmpeg}" ] || [ ! -x "${ffprobe}" ]; then
    echo "error: ffmpeg/ffprobe missing in ${bin_dir}" >&2
    return 1
  fi
  local filters encoders need
  filters="$("${ffmpeg}" -hide_banner -filters 2>&1 || true)"
  for need in "${need_filters[@]}"; do
    if ! contains "${filters}" "${need}"; then
      echo "error: full FFmpeg is missing filter: ${need}" >&2
      return 1
    fi
  done
  encoders="$("${ffmpeg}" -hide_banner -encoders 2>&1 || true)"
  if ! contains "${encoders}" 'libx264'; then
    echo "error: full FFmpeg is missing libx264" >&2
    return 1
  fi
  echo "Verified full FFmpeg at ${bin_dir}" >&2
}

find_bin_dir() {
  local root="$1"
  local hit
  hit="$(find "${root}" -type f -name ffmpeg | head -n 1 || true)"
  if [ -z "${hit}" ]; then
    return 1
  fi
  local dir
  dir="$(dirname "${hit}")"
  if [ -f "${dir}/ffprobe" ]; then
    printf '%s\n' "${dir}"
    return 0
  fi
  return 1
}

if existing="$(find_bin_dir "${OUT_DIR}")"; then
  chmod +x "${existing}/ffmpeg" "${existing}/ffprobe" || true
  if assert_full "${existing}"; then
    printf '%s\n' "${existing}"
    exit 0
  fi
fi

OS="$(uname -s)"
ARCH="$(uname -m)"
TMP="${OUT_DIR}/download"
mkdir -p "${TMP}"

download() {
  local url="$1"
  local dest="$2"
  echo "Downloading ${url}" >&2
  curl -fL --retry 3 --retry-delay 4 -A "ffmpeg-llm-pack" -o "${dest}" "${url}"
}

extract_zip_bins() {
  local zip="$1"
  local dest="$2"
  mkdir -p "${dest}"
  python3 - "${zip}" "${dest}" << 'PY'
import sys, zipfile
from pathlib import Path
zf = zipfile.ZipFile(sys.argv[1])
zf.extractall(sys.argv[2])
PY
}

BIN_DIR=""
if [ "${OS}" = "Linux" ]; then
  URL="https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-n9.1-latest-linux64-gpl-9.1.tar.xz"
  ARCHIVE="${TMP}/ffmpeg-linux.tar.xz"
  if ! download "${URL}" "${ARCHIVE}"; then
    URL="https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-gpl.tar.xz"
    download "${URL}" "${ARCHIVE}"
  fi
  tar -xJf "${ARCHIVE}" -C "${TMP}"
  BIN_DIR="$(find_bin_dir "${TMP}")"
elif [ "${OS}" = "Darwin" ]; then
  if [ "${ARCH}" != "arm64" ] && [ "${ARCH}" != "aarch64" ]; then
    echo "error: complete macOS package currently targets Apple Silicon (arm64)" >&2
    exit 1
  fi
  FF_ZIP="${TMP}/ffmpeg.zip"
  FP_ZIP="${TMP}/ffprobe.zip"
  if download "https://ffmpeg.martin-riedl.de/redirect/latest/macos/arm64/release/ffmpeg.zip" "${FF_ZIP}" \
    && download "https://ffmpeg.martin-riedl.de/redirect/latest/macos/arm64/release/ffprobe.zip" "${FP_ZIP}"; then
    extract_zip_bins "${FF_ZIP}" "${TMP}/ffmpeg-mac"
    extract_zip_bins "${FP_ZIP}" "${TMP}/ffprobe-mac"
    mkdir -p "${OUT_DIR}/bin"
    FF_BIN="$(find "${TMP}/ffmpeg-mac" -type f -name ffmpeg | head -n 1)"
    FP_BIN="$(find "${TMP}/ffprobe-mac" -type f -name ffprobe | head -n 1)"
    cp "${FF_BIN}" "${OUT_DIR}/bin/ffmpeg"
    cp "${FP_BIN}" "${OUT_DIR}/bin/ffprobe"
    chmod +x "${OUT_DIR}/bin/ffmpeg" "${OUT_DIR}/bin/ffprobe"
    xattr -cr "${OUT_DIR}/bin/ffmpeg" "${OUT_DIR}/bin/ffprobe" 2>/dev/null || true
    BIN_DIR="${OUT_DIR}/bin"
  else
    echo "martin-riedl download failed, falling back to osxexperts" >&2
    download "https://www.osxexperts.net/ffmpeg91arm.zip" "${FF_ZIP}"
    download "https://www.osxexperts.net/ffprobe91arm.zip" "${FP_ZIP}"
    extract_zip_bins "${FF_ZIP}" "${TMP}/ffmpeg-mac"
    extract_zip_bins "${FP_ZIP}" "${TMP}/ffprobe-mac"
    mkdir -p "${OUT_DIR}/bin"
    FF_BIN="$(find "${TMP}/ffmpeg-mac" -type f \( -name ffmpeg -o -name ffmpeg91arm \) | head -n 1)"
    FP_BIN="$(find "${TMP}/ffprobe-mac" -type f \( -name ffprobe -o -name ffprobe91arm \) | head -n 1)"
    cp "${FF_BIN}" "${OUT_DIR}/bin/ffmpeg"
    cp "${FP_BIN}" "${OUT_DIR}/bin/ffprobe"
    chmod +x "${OUT_DIR}/bin/ffmpeg" "${OUT_DIR}/bin/ffprobe"
    xattr -cr "${OUT_DIR}/bin/ffmpeg" "${OUT_DIR}/bin/ffprobe" 2>/dev/null || true
    codesign -s - --force "${OUT_DIR}/bin/ffmpeg" "${OUT_DIR}/bin/ffprobe" 2>/dev/null || true
    BIN_DIR="${OUT_DIR}/bin"
  fi
else
  echo "error: unsupported OS ${OS}" >&2
  exit 1
fi

if [ -z "${BIN_DIR}" ]; then
  echo "error: ffmpeg/ffprobe not found after extract" >&2
  exit 1
fi
chmod +x "${BIN_DIR}/ffmpeg" "${BIN_DIR}/ffprobe"
assert_full "${BIN_DIR}"
printf '%s\n' "${BIN_DIR}"

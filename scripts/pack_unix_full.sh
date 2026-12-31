#!/usr/bin/env bash
# Assemble macOS / Linux complete packages.
# --flavor rust : Rust binary, no Python scripts
# --flavor py   : Python scripts, no Rust binary
# --flavor both : pack both (default)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CLIENT=""
FFMPEG_BIN_DIR=""
ASR_BIN=""
FLAVOR="both"

while [ $# -gt 0 ]; do
  case "$1" in
    --client) CLIENT="$2"; shift 2 ;;
    --ffmpeg-bin-dir) FFMPEG_BIN_DIR="$2"; shift 2 ;;
    --asr-bin) ASR_BIN="$2"; shift 2 ;;
    --flavor) FLAVOR="$2"; shift 2 ;;
    *) echo "unknown arg: $1" >&2; exit 2 ;;
  esac
done

OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
ARCH="$(uname -m)"
case "${ARCH}" in
  x86_64|amd64) ARCH_TAG="x86_64" ;;
  arm64|aarch64) ARCH_TAG="arm64" ;;
  *) ARCH_TAG="${ARCH}" ;;
esac
PLATFORM="${OS}-${ARCH_TAG}"
if [ "${OS}" = "darwin" ]; then
  PLATFORM="macos-${ARCH_TAG}"
fi

if [ -z "${CLIENT}" ]; then
  CLIENT="${ROOT}/ffmpeg-client-rs/target/release/ffmpeg-client"
fi
if [ -z "${ASR_BIN}" ]; then
  if [ -x "${ROOT}/dist/unix-runtime/funasr-mnn" ]; then
    ASR_BIN="${ROOT}/dist/unix-runtime/funasr-mnn"
  else
    ASR_BIN="${ROOT}/funasr-mnn/build/funasr-mnn"
  fi
fi

if [ -z "${FFMPEG_BIN_DIR}" ] || [ ! -x "${FFMPEG_BIN_DIR}/ffmpeg" ] || [ ! -x "${FFMPEG_BIN_DIR}/ffprobe" ]; then
  echo "error: --ffmpeg-bin-dir must contain executable ffmpeg and ffprobe" >&2
  exit 1
fi
if [ ! -x "${ASR_BIN}" ]; then
  echo "error: missing funasr-mnn: ${ASR_BIN}" >&2
  exit 1
fi

FILTERS="$("${FFMPEG_BIN_DIR}/ffmpeg" -hide_banner -filters 2>&1 || true)"
for need in subtitles drawtext delogo; do
  case "${FILTERS}" in
    *"${need}"*) ;;
    *)
      echo "error: refusing to pack FFmpeg without filter ${need}" >&2
      exit 1
      ;;
  esac
done

MODELS="${ROOT}/funasr-mnn/models"
for f in model.mnn tokens.json am.mvn; do
  if [ ! -s "${MODELS}/${f}" ]; then
    echo "error: complete package requires ASR file ${MODELS}/${f}" >&2
    exit 1
  fi
done

copy_common() {
  local out="$1"
  mkdir -p "${out}/bin" "${out}/asr/models" "${out}/workspace"
  cp "${FFMPEG_BIN_DIR}/ffmpeg" "${out}/bin/ffmpeg"
  cp "${FFMPEG_BIN_DIR}/ffprobe" "${out}/bin/ffprobe"
  cp "${ASR_BIN}" "${out}/bin/funasr-mnn"
  chmod +x "${out}/bin/"*
  cp "${ROOT}/SKILL.md" "${out}/SKILL.md"
  cp "${MODELS}/model.mnn" "${MODELS}/tokens.json" "${MODELS}/am.mvn" "${out}/asr/models/"
  if [ -f "${MODELS}/config.yaml" ]; then
    cp "${MODELS}/config.yaml" "${out}/asr/models/"
  fi
  python3 - << PY
import json
from pathlib import Path
cfg = {
    "llm_base_url": "",
    "llm_model": "",
    "llm_api_key": "",
    "asr_bin": "bin/funasr-mnn",
    "audio_device": "",
    "asr_model_dir": "asr/models",
    "ffmpeg_bin": "bin/ffmpeg",
    "ffprobe_bin": "bin/ffprobe",
}
path = Path("${out}") / "workspace" / "config.json"
path.write_text(json.dumps(cfg, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
PY
}

pack_rust() {
  if [ ! -x "${CLIENT}" ]; then
    echo "error: missing client binary: ${CLIENT}" >&2
    exit 1
  fi
  local out="${ROOT}/dist/ffmpeg-llm-rust-${PLATFORM}-full"
  rm -rf "${out}"
  copy_common "${out}"
  cp "${CLIENT}" "${out}/bin/ffmpeg-client"
  chmod +x "${out}/bin/ffmpeg-client"
  cp "${ROOT}/packaging/unix/README-rust.md" "${out}/README.md"
  cat > "${out}/ffmpeg-client.sh" << 'EOF'
#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "${ROOT}"
export PATH="${ROOT}/bin:${PATH}"
export FFMPEG_BIN="${ROOT}/bin/ffmpeg"
export FFPROBE_BIN="${ROOT}/bin/ffprobe"
exec "${ROOT}/bin/ffmpeg-client" "$@" --workspace "${ROOT}/workspace"
EOF
  chmod +x "${out}/ffmpeg-client.sh" "${out}/bin/"*
  local archive="${ROOT}/dist/ffmpeg-llm-rust-${PLATFORM}-full.tar.gz"
  tar -czf "${archive}" -C "${ROOT}/dist" "$(basename "${out}")"
  echo "packed ${out}"
  echo "archive ${archive}"
}

pack_py() {
  local out="${ROOT}/dist/ffmpeg-llm-py-${PLATFORM}-full"
  rm -rf "${out}"
  copy_common "${out}"
  mkdir -p "${out}/python"
  cp -R "${ROOT}/ffmpeg-client-py/ffmpeg_client" "${out}/python/ffmpeg_client"
  find "${out}/python/ffmpeg_client" -name '__pycache__' -type d -prune -exec rm -rf {} +
  find "${out}/python/ffmpeg_client" -name 'desktop_host' -type f -delete
  cp "${ROOT}/packaging/unix/README-py.md" "${out}/README.md"
  cat > "${out}/start-session.sh" << 'EOF'
#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "${ROOT}"
export PATH="${ROOT}/bin:${PATH}"
export FFMPEG_BIN="${ROOT}/bin/ffmpeg"
export FFPROBE_BIN="${ROOT}/bin/ffprobe"
mkdir -p "${ROOT}/workspace"
if command -v python3 >/dev/null 2>&1; then
  PY=python3
elif command -v python >/dev/null 2>&1; then
  PY=python
else
  echo "需要本机已安装 Python 3。" >&2
  exit 1
fi
export PYTHONPATH="${ROOT}/python"
exec "${PY}" -m ffmpeg_client.session_app --workspace "${ROOT}/workspace" --desktop
EOF
  cat > "${out}/ffmpeg-client.sh" << 'EOF'
#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "${ROOT}"
export PATH="${ROOT}/bin:${PATH}"
export FFMPEG_BIN="${ROOT}/bin/ffmpeg"
export FFPROBE_BIN="${ROOT}/bin/ffprobe"
if command -v python3 >/dev/null 2>&1; then
  PY=python3
elif command -v python >/dev/null 2>&1; then
  PY=python
else
  echo "需要本机已安装 Python 3。" >&2
  exit 1
fi
export PYTHONPATH="${ROOT}/python"
exec "${PY}" -m ffmpeg_client.cli "$@" --workspace "${ROOT}/workspace"
EOF
  chmod +x "${out}/start-session.sh" "${out}/ffmpeg-client.sh" "${out}/bin/"*
  local archive="${ROOT}/dist/ffmpeg-llm-py-${PLATFORM}-full.tar.gz"
  tar -czf "${archive}" -C "${ROOT}/dist" "$(basename "${out}")"
  echo "packed ${out}"
  echo "archive ${archive}"
}

mkdir -p "${ROOT}/dist"
case "${FLAVOR}" in
  rust) pack_rust ;;
  py) pack_py ;;
  both) pack_rust; pack_py ;;
  *) echo "error: --flavor must be rust, py, or both" >&2; exit 2 ;;
esac

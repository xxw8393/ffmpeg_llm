#!/usr/bin/env bash
# Download the GitHub backup of the converted Paraformer-small MNN bundle.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${1:-${ROOT}/funasr-mnn/models}"
REPO="${GITHUB_REPOSITORY:-xxw8393/ffmpeg_llm}"
TAG="${ASR_BACKUP_TAG:-asr-paraformer-small}"
ASSET="funasr-paraformer-small-mnn.zip"
TMP="$(mktemp -d)"
trap 'rm -rf "${TMP}"' EXIT

mkdir -p "${OUT_DIR}"
if [ -s "${OUT_DIR}/model.mnn" ] && [ -s "${OUT_DIR}/tokens.json" ] && [ -s "${OUT_DIR}/am.mvn" ]; then
  echo "ASR models already present in ${OUT_DIR}"
  exit 0
fi

AUTH_HEADER=()
if [ -n "${GITHUB_TOKEN:-}" ]; then
  AUTH_HEADER=(-H "Authorization: Bearer ${GITHUB_TOKEN}")
fi

API="https://api.github.com/repos/${REPO}/releases/tags/${TAG}"
if ! curl -fsSL "${AUTH_HEADER[@]}" -H "Accept: application/vnd.github+json" -H "User-Agent: ffmpeg-llm" "${API}" > "${TMP}/release.json"; then
  echo "ASR backup release ${TAG} is not available yet"
  exit 2
fi

PY=python3
if ! command -v python3 >/dev/null 2>&1; then
  PY=python
fi
ASSET_URL="$("${PY}" - << PY
import json
from pathlib import Path
data = json.loads(Path("${TMP}/release.json").read_text())
for asset in data.get("assets") or []:
    if asset.get("name") == "${ASSET}":
        print(asset.get("url") or "")
        break
PY
)"
if [ -z "${ASSET_URL}" ]; then
  echo "ASR backup release ${TAG} has no ${ASSET}"
  exit 2
fi

curl -fL "${AUTH_HEADER[@]}" -H "Accept: application/octet-stream" -H "User-Agent: ffmpeg-llm" \
  -o "${TMP}/${ASSET}" "${ASSET_URL}"
"${PY}" - << PY
import zipfile
from pathlib import Path
out = Path("${OUT_DIR}")
out.mkdir(parents=True, exist_ok=True)
with zipfile.ZipFile("${TMP}/${ASSET}") as zf:
    zf.extractall(out)
print("extracted ASR backup into", out)
PY

for f in model.mnn tokens.json am.mvn; do
  if [ ! -s "${OUT_DIR}/${f}" ]; then
    echo "error: backup zip missing ${f}" >&2
    exit 1
  fi
done

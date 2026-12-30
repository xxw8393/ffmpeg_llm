#!/usr/bin/env bash
# Normalize a converted FunASR/MNN bundle into models/{model.mnn,tokens.json,am.mvn}.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ONNX_DIR="${1:-${ROOT}/onnx}"
OUT_DIR="${2:-${ROOT}/models}"
mkdir -p "${OUT_DIR}"

pick_file() {
  local name="$1"
  shift
  local cand
  for cand in "$@"; do
    if [ -f "${cand}" ]; then
      printf '%s\n' "${cand}"
      return 0
    fi
  done
  return 1
}

MNN_SRC=""
if [ -f "${OUT_DIR}/model.mnn" ]; then
  MNN_SRC="${OUT_DIR}/model.mnn"
elif [ -f "${OUT_DIR}/model.mnn.mnn" ]; then
  MNN_SRC="${OUT_DIR}/model.mnn.mnn"
else
  MNN_SRC="$(find "${OUT_DIR}" -maxdepth 1 -name '*.mnn' | head -n 1 || true)"
fi
if [ -z "${MNN_SRC}" ]; then
  echo "error: no converted .mnn found in ${OUT_DIR}" >&2
  exit 1
fi
if [ "${MNN_SRC}" != "${OUT_DIR}/model.mnn" ]; then
  cp "${MNN_SRC}" "${OUT_DIR}/model.mnn"
fi

TOKENS_SRC="$(pick_file tokens.json \
  "${OUT_DIR}/tokens.json" \
  "${ONNX_DIR}/tokens.json" \
  "${ROOT}/models/tokens.json" || true)"
AM_SRC="$(pick_file am.mvn \
  "${OUT_DIR}/am.mvn" \
  "${ONNX_DIR}/am.mvn" \
  "${ROOT}/models/am.mvn" || true)"

if [ -z "${TOKENS_SRC}" ] || [ -z "${AM_SRC}" ]; then
  CACHE_HIT="$(find "${HOME}/.cache/modelscope" -type f \( -name tokens.json -o -name am.mvn \) 2>/dev/null | head -n 20 || true)"
  if [ -z "${TOKENS_SRC}" ]; then
    TOKENS_SRC="$(printf '%s\n' "${CACHE_HIT}" | grep '/tokens.json$' | head -n 1 || true)"
  fi
  if [ -z "${AM_SRC}" ]; then
    AM_SRC="$(printf '%s\n' "${CACHE_HIT}" | grep '/am.mvn$' | head -n 1 || true)"
  fi
fi

if [ -z "${TOKENS_SRC}" ] || [ ! -f "${TOKENS_SRC}" ]; then
  echo "error: tokens.json not found after conversion" >&2
  exit 1
fi
if [ -z "${AM_SRC}" ] || [ ! -f "${AM_SRC}" ]; then
  echo "error: am.mvn not found after conversion" >&2
  exit 1
fi

[ "${TOKENS_SRC}" = "${OUT_DIR}/tokens.json" ] || cp "${TOKENS_SRC}" "${OUT_DIR}/tokens.json"
[ "${AM_SRC}" = "${OUT_DIR}/am.mvn" ] || cp "${AM_SRC}" "${OUT_DIR}/am.mvn"

for f in model.mnn tokens.json am.mvn; do
  if [ ! -s "${OUT_DIR}/${f}" ]; then
    echo "error: incomplete ASR bundle, missing ${OUT_DIR}/${f}" >&2
    exit 1
  fi
done

ls -lh "${OUT_DIR}/model.mnn" "${OUT_DIR}/tokens.json" "${OUT_DIR}/am.mvn"

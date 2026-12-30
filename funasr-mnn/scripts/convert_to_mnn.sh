#!/usr/bin/env bash
set -euo pipefail

# 将 ./onnx 目录下的所有 .onnx 模型转换为 MNN 格式（可选 FP16 / 权重量化）。
# 用法：
#   bash scripts/convert_to_mnn.sh ./onnx ./models
#   bash scripts/convert_to_mnn.sh ./onnx ./models --fp16
#   bash scripts/convert_to_mnn.sh ./onnx ./models --weight-quant-bits 8

ONNX_DIR="${1:-./onnx}"
OUT_DIR="${2:-./models}"
shift 2 || true
EXTRA_ARGS=("$@")

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if command -v python3 >/dev/null 2>&1; then
  python3 "${SCRIPT_DIR}/clear_mnn_execstack.py" || true
elif command -v python >/dev/null 2>&1; then
  python "${SCRIPT_DIR}/clear_mnn_execstack.py" || true
fi

CONVERT_BIN=""
if command -v MNNConvert >/dev/null 2>&1; then
  CONVERT_BIN="MNNConvert"
elif command -v mnnconvert >/dev/null 2>&1; then
  CONVERT_BIN="mnnconvert"
else
  echo "error: MNNConvert / mnnconvert not found in PATH." >&2
  echo "  Install via: pip install MNN  (or build MNN with -DMNN_BUILD_CONVERTER=ON)" >&2
  exit 1
fi

if [ ! -d "${ONNX_DIR}" ]; then
  echo "error: ONNX directory not found: ${ONNX_DIR}" >&2
  exit 1
fi

mkdir -p "${OUT_DIR}"

shopt -s nullglob
FILES=("${ONNX_DIR}"/*.onnx)
if [ ${#FILES[@]} -eq 0 ]; then
  echo "error: no .onnx files found in ${ONNX_DIR}" >&2
  exit 1
fi

for f in "${FILES[@]}"; do
  base="$(basename "${f}" .onnx)"
  dest="${OUT_DIR}/${base}.mnn"
  echo "Converting ${f} -> ${dest} ..."
  "${CONVERT_BIN}" -f ONNX --modelFile "${f}" --MNNModel "${dest}" --bizCode funasr "${EXTRA_ARGS[@]}"
done

echo "Done. MNN models saved to ${OUT_DIR}"

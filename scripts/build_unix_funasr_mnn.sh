#!/usr/bin/env bash
# Build a Unix funasr-mnn binary with a static MNN 3.6.2 runtime.
# Output: dist/unix-runtime/funasr-mnn
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="${1:-${TMPDIR:-/tmp}/ffmpeg-llm-mnn-unix}"
RUNTIME="${ROOT}/dist/unix-runtime"
mkdir -p "${WORK}" "${RUNTIME}"

SRC_TAR="${WORK}/MNN-3.6.2.tar.gz"
SRC_DIR="${WORK}/MNN-3.6.2"
if [ ! -f "${SRC_DIR}/CMakeLists.txt" ]; then
  echo "Downloading MNN 3.6.2 source"
  curl -fL --retry 3 --retry-delay 4 -o "${SRC_TAR}" \
    "https://github.com/alibaba/MNN/archive/refs/tags/3.6.2.tar.gz"
  tar -xzf "${SRC_TAR}" -C "${WORK}"
fi
if [ ! -f "${SRC_DIR}/include/MNN/Interpreter.hpp" ]; then
  echo "error: MNN source extract failed: ${SRC_DIR}" >&2
  exit 1
fi

MNN_BUILD="${WORK}/mnn-build"
CMAKE_GEN=()
if command -v ninja >/dev/null 2>&1; then
  CMAKE_GEN=(-G Ninja)
fi
cmake -S "${SRC_DIR}" -B "${MNN_BUILD}" "${CMAKE_GEN[@]}" \
  -DCMAKE_BUILD_TYPE=Release \
  -DMNN_BUILD_SHARED_LIBS=OFF \
  -DMNN_BUILD_CONVERTER=OFF \
  -DMNN_BUILD_TOOLS=OFF \
  -DMNN_BUILD_DEMO=OFF \
  -DMNN_BUILD_TEST=OFF \
  -DMNN_OPENCL=OFF \
  -DMNN_VULKAN=OFF \
  -DMNN_AVX512=OFF
cmake --build "${MNN_BUILD}" -j

MNN_LIB="$(find "${MNN_BUILD}" -type f \( -name 'libMNN.a' -o -name 'MNN.lib' \) | head -n 1)"
if [ -z "${MNN_LIB}" ]; then
  echo "error: libMNN.a not found after build" >&2
  exit 1
fi

SDK="${WORK}/mnn-sdk"
rm -rf "${SDK}"
mkdir -p "${SDK}/include" "${SDK}/lib"
cp -R "${SRC_DIR}/include/MNN" "${SDK}/include/"
cp "${MNN_LIB}" "${SDK}/lib/libMNN.a"

ASR_BUILD="${WORK}/funasr-build"
cmake -S "${ROOT}/funasr-mnn" -B "${ASR_BUILD}" "${CMAKE_GEN[@]}" \
  -DCMAKE_BUILD_TYPE=Release -DMNN_ROOT="${SDK}"
cmake --build "${ASR_BUILD}" -j

ASR_BIN="$(find "${ASR_BUILD}" -type f -name funasr-mnn | head -n 1)"
if [ -z "${ASR_BIN}" ]; then
  echo "error: funasr-mnn not produced" >&2
  exit 1
fi
cp "${ASR_BIN}" "${RUNTIME}/funasr-mnn"
chmod +x "${RUNTIME}/funasr-mnn"
echo "built ${RUNTIME}/funasr-mnn"

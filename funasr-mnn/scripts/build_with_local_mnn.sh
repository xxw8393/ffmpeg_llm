#!/usr/bin/env bash
set -euo pipefail

# 用 photo_restore 已有的 MNN 头文件和运行库编译 funasr-mnn。
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PHOTO_RESTORE_ROOT="${PHOTO_RESTORE_ROOT:-$(cd "${ROOT}/../.." && pwd)/photo_restore}"
SDK="${MNN_ROOT:-${ROOT}/.mnn-sdk}"

PREBUILT=""
for cand in \
  "${PHOTO_RESTORE_ROOT}/native/target/release/build/mnn-rs-sys"/*/out/mnn-prebuilt \
  "${PHOTO_RESTORE_ROOT}/native/target/debug/build/mnn-rs-sys"/*/out/mnn-prebuilt
do
  if [ -f "${cand}/include/MNN/Interpreter.hpp" ] && [ -f "${cand}/lib/libMNN.a" ]; then
    PREBUILT="${cand}"
    break
  fi
done

if [ -z "${PREBUILT}" ]; then
  echo "error: photo_restore MNN prebuilt not found under ${PHOTO_RESTORE_ROOT}" >&2
  exit 1
fi

mkdir -p "${SDK}/include" "${SDK}/lib"
rm -rf "${SDK}/include/MNN"
cp -R "${PREBUILT}/include/MNN" "${SDK}/include/"
cp "${PREBUILT}/lib/libMNN.a" "${SDK}/lib/libMNN.a"

echo "MNN_ROOT=${SDK}"
echo "headers from ${PREBUILT}"

CMAKE_ARGS=(-S "${ROOT}" -B "${ROOT}/build" -DMNN_ROOT="${SDK}")
if [ -x /usr/bin/clang++ ]; then
  CMAKE_ARGS+=(-DCMAKE_CXX_COMPILER=/usr/bin/clang++)
fi

cmake "${CMAKE_ARGS[@]}"
cmake --build "${ROOT}/build" -j
echo "built ${ROOT}/build/funasr-mnn"

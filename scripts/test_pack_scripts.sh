#!/usr/bin/env bash
# Regression: long FFmpeg filter/encoder listings must not be misread as missing features.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "${TMP}"' EXIT

# Fake ffmpeg whose listings are far larger than a pipe buffer, with the
# required names near the top so an early-exiting `grep -q` breaks the pipe.
make_fake() {
  local dir="$1" filters="$2"
  mkdir -p "${dir}"
  cat > "${dir}/ffmpeg" << EOF
#!/usr/bin/env bash
case "\$*" in
  *buildconf*) echo "--enable-libdav1d" ;;
  *filters*) echo "${filters}"; yes " .. filler V->V filler filter" | head -n 20000 ;;
  *encoders*) echo " V....D libx264"; yes " V....D filler" | head -n 20000 ;;
esac
EOF
  printf '#!/usr/bin/env bash\nexit 0\n' > "${dir}/ffprobe"
  chmod +x "${dir}/ffmpeg" "${dir}/ffprobe"
}

make_fake "${TMP}/full/bin" "subtitles drawtext delogo"
make_fake "${TMP}/lite/bin" "scale"

# Keep the test offline.
mkdir -p "${TMP}/stub"
printf '#!/bin/sh\necho "unexpected network access" >&2\nexit 22\n' > "${TMP}/stub/curl"
chmod +x "${TMP}/stub/curl"
export PATH="${TMP}/stub:${PATH}"

out="$(bash "${ROOT}/scripts/fetch_unix_ffmpeg_full.sh" "${TMP}/full" 2>"${TMP}/err")" || {
  cat "${TMP}/err" >&2; echo "FAIL: fetch rejected a full FFmpeg" >&2; exit 1; }
if [ "${out}" != "${TMP}/full/bin" ]; then
  echo "FAIL: fetch stdout must be only the bin dir, got: ${out}" >&2; exit 1
fi

# Run the packer in a sandbox repo so the real dist/ is untouched.
SB="${TMP}/repo"
mkdir -p "${SB}/scripts" "${SB}/funasr-mnn/models" "${SB}/ffmpeg-client-py/ffmpeg_client"
cp "${ROOT}/scripts/pack_unix_full.sh" "${SB}/scripts/"
cp -R "${ROOT}/packaging" "${SB}/packaging"
cp "${ROOT}/SKILL.md" "${SB}/"
for f in model.mnn tokens.json am.mvn; do echo x > "${SB}/funasr-mnn/models/${f}"; done
echo x > "${SB}/ffmpeg-client-py/ffmpeg_client/__init__.py"

pack() {
  bash "${SB}/scripts/pack_unix_full.sh" --client "$1/ffmpeg" --asr-bin "$1/ffmpeg" \
    --ffmpeg-bin-dir "$1" --flavor both
}
pack "${TMP}/full/bin" >/dev/null || { echo "FAIL: pack rejected a full FFmpeg" >&2; exit 1; }
ls "${SB}"/dist/ffmpeg-llm-rust-*-full.tar.gz "${SB}"/dist/ffmpeg-llm-py-*-full.tar.gz >/dev/null
if pack "${TMP}/lite/bin" >/dev/null 2>&1; then
  echo "FAIL: pack accepted FFmpeg without subtitles" >&2; exit 1
fi
echo "pack script checks passed"

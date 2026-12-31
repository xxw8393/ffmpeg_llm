#!/usr/bin/env bash
# Assemble Windows x86_64 packages from the Mac cross-build.
# --flavor rust|py|both (default both). Does not download FFmpeg / MNN / Ollama.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
EXE="${ROOT}/ffmpeg-client-rs/target/x86_64-pc-windows-gnu/release/ffmpeg-client.exe"
MODELS="${ROOT}/funasr-mnn/models"
FLAVOR="both"

while [ $# -gt 0 ]; do
  case "$1" in
    --flavor) FLAVOR="$2"; shift 2 ;;
    *) echo "unknown arg: $1" >&2; exit 2 ;;
  esac
done

if [ ! -f "${EXE}" ]; then
  echo "error: missing ${EXE}" >&2
  exit 1
fi
for f in model.mnn tokens.json am.mvn; do
  if [ ! -f "${MODELS}/${f}" ]; then
    echo "error: missing ASR file ${MODELS}/${f}" >&2
    exit 1
  fi
done

copy_common() {
  local out="$1"
  rm -rf "${out}"
  mkdir -p "${out}/bin" "${out}/asr/models" "${out}/workspace"
  cp "${MODELS}/model.mnn" "${MODELS}/tokens.json" "${MODELS}/am.mvn" "${out}/asr/models/"
  if [ -f "${MODELS}/config.yaml" ]; then
    cp "${MODELS}/config.yaml" "${out}/asr/models/"
  fi
  cp "${ROOT}/SKILL.md" "${out}/SKILL.md"
  for name in ffmpeg.exe ffprobe.exe funasr-mnn.exe MNN.dll; do
    if [ -f "${ROOT}/dist/windows-runtime/${name}" ]; then
      cp "${ROOT}/dist/windows-runtime/${name}" "${out}/bin/${name}"
    fi
  done
  python3 - << PY
from pathlib import Path
import json
out = Path("${out}")
bin_dir = out / "bin"
cfg = {
    "llm_base_url": "http://127.0.0.1:11434/v1",
    "llm_model": "qwen2.5:7b",
    "llm_api_key": "",
    "asr_bin": "bin\\\\funasr-mnn.exe" if (bin_dir / "funasr-mnn.exe").is_file() else "funasr-mnn",
    "audio_device": "",
    "asr_model_dir": "asr\\\\models",
    "ffmpeg_bin": "ffmpeg.exe" if (bin_dir / "ffmpeg.exe").is_file() else "",
    "ffprobe_bin": "ffprobe.exe" if (bin_dir / "ffprobe.exe").is_file() else "",
}
(out / "workspace" / "config.json").write_text(json.dumps(cfg, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
PY
}

pack_rust() {
  local out="${ROOT}/dist/ffmpeg-llm-rust-windows-x86_64-full"
  copy_common "${out}"
  cp "${EXE}" "${out}/bin/ffmpeg-client.exe"
  cp "${ROOT}/packaging/windows/README-rust.md" "${out}/README.md"
  cat > "${out}/ffmpeg-client.bat" << 'EOF'
@echo off
setlocal
cd /d "%~dp0"
set "PATH=%~dp0bin;%PATH%"
set "FFMPEG_LLM_BASE_URL=http://127.0.0.1:11434/v1"
set "FFMPEG_LLM_MODEL=qwen2.5:7b"
set "FFMPEG_BIN=%~dp0bin\ffmpeg.exe"
set "FFPROBE_BIN=%~dp0bin\ffprobe.exe"
"%~dp0bin\ffmpeg-client.exe" %* --base-url http://127.0.0.1:11434/v1 --model qwen2.5:7b --workspace "%~dp0workspace"
EOF
  (
    cd "${ROOT}/dist"
    rm -f ffmpeg-llm-rust-windows-x86_64-full.zip
    zip -qry ffmpeg-llm-rust-windows-x86_64-full.zip ffmpeg-llm-rust-windows-x86_64-full
  )
  echo "packed ${out}"
  echo "zip    ${ROOT}/dist/ffmpeg-llm-rust-windows-x86_64-full.zip"
}

pack_py() {
  local out="${ROOT}/dist/ffmpeg-llm-py-windows-x86_64-full"
  copy_common "${out}"
  mkdir -p "${out}/python"
  cp -R "${ROOT}/ffmpeg-client-py/ffmpeg_client" "${out}/python/ffmpeg_client"
  find "${out}/python/ffmpeg_client" -name '__pycache__' -type d -prune -exec rm -rf {} +
  find "${out}/python/ffmpeg_client" -name 'desktop_host' -type f -delete
  cp "${ROOT}/packaging/windows/README-py.md" "${out}/README.md"
  cat > "${out}/start-session.bat" << 'EOF'
@echo off
setlocal
cd /d "%~dp0"
set "PATH=%~dp0bin;%PATH%"
set "FFMPEG_LLM_BASE_URL=http://127.0.0.1:11434/v1"
set "FFMPEG_LLM_MODEL=qwen2.5:7b"
if exist "%~dp0bin\ffmpeg.exe" set "FFMPEG_BIN=%~dp0bin\ffmpeg.exe"
if exist "%~dp0bin\ffprobe.exe" set "FFPROBE_BIN=%~dp0bin\ffprobe.exe"
if not exist "%~dp0workspace" mkdir "%~dp0workspace"
set "PYEXE="
where python >nul 2>nul && set "PYEXE=python"
if not defined PYEXE where py >nul 2>nul && set "PYEXE=py -3"
if not defined PYEXE (
  echo 需要本机已安装 Python 3，并加入 PATH。
  pause
  exit /b 1
)
where ollama >nul 2>nul
if errorlevel 1 if exist "%LOCALAPPDATA%\Programs\Ollama\ollama.exe" set "PATH=%LOCALAPPDATA%\Programs\Ollama;%PATH%"
where ollama >nul 2>nul
if errorlevel 1 (
  echo 未找到 ollama。请先安装并启动 Ollama，然后执行: ollama pull qwen2.5:7b
  pause
  exit /b 1
)
set "PYTHONPATH=%~dp0python"
%PYEXE% -m ffmpeg_client.session_app --workspace "%~dp0workspace" --desktop
EOF
  cat > "${out}/ffmpeg-client.bat" << 'EOF'
@echo off
setlocal
cd /d "%~dp0"
set "PATH=%~dp0bin;%PATH%"
set "FFMPEG_LLM_BASE_URL=http://127.0.0.1:11434/v1"
set "FFMPEG_LLM_MODEL=qwen2.5:7b"
set "FFMPEG_BIN=%~dp0bin\ffmpeg.exe"
set "FFPROBE_BIN=%~dp0bin\ffprobe.exe"
set "PYEXE="
where python >nul 2>nul && set "PYEXE=python"
if not defined PYEXE where py >nul 2>nul && set "PYEXE=py -3"
if not defined PYEXE (
  echo 需要本机已安装 Python 3，并加入 PATH。
  exit /b 1
)
set "PYTHONPATH=%~dp0python"
%PYEXE% -m ffmpeg_client.cli %* --base-url http://127.0.0.1:11434/v1 --model qwen2.5:7b --workspace "%~dp0workspace"
EOF
  (
    cd "${ROOT}/dist"
    rm -f ffmpeg-llm-py-windows-x86_64-full.zip
    zip -qry ffmpeg-llm-py-windows-x86_64-full.zip ffmpeg-llm-py-windows-x86_64-full
  )
  echo "packed ${out}"
  echo "zip    ${ROOT}/dist/ffmpeg-llm-py-windows-x86_64-full.zip"
}

mkdir -p "${ROOT}/dist"
case "${FLAVOR}" in
  rust) pack_rust ;;
  py) pack_py ;;
  both) pack_rust; pack_py ;;
  *) echo "error: --flavor must be rust, py, or both" >&2; exit 2 ;;
esac

#!/usr/bin/env bash
# Assemble a Windows x86_64 package from the Mac cross-build.
# Does not download FFmpeg / MNN / Ollama. Drop those binaries into dist later.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${ROOT}/dist/ffmpeg-llm-windows-x86_64-full"
EXE="${ROOT}/ffmpeg-client-rs/target/x86_64-pc-windows-gnu/release/ffmpeg-client.exe"
MODELS="${ROOT}/funasr-mnn/models"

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

rm -rf "${OUT}"
mkdir -p "${OUT}/bin" "${OUT}/asr/models" "${OUT}/python" "${OUT}/workspace"

cp "${EXE}" "${OUT}/bin/ffmpeg-client.exe"
cp -R "${ROOT}/ffmpeg-client-py/ffmpeg_client" "${OUT}/python/ffmpeg_client"
find "${OUT}/python/ffmpeg_client" -name '__pycache__' -type d -prune -exec rm -rf {} +
find "${OUT}/python/ffmpeg_client" -name 'desktop_host' -type f -delete
cp "${ROOT}/SKILL.md" "${OUT}/SKILL.md"
cp "${ROOT}/packaging/windows/README.md" "${OUT}/README.md"
cp "${MODELS}/model.mnn" "${MODELS}/tokens.json" "${MODELS}/am.mvn" "${OUT}/asr/models/"
if [ -f "${ROOT}/funasr-mnn/models/config.yaml" ]; then
  cp "${ROOT}/funasr-mnn/models/config.yaml" "${OUT}/asr/models/"
fi

# Optional local Windows binaries if the user already has them.
for name in ffmpeg.exe ffprobe.exe; do
  if [ -f "${ROOT}/dist/windows-runtime/${name}" ]; then
    cp "${ROOT}/dist/windows-runtime/${name}" "${OUT}/bin/${name}"
  fi
done
if [ -f "${ROOT}/dist/windows-runtime/funasr-mnn.exe" ]; then
  cp "${ROOT}/dist/windows-runtime/funasr-mnn.exe" "${OUT}/bin/funasr-mnn.exe"
fi
if [ -f "${ROOT}/dist/windows-runtime/MNN.dll" ]; then
  cp "${ROOT}/dist/windows-runtime/MNN.dll" "${OUT}/bin/MNN.dll"
fi

cat > "${OUT}/workspace/config.json" << 'EOF'
{
  "llm_base_url": "http://127.0.0.1:11434/v1",
  "llm_model": "qwen2.5:7b",
  "llm_api_key": "",
  "asr_bin": "",
  "asr_model_dir": "",
  "ffmpeg_bin": "",
  "ffprobe_bin": ""
}
EOF

python3 - << PY
from pathlib import Path
import json
out = Path("${OUT}")
cfg_path = out / "workspace" / "config.json"
cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
bin_dir = out / "bin"
cfg["ffmpeg_bin"] = "ffmpeg.exe" if (bin_dir / "ffmpeg.exe").is_file() else ""
cfg["ffprobe_bin"] = "ffprobe.exe" if (bin_dir / "ffprobe.exe").is_file() else ""
cfg["asr_bin"] = "funasr-mnn.exe" if (bin_dir / "funasr-mnn.exe").is_file() else "funasr-mnn"
cfg["asr_model_dir"] = "asr\\\\models"
cfg_path.write_text(json.dumps(cfg, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
print("wrote", cfg_path)
PY

cat > "${OUT}/start-session.bat" << 'EOF'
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

cat > "${OUT}/ffmpeg-client.bat" << 'EOF'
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

cat > "${OUT}/使用说明.txt" << 'EOF'
ffmpeg-llm Windows 完整版（Ollama）

1. 安装并启动 Ollama：https://ollama.com
2. 拉取模型：
   ollama pull qwen2.5:7b
3. 确认本目录 bin\ 下有：
   ffmpeg-client.exe
   ffmpeg.exe
   ffprobe.exe
   funasr-mnn.exe   （语音口令需要）
   MNN.dll          （若 funasr-mnn.exe 动态链接）
4. 双击 start-session.bat 打开指令会话窗口。
   命令行：ffmpeg-client.bat "画面旋转 90 度" --media in.mp4

Windows 默认走本机 Ollama：http://127.0.0.1:11434/v1 ，模型 qwen2.5:7b。
详细用法和能力范围见同目录 README.md。
EOF

(
  cd "${ROOT}/dist"
  rm -f ffmpeg-llm-windows-x86_64-full.zip
  zip -qry ffmpeg-llm-windows-x86_64-full.zip ffmpeg-llm-windows-x86_64-full
)

echo "packed ${OUT}"
echo "zip    ${ROOT}/dist/ffmpeg-llm-windows-x86_64-full.zip"
ls -lh "${OUT}/bin/ffmpeg-client.exe" "${OUT}/asr/models/model.mnn" "${ROOT}/dist/ffmpeg-llm-windows-x86_64-full.zip"
if [ ! -f "${OUT}/bin/ffmpeg.exe" ]; then
  echo "note: ffmpeg.exe / ffprobe.exe not bundled yet"
fi
if [ ! -f "${OUT}/bin/funasr-mnn.exe" ]; then
  echo "note: funasr-mnn.exe not bundled yet"
fi

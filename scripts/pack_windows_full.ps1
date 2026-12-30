# Assemble the Windows complete package: client + full FFmpeg + session UI + Ollama defaults.
param(
    [string]$RepoRoot = "",
    [string]$ClientExe = "",
    [string]$FFmpegBinDir = "",
    [string]$OutDir = ""
)
$ErrorActionPreference = "Stop"

if (-not $RepoRoot) {
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
}
if (-not $ClientExe) {
    $ClientExe = Join-Path $RepoRoot "ffmpeg-client-rs\target\release\ffmpeg-client.exe"
}
if (-not $OutDir) {
    $OutDir = Join-Path $RepoRoot "dist\ffmpeg-llm-windows-x86_64-full"
}
if (-not (Test-Path $ClientExe)) {
    throw "missing client exe: $ClientExe"
}
if (-not $FFmpegBinDir) {
    throw "FFmpegBinDir is required"
}
foreach ($name in @("ffmpeg.exe", "ffprobe.exe")) {
    $path = Join-Path $FFmpegBinDir $name
    if (-not (Test-Path $path)) { throw "missing $path" }
}

$conf = & (Join-Path $FFmpegBinDir "ffmpeg.exe") -hide_banner -buildconf 2>&1 | Out-String
if ($conf -notmatch "libdav1d") {
    throw "Refusing to pack a non-full FFmpeg build"
}

if (Test-Path $OutDir) { Remove-Item -Recurse -Force $OutDir }
New-Item -ItemType Directory -Force -Path (Join-Path $OutDir "bin") | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $OutDir "asr\models") | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $OutDir "python") | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $OutDir "workspace") | Out-Null

Copy-Item $ClientExe (Join-Path $OutDir "bin\ffmpeg-client.exe") -Force
Copy-Item (Join-Path $FFmpegBinDir "ffmpeg.exe") (Join-Path $OutDir "bin\ffmpeg.exe") -Force
Copy-Item (Join-Path $FFmpegBinDir "ffprobe.exe") (Join-Path $OutDir "bin\ffprobe.exe") -Force

$runtime = Join-Path $RepoRoot "dist\windows-runtime"
foreach ($name in @("funasr-mnn.exe", "MNN.dll")) {
    $src = Join-Path $runtime $name
    if (Test-Path $src) {
        Copy-Item $src (Join-Path $OutDir "bin\$name") -Force
    }
}

$pySrc = Join-Path $RepoRoot "ffmpeg-client-py\ffmpeg_client"
$pyDst = Join-Path $OutDir "python\ffmpeg_client"
Copy-Item $pySrc $pyDst -Recurse -Force
Get-ChildItem $pyDst -Recurse -Directory -Filter "__pycache__" | Remove-Item -Recurse -Force
$desktopHost = Join-Path $pyDst "desktop_host"
if (Test-Path $desktopHost) { Remove-Item -Force $desktopHost }

Copy-Item (Join-Path $RepoRoot "SKILL.md") (Join-Path $OutDir "SKILL.md") -Force
Copy-Item (Join-Path $RepoRoot "packaging\windows\README.md") (Join-Path $OutDir "README.md") -Force
$models = Join-Path $RepoRoot "funasr-mnn\models"
foreach ($name in @("model.mnn", "tokens.json", "am.mvn", "config.yaml")) {
    $src = Join-Path $models $name
    if (Test-Path $src) {
        Copy-Item $src (Join-Path $OutDir "asr\models\$name") -Force
    }
}

$asrBin = "funasr-mnn"
if (Test-Path (Join-Path $OutDir "bin\funasr-mnn.exe")) { $asrBin = "funasr-mnn.exe" }
$config = [ordered]@{
    llm_base_url  = "http://127.0.0.1:11434/v1"
    llm_model     = "qwen2.5:7b"
    llm_api_key   = ""
    asr_bin       = $asrBin
    asr_model_dir = "asr\\models"
    ffmpeg_bin    = "ffmpeg.exe"
    ffprobe_bin   = "ffprobe.exe"
}
$configPath = Join-Path $OutDir "workspace\config.json"
($config | ConvertTo-Json) + "`n" | Set-Content -Path $configPath -Encoding utf8

@'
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
'@ | Set-Content -Path (Join-Path $OutDir "start-session.bat") -Encoding ascii

@'
@echo off
setlocal
cd /d "%~dp0"
set "PATH=%~dp0bin;%PATH%"
set "FFMPEG_LLM_BASE_URL=http://127.0.0.1:11434/v1"
set "FFMPEG_LLM_MODEL=qwen2.5:7b"
set "FFMPEG_BIN=%~dp0bin\ffmpeg.exe"
set "FFPROBE_BIN=%~dp0bin\ffprobe.exe"
"%~dp0bin\ffmpeg-client.exe" %* --base-url http://127.0.0.1:11434/v1 --model qwen2.5:7b --workspace "%~dp0workspace"
'@ | Set-Content -Path (Join-Path $OutDir "ffmpeg-client.bat") -Encoding ascii

@'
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
本包内的 ffmpeg.exe / ffprobe.exe 是 Gyan full 全功能构建，不是 essentials。
详细用法和能力范围见同目录 README.md。
'@ | Set-Content -Path (Join-Path $OutDir "使用说明.txt") -Encoding utf8

$zipPath = Join-Path $RepoRoot "dist\ffmpeg-llm-windows-x86_64-full.zip"
$distDir = Join-Path $RepoRoot "dist"
New-Item -ItemType Directory -Force -Path $distDir | Out-Null
if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
Compress-Archive -Path $OutDir -DestinationPath $zipPath -Force

# Keep the older artifact name, now also with full FFmpeg.
$legacy = Join-Path $RepoRoot "dist\ffmpeg-client-windows-x86_64-with-ffmpeg.zip"
$legacyDir = Join-Path $env:TEMP "ffmpeg-client-win-bundle"
if (Test-Path $legacyDir) { Remove-Item -Recurse -Force $legacyDir }
New-Item -ItemType Directory -Force -Path $legacyDir | Out-Null
Copy-Item (Join-Path $OutDir "bin\ffmpeg-client.exe") $legacyDir -Force
Copy-Item (Join-Path $OutDir "bin\ffmpeg.exe") $legacyDir -Force
Copy-Item (Join-Path $OutDir "bin\ffprobe.exe") $legacyDir -Force
if (Test-Path $legacy) { Remove-Item -Force $legacy }
Compress-Archive -Path "$legacyDir\*" -DestinationPath $legacy -Force

Write-Host "packed $OutDir"
Write-Host "zip    $zipPath"
Write-Host "legacy $legacy"
if (-not (Test-Path (Join-Path $OutDir "asr\models\model.mnn"))) {
    Write-Host "note: model.mnn not bundled"
}
if (-not (Test-Path (Join-Path $OutDir "bin\funasr-mnn.exe"))) {
    Write-Host "note: funasr-mnn.exe not bundled yet"
}

# Assemble Windows complete packages.
# -Flavor rust : Rust exe, no Python scripts
# -Flavor py   : Python scripts, no Rust exe
# -Flavor both : pack both (default)
param(
    [string]$RepoRoot = "",
    [string]$ClientExe = "",
    [string]$FFmpegBinDir = "",
    [string]$OutDir = "",
    [ValidateSet("rust", "py", "both")]
    [string]$Flavor = "both"
)
$ErrorActionPreference = "Stop"

if (-not $RepoRoot) {
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
}
if (-not $ClientExe) {
    $ClientExe = Join-Path $RepoRoot "ffmpeg-client-rs\target\release\ffmpeg-client.exe"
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

function Copy-Common([string]$Dest) {
    if (Test-Path $Dest) { Remove-Item -Recurse -Force $Dest }
    New-Item -ItemType Directory -Force -Path (Join-Path $Dest "bin") | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $Dest "asr\models") | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $Dest "workspace") | Out-Null
    Copy-Item (Join-Path $FFmpegBinDir "ffmpeg.exe") (Join-Path $Dest "bin\ffmpeg.exe") -Force
    Copy-Item (Join-Path $FFmpegBinDir "ffprobe.exe") (Join-Path $Dest "bin\ffprobe.exe") -Force
    $runtime = Join-Path $RepoRoot "dist\windows-runtime"
    foreach ($name in @("funasr-mnn.exe", "MNN.dll")) {
        $src = Join-Path $runtime $name
        if (Test-Path $src) {
            Copy-Item $src (Join-Path $Dest "bin\$name") -Force
        }
    }
    if (-not (Test-Path (Join-Path $Dest "bin\funasr-mnn.exe"))) {
        throw "complete package requires bin\funasr-mnn.exe"
    }
    Copy-Item (Join-Path $RepoRoot "SKILL.md") (Join-Path $Dest "SKILL.md") -Force
    $models = Join-Path $RepoRoot "funasr-mnn\models"
    foreach ($name in @("model.mnn", "tokens.json", "am.mvn", "config.yaml")) {
        $src = Join-Path $models $name
        if (-not (Test-Path $src) -and $name -ne "config.yaml") {
            throw "complete package requires ASR file: $src"
        }
        if (Test-Path $src) {
            Copy-Item $src (Join-Path $Dest "asr\models\$name") -Force
        }
    }
    $config = [ordered]@{
        llm_base_url  = "http://127.0.0.1:11434/v1"
        llm_model     = "qwen2.5:7b"
        llm_api_key   = ""
        asr_bin       = "bin\\funasr-mnn.exe"
        audio_device  = ""
        asr_model_dir = "asr\\models"
        ffmpeg_bin    = "bin\\ffmpeg.exe"
        ffprobe_bin   = "bin\\ffprobe.exe"
    }
    $configPath = Join-Path $Dest "workspace\config.json"
    ($config | ConvertTo-Json) + "`n" | Set-Content -Path $configPath -Encoding utf8
}

function Write-Zip([string]$SourceDir, [string]$ZipPath) {
    if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
    Compress-Archive -Path $SourceDir -DestinationPath $ZipPath -Force
}

function Pack-Rust {
    if (-not (Test-Path $ClientExe)) {
        throw "missing client exe: $ClientExe"
    }
    $dest = if ($OutDir -and $Flavor -eq "rust") { $OutDir } else { Join-Path $RepoRoot "dist\ffmpeg-llm-rust-windows-x86_64-full" }
    Copy-Common $dest
    Copy-Item $ClientExe (Join-Path $dest "bin\ffmpeg-client.exe") -Force
    Copy-Item (Join-Path $RepoRoot "packaging\windows\README-rust.md") (Join-Path $dest "README.md") -Force
    @'
@echo off
setlocal
cd /d "%~dp0"
set "PATH=%~dp0bin;%PATH%"
set "FFMPEG_LLM_BASE_URL=http://127.0.0.1:11434/v1"
set "FFMPEG_LLM_MODEL=qwen2.5:7b"
set "FFMPEG_BIN=%~dp0bin\ffmpeg.exe"
set "FFPROBE_BIN=%~dp0bin\ffprobe.exe"
where ollama >nul 2>nul
if errorlevel 1 if exist "%LOCALAPPDATA%\Programs\Ollama\ollama.exe" set "PATH=%LOCALAPPDATA%\Programs\Ollama;%PATH%"
"%~dp0bin\ffmpeg-client.exe" %* --base-url http://127.0.0.1:11434/v1 --model qwen2.5:7b --workspace "%~dp0workspace"
'@ | Set-Content -Path (Join-Path $dest "ffmpeg-client.bat") -Encoding ascii
    @'
ffmpeg-llm Windows Rust 完整版（Ollama）

1. 安装并启动 Ollama：https://ollama.com
2. 拉取模型：ollama pull qwen2.5:7b
3. 本包是 Rust 命令行版，不需要 Python。
4. 命令行：ffmpeg-client.bat "画面旋转 90 度" --media in.mp4
   语音口令：ffmpeg-client.bat --voice --media in.mp4

Windows 默认走本机 Ollama：http://127.0.0.1:11434/v1 ，模型 qwen2.5:7b。
会话窗口在 Python 完整包里。详细用法见 README.md。
'@ | Set-Content -Path (Join-Path $dest "使用说明.txt") -Encoding utf8
    $zipPath = Join-Path $RepoRoot "dist\ffmpeg-llm-rust-windows-x86_64-full.zip"
    Write-Zip $dest $zipPath

    $legacy = Join-Path $RepoRoot "dist\ffmpeg-client-windows-x86_64-with-ffmpeg.zip"
    $legacyDir = Join-Path $env:TEMP "ffmpeg-client-win-bundle"
    if (Test-Path $legacyDir) { Remove-Item -Recurse -Force $legacyDir }
    New-Item -ItemType Directory -Force -Path $legacyDir | Out-Null
    Copy-Item (Join-Path $dest "bin\ffmpeg-client.exe") $legacyDir -Force
    Copy-Item (Join-Path $dest "bin\ffmpeg.exe") $legacyDir -Force
    Copy-Item (Join-Path $dest "bin\ffprobe.exe") $legacyDir -Force
    if (Test-Path $legacy) { Remove-Item -Force $legacy }
    Compress-Archive -Path "$legacyDir\*" -DestinationPath $legacy -Force
    Write-Host "packed rust $dest"
    Write-Host "zip    $zipPath"
}

function Pack-Py {
    $dest = if ($OutDir -and $Flavor -eq "py") { $OutDir } else { Join-Path $RepoRoot "dist\ffmpeg-llm-py-windows-x86_64-full" }
    Copy-Common $dest
    New-Item -ItemType Directory -Force -Path (Join-Path $dest "python") | Out-Null
    $pySrc = Join-Path $RepoRoot "ffmpeg-client-py\ffmpeg_client"
    $pyDst = Join-Path $dest "python\ffmpeg_client"
    Copy-Item $pySrc $pyDst -Recurse -Force
    Get-ChildItem $pyDst -Recurse -Directory -Filter "__pycache__" | Remove-Item -Recurse -Force
    $desktopHost = Join-Path $pyDst "desktop_host"
    if (Test-Path $desktopHost) { Remove-Item -Force $desktopHost }
    Copy-Item (Join-Path $RepoRoot "packaging\windows\README-py.md") (Join-Path $dest "README.md") -Force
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
'@ | Set-Content -Path (Join-Path $dest "start-session.bat") -Encoding ascii
    @'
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
'@ | Set-Content -Path (Join-Path $dest "ffmpeg-client.bat") -Encoding ascii
    @'
ffmpeg-llm Windows Python 完整版（Ollama）

这是脚本压缩包：解压后用本机 Python 3 运行。
1. 安装并启动 Ollama：https://ollama.com
2. 拉取模型：ollama pull qwen2.5:7b
3. 安装 Python 3
4. 双击 start-session.bat 打开会话窗口
   命令行：ffmpeg-client.bat "画面旋转 90 度" --media in.mp4

Windows 默认走本机 Ollama：http://127.0.0.1:11434/v1 ，模型 qwen2.5:7b。
详细用法见 README.md。
'@ | Set-Content -Path (Join-Path $dest "使用说明.txt") -Encoding utf8
    $zipPath = Join-Path $RepoRoot "dist\ffmpeg-llm-py-windows-x86_64-full.zip"
    Write-Zip $dest $zipPath
    Write-Host "packed py $dest"
    Write-Host "zip    $zipPath"
}

New-Item -ItemType Directory -Force -Path (Join-Path $RepoRoot "dist") | Out-Null
if ($Flavor -eq "rust" -or $Flavor -eq "both") { Pack-Rust }
if ($Flavor -eq "py" -or $Flavor -eq "both") { Pack-Py }

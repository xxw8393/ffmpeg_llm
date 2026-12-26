# Build release binary for Windows.
# Usage:
#   .\scripts\build.ps1                # lightweight single binary
#   .\scripts\build.ps1 -WithFFmpeg    # download full-featured FFmpeg and bundle zip
param(
    [switch]$WithFFmpeg
)
$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoDir = Resolve-Path (Join-Path $ScriptDir "..")
Set-Location $RepoDir

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Error "cargo not found. Install Rust via https://rustup.rs"
    exit 1
}

$Arch = $env:PROCESSOR_ARCHITECTURE.ToLower()
$OutDir = Join-Path $RepoDir "dist"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

Write-Host "Building ffmpeg-client (release) for windows-$Arch..."
cargo build --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$Src = Join-Path $RepoDir "target\release\ffmpeg-client.exe"
$Dst = Join-Path $OutDir "ffmpeg-client-windows-$Arch.exe"
Copy-Item $Src $Dst -Force
Write-Host "Done: $Dst"

if ($WithFFmpeg) {
    $FfZip = Join-Path $env:TEMP "ffmpeg-release-full.zip"
    $FfExtract = Join-Path $env:TEMP "ffmpeg-full-extract"
    Write-Host "Downloading full-featured FFmpeg..."
    Invoke-WebRequest -Uri "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-full.zip" -OutFile $FfZip
    if (Test-Path $FfExtract) { Remove-Item -Recurse -Force $FfExtract }
    Expand-Archive -Path $FfZip -DestinationPath $FfExtract -Force
    $BinDir = Join-Path (Get-ChildItem $FfExtract -Directory | Select-Object -First 1).FullName "bin"
    $Bundle = Join-Path $OutDir "ffmpeg-client-windows-$Arch-with-ffmpeg"
    if (Test-Path $Bundle) { Remove-Item -Recurse -Force $Bundle }
    New-Item -ItemType Directory -Force -Path $Bundle | Out-Null
    Copy-Item $Src (Join-Path $Bundle "ffmpeg-client.exe") -Force
    Copy-Item (Join-Path $BinDir "ffmpeg.exe") $Bundle -Force
    Copy-Item (Join-Path $BinDir "ffprobe.exe") $Bundle -Force
    Compress-Archive -Path "$Bundle\*" -DestinationPath "$Bundle.zip" -Force
    Write-Host "Done: $Bundle.zip"
}

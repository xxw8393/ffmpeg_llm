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
    $RepoRoot = (Resolve-Path (Join-Path $RepoDir "..")).Path
    $Fetch = Join-Path $RepoRoot "scripts\fetch_windows_ffmpeg_full.ps1"
    $Pack = Join-Path $RepoRoot "scripts\pack_windows_full.ps1"
    Write-Host "Downloading full-featured FFmpeg..."
    $BinDir = & $Fetch -OutDir (Join-Path $env:TEMP "ffmpeg-llm-full") | Select-Object -Last 1
    & $Pack -RepoRoot $RepoRoot -ClientExe $Src -FFmpegBinDir $BinDir -Flavor both
    Write-Host "Done: $(Join-Path $RepoRoot 'dist\ffmpeg-llm-rust-windows-x86_64-full.zip')"
    Write-Host "Done: $(Join-Path $RepoRoot 'dist\ffmpeg-llm-py-windows-x86_64-full.zip')"
}

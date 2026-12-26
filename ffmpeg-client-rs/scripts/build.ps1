# Build release binary for Windows.
# Outputs dist\ffmpeg-client-windows-x86_64.exe (or arch-specific)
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

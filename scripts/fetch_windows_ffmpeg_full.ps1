# Download the full-featured Windows FFmpeg build and print its bin directory.
# gyan's old ffmpeg-release-full.zip now 404s; the full build is published as
# GitHub zip / 7z. Essentials is rejected because this project needs the full set.
param(
    [string]$OutDir = ""
)
$ErrorActionPreference = "Stop"

if (-not $OutDir) {
    $OutDir = Join-Path $env:TEMP "ffmpeg-llm-full"
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

function Get-FFmpegAuthHeaders {
    $headers = @{ "User-Agent" = "ffmpeg-llm-pack" }
    if ($env:GITHUB_TOKEN) {
        $headers["Authorization"] = "Bearer $($env:GITHUB_TOKEN)"
    }
    return $headers
}

function Resolve-FullZipUrl {
    $headers = Get-FFmpegAuthHeaders
    try {
        $rel = Invoke-RestMethod -Headers $headers -Uri "https://api.github.com/repos/GyanD/codexffmpeg/releases/latest"
        $asset = $rel.assets | Where-Object {
            $_.name -like "*-full_build.zip" -and $_.name -notlike "*shared*"
        } | Select-Object -First 1
        if ($asset -and $asset.browser_download_url) {
            return [string]$asset.browser_download_url
        }
    } catch {
        Write-Host "GitHub latest release lookup failed: $($_.Exception.Message)"
    }
    return "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-full_build.zip"
}

function Find-7Zip {
    $candidates = @(
        "${env:ProgramFiles}\7-Zip\7z.exe",
        "${env:ProgramFiles(x86)}\7-Zip\7z.exe"
    )
    foreach ($path in $candidates) {
        if ($path -and (Test-Path $path)) { return $path }
    }
    $cmd = Get-Command 7z -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    return $null
}

function Find-FFmpegBin([string]$Root) {
    $exe = Get-ChildItem -Path $Root -Filter "ffmpeg.exe" -Recurse -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if (-not $exe) { return $null }
    $probe = Join-Path $exe.DirectoryName "ffprobe.exe"
    if (-not (Test-Path $probe)) { return $null }
    return $exe.DirectoryName
}

function Assert-FullFFmpeg([string]$BinDir) {
    $ffmpeg = Join-Path $BinDir "ffmpeg.exe"
    $conf = & $ffmpeg -hide_banner -buildconf 2>&1 | Out-String
    if ($conf -notmatch "libdav1d") {
        throw "Downloaded FFmpeg is not the full build (libdav1d missing). Use Gyan full_build, not essentials."
    }
    $filters = & $ffmpeg -hide_banner -filters 2>&1 | Out-String
    foreach ($need in @("subtitles", "drawtext", "delogo")) {
        if ($filters -notmatch $need) {
            throw "Full FFmpeg is missing filter: $need"
        }
    }
    Write-Host "Verified full FFmpeg at $BinDir"
}

$existing = Find-FFmpegBin $OutDir
if ($existing) {
    Assert-FullFFmpeg $existing
    Write-Output $existing
    return
}

$zipUrl = Resolve-FullZipUrl
$zipPath = Join-Path $OutDir "ffmpeg-full_build.zip"
Write-Host "Downloading full FFmpeg: $zipUrl"
try {
    Invoke-WebRequest -Uri $zipUrl -OutFile $zipPath -Headers (Get-FFmpegAuthHeaders)
    Expand-Archive -Path $zipPath -DestinationPath $OutDir -Force
} catch {
    Write-Host "Zip download/extract failed: $($_.Exception.Message)"
    $seven = Find-7Zip
    if (-not $seven) { throw }
    $sevenUrl = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-full.7z"
    $sevenPath = Join-Path $OutDir "ffmpeg-full_build.7z"
    Write-Host "Falling back to $sevenUrl"
    Invoke-WebRequest -Uri $sevenUrl -OutFile $sevenPath
    & $seven x "-o$OutDir" $sevenPath -y | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "7z extract failed with exit $LASTEXITCODE" }
}

$binDir = Find-FFmpegBin $OutDir
if (-not $binDir) {
    throw "ffmpeg.exe / ffprobe.exe not found after extracting the full FFmpeg package"
}
Assert-FullFFmpeg $binDir
Write-Output $binDir

# Build Windows funasr-mnn.exe with a static MNN 3.6.2 runtime.
# Output: dist/windows-runtime/funasr-mnn.exe
param(
    [string]$RepoRoot = "",
    [string]$WorkDir = ""
)
$ErrorActionPreference = "Stop"

if (-not $RepoRoot) {
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
}
if (-not $WorkDir) {
    $WorkDir = Join-Path $env:TEMP "ffmpeg-llm-mnn-win"
}

$Runtime = Join-Path $RepoRoot "dist\windows-runtime"
New-Item -ItemType Directory -Force -Path $WorkDir | Out-Null
New-Item -ItemType Directory -Force -Path $Runtime | Out-Null

$srcTar = Join-Path $WorkDir "MNN-3.6.2.tar.gz"
$srcDir = Join-Path $WorkDir "MNN-3.6.2"
if (-not (Test-Path (Join-Path $srcDir "CMakeLists.txt"))) {
    Write-Host "Downloading MNN 3.6.2 source"
    Invoke-WebRequest -Uri "https://github.com/alibaba/MNN/archive/refs/tags/3.6.2.tar.gz" -OutFile $srcTar
    tar -xf $srcTar -C $WorkDir
    if ($LASTEXITCODE -ne 0) { throw "MNN source extract failed" }
}
if (-not (Test-Path (Join-Path $srcDir "include\MNN\Interpreter.hpp"))) {
    throw "MNN source extract failed: $srcDir"
}

$mnnBuild = Join-Path $WorkDir "mnn-build"
# The Visual Studio generator locates MSVC itself; Ninja outside a developer
# prompt would pick up MinGW gcc from PATH.
$generator = @("-A", "x64")
cmake -S $srcDir -B $mnnBuild @generator `
    -DMNN_BUILD_SHARED_LIBS=OFF `
    -DMNN_WIN_RUNTIME_MT=ON `
    -DMNN_BUILD_CONVERTER=OFF `
    -DMNN_BUILD_TOOLS=OFF `
    -DMNN_BUILD_DEMO=OFF `
    -DMNN_BUILD_TEST=OFF `
    -DMNN_OPENCL=OFF `
    -DMNN_VULKAN=OFF `
    -DMNN_AVX512=OFF
if ($LASTEXITCODE -ne 0) { throw "MNN cmake configure failed" }
cmake --build $mnnBuild --config Release -j
if ($LASTEXITCODE -ne 0) { throw "MNN build failed" }

$mnnLib = Get-ChildItem -Path $mnnBuild -Recurse -Include "MNN.lib","libMNN.a" |
    Select-Object -First 1
if (-not $mnnLib) { throw "MNN library not found after build" }

$sdk = Join-Path $WorkDir "mnn-sdk"
if (Test-Path $sdk) { Remove-Item -Recurse -Force $sdk }
New-Item -ItemType Directory -Force -Path (Join-Path $sdk "include") | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $sdk "lib") | Out-Null
Copy-Item (Join-Path $srcDir "include\MNN") (Join-Path $sdk "include\MNN") -Recurse -Force
Copy-Item $mnnLib.FullName (Join-Path $sdk "lib\$($mnnLib.Name)") -Force

$asrBuild = Join-Path $WorkDir "funasr-build"
cmake -S (Join-Path $RepoRoot "funasr-mnn") -B $asrBuild @generator -DMNN_ROOT="$sdk" -DFUNASR_WIN_RUNTIME_MT=ON
if ($LASTEXITCODE -ne 0) { throw "funasr-mnn cmake configure failed" }
cmake --build $asrBuild --config Release -j
if ($LASTEXITCODE -ne 0) { throw "funasr-mnn build failed" }

$exe = Get-ChildItem -Path $asrBuild -Recurse -Filter "funasr-mnn.exe" | Select-Object -First 1
if (-not $exe) { throw "funasr-mnn.exe not produced" }
Copy-Item $exe.FullName (Join-Path $Runtime "funasr-mnn.exe") -Force
Write-Host "built $(Join-Path $Runtime 'funasr-mnn.exe')"

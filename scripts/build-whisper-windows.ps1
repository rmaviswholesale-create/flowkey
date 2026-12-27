<#
.SYNOPSIS
    Build whisper.cpp v1.9.6 whisper-server.exe natively on Windows with MSVC.

.DESCRIPTION
    Supports two presets:
      - n5030-sse42  : Static SSE4.2-only build safe for Intel Pentium Silver N5030
                       (no AVX, AVX2, FMA, F16C, BMI2, or AVX-512).
      - all-variants : Universal dynamic-backend build (-DGGML_BACKEND_DL=ON
                       -DGGML_CPU_ALL_VARIANTS=ON) for newer CPUs.

.EXAMPLE
    .\scripts\build-whisper-windows.ps1 -Preset n5030-sse42
    .\scripts\build-whisper-windows.ps1 -Preset all-variants -OutDir dist\universal\bin
#>
[CmdletBinding()]
param(
    [ValidateSet("n5030-sse42", "all-variants")]
    [string]$Preset = "n5030-sse42",

    [string]$WhisperTag = "v1.9.6",

    [string]$WorkDir = (Join-Path $env:TEMP "whisper-cpp-build"),

    [string]$OutDir = ""
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    if ($Preset -eq "n5030-sse42") {
        $OutDir = Join-Path $RepoRoot "dist\bin"
    } else {
        $OutDir = Join-Path $RepoRoot "dist\bin-universal"
    }
} elseif (-not [System.IO.Path]::IsPathRooted($OutDir)) {
    $OutDir = Join-Path $RepoRoot $OutDir
}

$SrcDir = Join-Path $WorkDir "src"
$BuildDir = Join-Path $WorkDir "build-msvc-$Preset"
$RepoUrl = "https://github.com/ggml-org/whisper.cpp.git"

New-Item -ItemType Directory -Force -Path $WorkDir | Out-Null
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

if (Test-Path (Join-Path $SrcDir ".git")) {
    Write-Host "[build-whisper-windows] Using existing checkout at $SrcDir"
    $CurrentTag = (& git -C $SrcDir describe --tags --exact-match 2>$null)
    if ($CurrentTag -ne $WhisperTag) {
        Write-Host "[build-whisper-windows] Checking out $WhisperTag..."
        & git -C $SrcDir fetch --depth 1 origin "refs/tags/${WhisperTag}:refs/tags/${WhisperTag}"
        if ($LASTEXITCODE -ne 0) { throw "git fetch failed with exit code $LASTEXITCODE" }
        & git -C $SrcDir checkout --force $WhisperTag
        if ($LASTEXITCODE -ne 0) { throw "git checkout failed with exit code $LASTEXITCODE" }
    }
} else {
    Write-Host "[build-whisper-windows] Cloning whisper.cpp ($WhisperTag) into $SrcDir..."
    if (Test-Path $SrcDir) { Remove-Item -Recurse -Force $SrcDir }
    & git clone --depth 1 --branch $WhisperTag $RepoUrl $SrcDir
    if ($LASTEXITCODE -ne 0) { throw "git clone failed with exit code $LASTEXITCODE" }
}

if (Test-Path $BuildDir) {
    Remove-Item -Recurse -Force $BuildDir
}

$CommonArgs = @(
    "-S", $SrcDir,
    "-B", $BuildDir,
    "-A", "x64",
    "-DGGML_NATIVE=OFF",
    "-DWHISPER_BUILD_EXAMPLES=ON",
    "-DWHISPER_BUILD_SERVER=ON",
    "-DWHISPER_BUILD_TESTS=OFF"
)

if ($Preset -eq "n5030-sse42") {
    $PresetArgs = @(
        "-DBUILD_SHARED_LIBS=OFF",
        "-DGGML_BACKEND_DL=OFF",
        "-DGGML_CPU_ALL_VARIANTS=OFF",
        "-DGGML_SSE42=ON",
        "-DGGML_AVX=OFF",
        "-DGGML_AVX2=OFF",
        "-DGGML_FMA=OFF",
        "-DGGML_F16C=OFF",
        "-DGGML_BMI2=OFF",
        "-DGGML_AVX512=OFF",
        "-DGGML_OPENMP=OFF",
        "-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded"
    )
} else {
    $PresetArgs = @(
        "-DBUILD_SHARED_LIBS=ON",
        "-DGGML_BACKEND_DL=ON",
        "-DGGML_CPU_ALL_VARIANTS=ON"
    )
}

Write-Host "[build-whisper-windows] Configuring CMake preset '$Preset'..."
& cmake @CommonArgs @PresetArgs
if ($LASTEXITCODE -ne 0) { throw "cmake configure failed with exit code $LASTEXITCODE" }

if ($Preset -eq "n5030-sse42") {
    $CacheFile = Join-Path $BuildDir "CMakeCache.txt"
    foreach ($Flag in @("GGML_NATIVE", "GGML_AVX", "GGML_AVX2", "GGML_FMA", "GGML_F16C", "GGML_BMI2", "GGML_AVX512", "GGML_OPENMP")) {
        if (Select-String -Path $CacheFile -Pattern "^${Flag}:BOOL=ON$" -Quiet) {
            throw "Safety check failed: $Flag is ON in $CacheFile"
        }
    }
}

Write-Host "[build-whisper-windows] Building whisper-server (Release)..."
& cmake --build $BuildDir --config Release --target whisper-server --parallel
if ($LASTEXITCODE -ne 0) { throw "cmake build failed with exit code $LASTEXITCODE" }

$ServerExe = Get-ChildItem -Path $BuildDir -Recurse -Filter "whisper-server.exe" |
    Where-Object { $_.FullName -match "Release" -or $_.DirectoryName -match "bin" } |
    Select-Object -First 1

if (-not $ServerExe) {
    $ServerExe = Get-ChildItem -Path $BuildDir -Recurse -Filter "whisper-server.exe" | Select-Object -First 1
}
if (-not $ServerExe) {
    throw "whisper-server.exe not found under $BuildDir"
}

Copy-Item -Path $ServerExe.FullName -Destination (Join-Path $OutDir "whisper-server.exe") -Force
Write-Host "[build-whisper-windows] Copied whisper-server.exe ($($ServerExe.Length) bytes) -> $OutDir"

if ($Preset -eq "all-variants") {
    $Dlls = Get-ChildItem -Path $BuildDir -Recurse -Filter "*.dll" |
        Where-Object { $_.FullName -match "Release" -or $_.DirectoryName -eq $ServerExe.DirectoryName }
    foreach ($Dll in $Dlls) {
        Copy-Item -Path $Dll.FullName -Destination (Join-Path $OutDir $Dll.Name) -Force
    }
    Write-Host "[build-whisper-windows] Copied $($Dlls.Count) backend/runtime DLL(s) -> $OutDir"
}

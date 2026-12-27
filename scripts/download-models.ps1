<#
.SYNOPSIS
    Download quantized Whisper GGML models for FlowKey into %APPDATA%\FlowKey\models\.

.DESCRIPTION
    Downloads the selected Whisper GGML model from Hugging Face (ggerganov/whisper.cpp)
    into %APPDATA%\FlowKey\models\ and reports its file size and SHA-256 checksum.

.PARAMETER Model
    Model preset to download: tiny, base (default), small, or multilingual.

.PARAMETER DestDir
    Optional override directory (defaults to %APPDATA%\FlowKey\models).

.PARAMETER Force
    Re-download even if the model file already exists.

.EXAMPLE
    .\scripts\download-models.ps1
    .\scripts\download-models.ps1 -Model tiny
    .\scripts\download-models.ps1 -Model small -Force
#>
[CmdletBinding()]
param(
    [ValidateSet("tiny", "base", "small", "multilingual")]
    [string]$Model = "base",

    [string]$DestDir = "",

    [switch]$Force
)

$ErrorActionPreference = "Stop"

$Catalog = @{
    "tiny" = @{
        File = "ggml-tiny.en-q5_1.bin"
        Url  = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.en-q5_1.bin"
        Desc = "Tiny English Q5_1 (~32 MB disk, ~100-150 MB RAM, fastest on N5030)"
    }
    "base" = @{
        File = "ggml-base.en-q5_1.bin"
        Url  = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en-q5_1.bin"
        Desc = "Base English Q5_1 (~60 MB disk, ~160-240 MB RAM, recommended daily balance)"
    }
    "small" = @{
        File = "ggml-small.en-q5_1.bin"
        Url  = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en-q5_1.bin"
        Desc = "Small English Q5_1 (~190 MB disk, ~380-520 MB RAM, highest local English accuracy)"
    }
    "multilingual" = @{
        File = "ggml-base-q5_1.bin"
        Url  = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base-q5_1.bin"
        Desc = "Base Multilingual Q5_1 (~60 MB disk, ~160-240 MB RAM, non-English fallback)"
    }
}

$Entry = $Catalog[$Model]

if ([string]::IsNullOrWhiteSpace($DestDir)) {
    $AppData = $env:APPDATA
    if ([string]::IsNullOrWhiteSpace($AppData)) {
        $AppData = [Environment]::GetFolderPath("ApplicationData")
    }
    $DestDir = Join-Path (Join-Path $AppData "FlowKey") "models"
}

New-Item -ItemType Directory -Force -Path $DestDir | Out-Null

$TargetPath = Join-Path $DestDir $Entry.File
$PartPath = "$TargetPath.part"

if ((Test-Path $TargetPath) -and (-not $Force)) {
    Write-Host "[download-models] Model already exists: $TargetPath (use -Force to re-download)"
} else {
    Write-Host "[download-models] Downloading $($Entry.File)..."
    Write-Host "  Info  : $($Entry.Desc)"
    Write-Host "  Source: $($Entry.Url)"
    Write-Host "  Target: $TargetPath"

    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $PrevProgress = $ProgressPreference
    $ProgressPreference = "SilentlyContinue"
    try {
        if (Test-Path $PartPath) { Remove-Item -Force $PartPath }
        Invoke-WebRequest -Uri $Entry.Url -OutFile $PartPath -UseBasicParsing
        Move-Item -Path $PartPath -Destination $TargetPath -Force
    } finally {
        $ProgressPreference = $PrevProgress
        if (Test-Path $PartPath) { Remove-Item -Force $PartPath -ErrorAction SilentlyContinue }
    }
}

$Info = Get-Item -Path $TargetPath
$SizeMB = [Math]::Round($Info.Length / 1MB, 2)
$Hash = (Get-FileHash -Path $TargetPath -Algorithm SHA256).Hash.ToLowerInvariant()

Write-Host ""
Write-Host "Model Ready:"
Write-Host "  File   : $TargetPath"
Write-Host "  Size   : $($Info.Length) bytes ($SizeMB MB)"
Write-Host "  SHA-256: $Hash"

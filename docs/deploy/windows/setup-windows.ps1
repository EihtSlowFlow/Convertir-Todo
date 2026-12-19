<#
.SYNOPSIS
    Builds and installs Convertir Todo (text-converter.exe) on Windows 10/11
    as a local-only (127.0.0.1) background service triggered at user logon.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\docs\deploy\windows\setup-windows.ps1
#>
[CmdletBinding()]
param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "text-converter"),
    [int]$Port = 7878,
    [switch]$SkipPdfiumDownload,
    [switch]$SkipStartupTask,
    [switch]$KeepTarget
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path
$TemplatesDir = Join-Path $InstallDir "templates"
$TargetExe = Join-Path $InstallDir "text-converter.exe"
$PdfiumDll = Join-Path $InstallDir "pdfium.dll"
$TaskName = "ConvertirTodoLocalServer"

Write-Host "==> Repository: $RepoRoot" -ForegroundColor Cyan
Write-Host "==> Install dir: $InstallDir" -ForegroundColor Cyan

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "Rust 'cargo' was not found on PATH. Install rustup (https://rustup.rs) + Visual Studio C++ Build Tools first."
}

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
New-Item -ItemType Directory -Force -Path $TemplatesDir | Out-Null

# 1. Download pdfium.dll (x64) unless already present or skipped
if (-not $SkipPdfiumDownload -and -not (Test-Path $PdfiumDll)) {
    Write-Host "==> Downloading pdfium-win-x64.tgz..." -ForegroundColor Cyan
    $TmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("pdfium-setup-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null
    try {
        $ArchivePath = Join-Path $TmpDir "pdfium-win-x64.tgz"
        $Url = "https://github.com/bblanchon/pdfium-binaries/releases/latest/download/pdfium-win-x64.tgz"
        Invoke-WebRequest -Uri $Url -OutFile $ArchivePath -UseBasicParsing
        & tar.exe -xzf $ArchivePath -C $TmpDir
        $ExtractedDll = Get-ChildItem -Path $TmpDir -Filter "pdfium.dll" -Recurse | Select-Object -First 1
        if (-not $ExtractedDll) {
            throw "pdfium.dll not found inside downloaded archive."
        }
        Copy-Item -Force -Path $ExtractedDll.FullName -Destination $PdfiumDll
        Write-Host "    Installed $PdfiumDll" -ForegroundColor Green
    } finally {
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $TmpDir
    }
} elseif (Test-Path $PdfiumDll) {
    Write-Host "==> pdfium.dll already present at $PdfiumDll" -ForegroundColor Green
}

# 2. Build release binary
Push-Location $RepoRoot
try {
    Write-Host "==> Building release binary (cargo build --release)..." -ForegroundColor Cyan
    & cargo build --release
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release failed with exit code $LASTEXITCODE"
    }

    $BuiltExe = Join-Path $RepoRoot "target\release\text-converter.exe"
    if (-not (Test-Path $BuiltExe)) {
        throw "Expected binary not found at $BuiltExe"
    }

    # Stop running instance if present before replacing binary
    Get-Process -Name "text-converter" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 400

    Copy-Item -Force -Path $BuiltExe -Destination $TargetExe
    Write-Host "    Installed $TargetExe" -ForegroundColor Green

    if (-not $KeepTarget) {
        Write-Host "==> Reclaiming build directory (cargo clean)..." -ForegroundColor Cyan
        & cargo clean
    }
} finally {
    Pop-Location
}

# 3. Write hidden launcher script (sets strict loopback env vars and avoids console popups)
$LauncherScript = Join-Path $InstallDir "start-hidden.ps1"
@"
`$env:HOST = "127.0.0.1"
`$env:PORT = "$Port"
`$env:PDFIUM_LIB_DIR = "$InstallDir"
`$env:FORM_TEMPLATES_DIR = "$TemplatesDir"
`$env:RUST_LOG = "info"
Start-Process -FilePath "$TargetExe" -WorkingDirectory "$InstallDir" -WindowStyle Hidden
"@ | Set-Content -Encoding UTF8 -Path $LauncherScript

# 4. Register Task Scheduler logon job (per-user, no elevation required)
if (-not $SkipStartupTask) {
    Write-Host "==> Registering Task Scheduler task '$TaskName'..." -ForegroundColor Cyan
    $Action = New-ScheduledTaskAction `
        -Execute "powershell.exe" `
        -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$LauncherScript`"" `
        -WorkingDirectory $InstallDir
    $Trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
    $Settings = New-ScheduledTaskSettingsSet `
        -AllowStartIfOnBatteries `
        -DontStopIfGoingOnBatteries `
        -ExecutionTimeLimit ([TimeSpan]::Zero) `
        -RestartCount 3 `
        -RestartInterval (New-TimeSpan -Minutes 1)

    Register-ScheduledTask `
        -TaskName $TaskName `
        -Action $Action `
        -Trigger $Trigger `
        -Settings $Settings `
        -Description "Convertir Todo — Localhost Document Converter & Exact PDF Form Filler (127.0.0.1:$Port)" `
        -Force | Out-Null
}

# 5. Start server immediately and verify /api/health
Write-Host "==> Starting Convertir Todo in background on http://127.0.0.1:$Port..." -ForegroundColor Cyan
& powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File $LauncherScript
Start-Sleep -Seconds 2

try {
    $Health = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/api/health" -TimeoutSec 5
    Write-Host "==> Service active: $($Health | ConvertTo-Json -Compress)" -ForegroundColor Green
} catch {
    Write-Warning "Server did not respond yet on http://127.0.0.1:$Port/api/health. Try running '$TargetExe' manually to inspect logs."
}

Write-Host ""
Write-Host "Ready! Open http://127.0.0.1:$Port in your browser." -ForegroundColor Green
Write-Host "Optional custom hostname (run PowerShell as Administrator):"
Write-Host '  Add-Content -Path "$env:SystemRoot\System32\drivers\etc\hosts" -Value "`r`n127.0.0.1  convertidor-formatos"'

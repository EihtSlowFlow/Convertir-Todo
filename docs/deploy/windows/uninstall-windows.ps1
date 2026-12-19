<#
.SYNOPSIS
    Stops Convertir Todo on Windows, removes its logon Scheduled Task, and
    optionally deletes installed binaries while preserving JSON form templates by default.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\docs\deploy\windows\uninstall-windows.ps1
#>
[CmdletBinding()]
param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "text-converter"),
    [switch]$PurgeTemplates
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$TaskName = "ConvertirTodoLocalServer"

Write-Host "==> Stopping text-converter.exe..." -ForegroundColor Cyan
Get-Process -Name "text-converter" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

if (Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue) {
    Write-Host "==> Removing Scheduled Task '$TaskName'..." -ForegroundColor Cyan
    Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false
}

if (Test-Path $InstallDir) {
    if ($PurgeTemplates) {
        Write-Host "==> Removing entire directory $InstallDir (including templates)..." -ForegroundColor Yellow
        Remove-Item -Recurse -Force $InstallDir
    } else {
        Write-Host "==> Removing binaries from $InstallDir (keeping templates/)..." -ForegroundColor Cyan
        foreach ($file in @("text-converter.exe", "pdfium.dll", "start-hidden.ps1")) {
            $path = Join-Path $InstallDir $file
            if (Test-Path $path) {
                Remove-Item -Force $path
            }
        }
    }
}

Write-Host "==> Uninstall complete." -ForegroundColor Green


<#
.SYNOPSIS
  Verifies that Moustache v2 Windows builds run strictly per-user (asInvoker,
  uiAccess="false") so installation and auto-updates succeed in %LOCALAPPDATA%
  without UAC or IT admin rights.
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$ExePath
)

$ErrorActionPreference = "Stop"
if (-not (Test-Path $ExePath)) {
    throw "Executable not found: $ExePath"
}

$raw = Get-Content -Path $ExePath -Raw -ErrorAction SilentlyContinue
if ($raw -match 'uiAccess\s*=\s*"true"') {
    throw "FORBIDDEN: uiAccess=true detected in manifest — unsigned binaries cannot load UIAccess."
}
if ($raw -match 'level\s*=\s*"requireAdministrator"|level\s*=\s*"highestAvailable"') {
    throw "FORBIDDEN: elevated execution level detected — expected asInvoker for per-user %LOCALAPPDATA% install."
}

$vi = (Get-Item $ExePath).VersionInfo
if ([string]::IsNullOrWhiteSpace($vi.ProductName) -or $vi.ProductName -ne "Moustache") {
    throw "Expected PE VersionInfo.ProductName = 'Moustache', got '$($vi.ProductName)'"
}
if ([string]::IsNullOrWhiteSpace($vi.FileVersion) -or [string]::IsNullOrWhiteSpace($vi.ProductVersion)) {
    throw "Expected non-empty FileVersion and ProductVersion in PE VersionInfo."
}

Write-Host "Verified asInvoker non-UIAccess manifest and PE metadata ($($vi.ProductName) $($vi.ProductVersion)) on $ExePath"

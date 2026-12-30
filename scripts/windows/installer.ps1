<#
.SYNOPSIS
  Puts the files of the program in one folder, and makes the installer from that folder.
#>
param(
  [Parameter(Mandatory = $true)][string]$Programs,
  # The folder with moustache-ears.exe from engine.yml.
  [Parameter(Mandatory = $true)][string]$Ears,
  [Parameter(Mandatory = $true)][string]$Files,
  [Parameter(Mandatory = $true)][string]$OutFolder
)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "../..")).Path
$found = Select-String -Path "$root/pkg/core/version.blood" -Pattern '^pub const VERSION: str = "(\d+\.\d+\.\d+)"$'
if (-not $found) { throw "pkg/core/version.blood has no version" }
$version = $found.Matches[0].Groups[1].Value

# NSIS 3.11, from the archive that the project Tauri publishes.
$zip = Join-Path $env:RUNNER_TEMP "nsis.zip"
curl.exe -fsSL --retry 3 -o $zip "https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.11/nsis-3.11.zip"
if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne "C7D27F780DDB6CFFB4730138CD1591E841F4B7EDB155856901CDF5F214394FA1") { throw "The NSIS archive has the wrong SHA-256" }
Expand-Archive $zip (Join-Path $env:RUNNER_TEMP "nsis") -Force
$makensis = (Get-ChildItem (Join-Path $env:RUNNER_TEMP "nsis") -Recurse -Filter makensis.exe | Select-Object -First 1).FullName

New-Item -ItemType Directory -Force -Path $files, $OutFolder | Out-Null
Copy-Item "$Programs\Moustache.exe", "$Programs\moustache-cli.exe" $files
Copy-Item "$Ears\moustache-ears.exe", "$Ears\moustache-ears-licenses.txt" $files
Copy-Item "$root\pkg\app\look\*" $files
# The C++ runtime from the folder that Microsoft lets programs distribute.
$runtime = Get-ChildItem (Join-Path $env:VCToolsInstallDir "..\..\..\Redist\MSVC\*\x64\Microsoft.VC*.CRT\vcruntime140.dll") |
  Sort-Object { $_.VersionInfo.FileVersionRaw } | Select-Object -Last 1
if (-not $runtime) { throw "Visual Studio has no vcruntime140.dll to distribute" }
Copy-Item $runtime.FullName $files
# Blood makes console programs. Without this change Windows opens a console window next to Moustache.
editbin.exe /NOLOGO /SUBSYSTEM:WINDOWS "$files\Moustache.exe"
if ($LASTEXITCODE -ne 0) { throw "editbin failed" }
& "$PSScriptRoot/program-icon.ps1" -Program "$files\Moustache.exe" -Icon "$root\pkg\app\installer\icon.ico"

Write-Host "Libraries that the files need:"
$have = (Get-ChildItem $files).Name
$missing = @()
foreach ($file in Get-ChildItem $files -Include *.exe, *.dll -Recurse) {
  $needs = dumpbin.exe /NOLOGO /DEPENDENTS $file.FullName | Select-String '^\s+(\S+\.dll)\s*$' | ForEach-Object { $_.Matches[0].Groups[1].Value }
  Write-Host "  $($file.Name): $($needs -join ', ')"
  # The C++ runtime is not a part of Windows, so it must be in the installer.
  $missing += $needs | Where-Object { $_ -match '^(vcruntime|msvcp|concrt|vcomp)\d+' -and $have -notcontains $_ }
}
$missing = @($missing | ForEach-Object { $_.ToLower() } | Sort-Object -Unique)
if ($missing) { throw "The installer needs these libraries too: $($missing -join ', ')" }

$setup = Join-Path (Resolve-Path $OutFolder).Path "Moustache_${version}_x64-setup.exe"
& $makensis /V2 /WX "-DVERSION=$version" "-DPROGRAM=$files" "-DOUTPUT=$setup" "$root\pkg\app\installer\moustache.nsi"
if ($LASTEXITCODE -ne 0) { throw "makensis failed" }
Write-Host "$setup, $([math]::Round((Get-Item $setup).Length / 1MB, 1)) MB"

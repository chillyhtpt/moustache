<#
.SYNOPSIS
  Builds moustache-cli.exe (release) and places it where Tauri's externalBin
  expects it, so the NSIS installer and the updater bundle install it next to
  Moustache.exe. Use with: pnpm tauri build --config src-tauri/tauri.cli.conf.json
#>
$ErrorActionPreference = "Stop"
$Root = Resolve-Path (Join-Path $PSScriptRoot "../..")
Push-Location $Root
try {
  cargo build --release -p moustache-cli
  if ($LASTEXITCODE -ne 0) { throw "cargo build -p moustache-cli failed" }
  $Bin = Join-Path $Root "apps/desktop/src-tauri/binaries"
  New-Item -ItemType Directory -Force -Path $Bin | Out-Null
  Copy-Item (Join-Path $Root "target/release/moustache-cli.exe") (Join-Path $Bin "moustache-cli-x86_64-pc-windows-msvc.exe") -Force
  Write-Host "moustache-cli.exe ready for bundling"
} finally {
  Pop-Location
}

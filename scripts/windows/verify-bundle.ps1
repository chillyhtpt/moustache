<#
.SYNOPSIS
  Installs the built NSIS package silently into a temporary per-user folder and
  verifies: Moustache.exe and moustache-cli.exe are installed side by side, the
  CLI runs from there (shared resources/bin), the install folder is on the
  user PATH, and the uninstaller removes it from PATH again.
#>
param(
  [Parameter(Mandatory = $true)][string]$Installer,
  [Parameter(Mandatory = $true)][string]$Fixture
)
$ErrorActionPreference = "Stop"

function Get-UserPath {
  [Environment]::GetEnvironmentVariable("Path", "User")
}

$Dir = Join-Path $env:RUNNER_TEMP "moustache-install-test"
if (Test-Path $Dir) { Remove-Item -Recurse -Force $Dir }
$p = Start-Process -FilePath $Installer -ArgumentList "/S", "/D=$Dir" -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "Installer exited with $($p.ExitCode)" }

$app = Get-ChildItem -Path $Dir -Filter "*.exe" | Where-Object { $_.Name -ieq "Moustache.exe" -or $_.Name -ieq "moustache-desktop.exe" } | Select-Object -First 1
if (-not $app) { throw "Moustache.exe not found in $Dir" }
$cli = Join-Path $Dir "moustache-cli.exe"
if (-not (Test-Path $cli)) { throw "moustache-cli.exe not found next to $($app.Name)" }
if (-not (Test-Path (Join-Path $Dir "resources/bin/llama-server.exe"))) { throw "resources/bin missing" }
$dupes = Get-ChildItem -Path $Dir -Filter "*.dll" -File | Where-Object { Test-Path (Join-Path $Dir "resources/bin/$($_.Name)") }
if ($dupes) { throw "Duplicate DLLs next to the executables: $($dupes.Name -join ', ')" }

$data = Join-Path $env:RUNNER_TEMP "moustache-cli-data"
& $cli --version
if ($LASTEXITCODE -ne 0) { throw "moustache-cli --version failed" }
$json = & $cli --data-dir $data inspect $Fixture --json 2>$null
if ($LASTEXITCODE -ne 0) { throw "moustache-cli inspect failed" }
$report = $json | ConvertFrom-Json
if ($report.durationSeconds -lt 1) { throw "unexpected inspect output: $json" }
$status = & $cli --data-dir $data status --json 2>$null | ConvertFrom-Json
if ($status.dataDir -ne $data) { throw "status reported $($status.dataDir)" }
$mcp = '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | & $cli --data-dir $data mcp 2>$null | ConvertFrom-Json
if ($mcp.result.tools.Count -ne 7) { throw "MCP tools/list returned $($mcp.result.tools.Count) tools (expected 7)" }

$full = [IO.Path]::GetFullPath($Dir).TrimEnd('\')
$entries = (Get-UserPath) -split ";" | ForEach-Object { $_.TrimEnd('\') }
if ($entries -notcontains $full) { throw "Install folder is not on the user PATH: $(Get-UserPath)" }

$u = Start-Process -FilePath (Join-Path $Dir "uninstall.exe") -ArgumentList "/S" -Wait -PassThru
Start-Sleep -Seconds 3
$entries = (Get-UserPath) -split ";" | ForEach-Object { $_.TrimEnd('\') }
if ($entries -contains $full) { throw "Uninstall left the install folder on the user PATH" }
Write-Host "Verified $($app.Name) + moustache-cli.exe, shared resources/bin, PATH add and remove."

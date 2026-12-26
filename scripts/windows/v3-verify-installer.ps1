<#
.SYNOPSIS
  Installs Moustache 3 without questions, starts it from its folder, updates it while it runs, and removes it.
#>
param([Parameter(Mandatory = $true)][string]$Installer)
$ErrorActionPreference = "Stop"
$dir = Join-Path $env:LOCALAPPDATA "Programs\Moustache 3"
$key = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Moustache 3"
function Get-App { Get-Process Moustache -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$dir\*" } }
function Wait-Until($seconds, $what, [scriptblock]$test) {
  $end = (Get-Date).AddSeconds($seconds)
  while (-not (& $test)) {
    if ((Get-Date) -gt $end) { throw "Not after $seconds seconds: $what" }
    Start-Sleep -Milliseconds 300
  }
  Write-Host "Yes: $what"
}

$p = Start-Process $Installer -ArgumentList "/S" -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "The installer stopped with code $($p.ExitCode)" }
foreach ($name in "Moustache.exe", "moustache-cli.exe", "onnxruntime.dll", "vcruntime140.dll", "tray.png", "window.png", "NunitoSans-Regular.ttf", "NunitoSans-SemiBold.ttf",
  "Grandstander-Bold.ttf", "MoustacheMarks.ttf", "FONTS-LICENSE.txt", "uninstall.exe") {
  if (-not (Test-Path "$dir\$name")) { throw "$name is not installed" }
}
if (Get-App) { throw "A normal installation without questions must not start Moustache" }
$version = (Get-ItemProperty $key).DisplayVersion
$said = (& "$dir\moustache-cli.exe" --version | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or -not $said.Contains($version)) { throw "The command line says '$said', the installer says '$version'" }

$first = Start-Process "$dir\Moustache.exe" -PassThru
Start-Sleep -Seconds 8
if ($first.HasExited) { throw "The installed app stopped with code $($first.ExitCode)" }
Write-Host "Yes: the installed app runs"

# The same steps as an update: the installer starts while Moustache runs, and waits for its end.
$update = Start-Process $Installer -ArgumentList "/S", "/UPDATE" -PassThru
Start-Sleep -Seconds 4
if ($update.HasExited) { throw "The update did not wait for Moustache" }
if ($first.HasExited) { throw "The update stopped Moustache" }
Write-Host "Yes: the update waits while Moustache runs"
Stop-Process -Id $first.Id
Wait-Until 60 "the update ends" { $update.HasExited }
if ($update.ExitCode -ne 0) { throw "The update stopped with code $($update.ExitCode)" }
Wait-Until 20 "the update starts Moustache again" { Get-App }

# An installation by hand over a running copy.
$p = Start-Process $Installer -ArgumentList "/S" -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "The installation over a running copy stopped with code $($p.ExitCode)" }
if (Get-App) { throw "The old copy still runs" }
Write-Host "Yes: an installation replaces a running copy"

$null = Start-Process "$dir\Moustache.exe" -PassThru
Wait-Until 20 "Moustache runs before the uninstaller starts" { Get-App }
Start-Sleep -Seconds 3
$p = Start-Process "$dir\uninstall.exe" -ArgumentList "/S" -Wait -PassThru
try {
  Wait-Until 45 "the uninstaller removes the program" { -not (Test-Path $dir) -and -not (Test-Path $key) }
} catch {
  Get-Process | Where-Object { $_.Path -like "$dir\*" -or $_.Name -match "moustache|^Un" } | Format-Table Name, Id, Path | Out-String | Write-Host
  Get-ChildItem $dir -ErrorAction SilentlyContinue | Out-String | Write-Host
  Write-Host "Registry key: $(Test-Path $key)"
  throw
}

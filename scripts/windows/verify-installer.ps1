<#
.SYNOPSIS
  Installs Moustache, installs it again while it runs, and removes it.
#>
param([Parameter(Mandatory = $true)][string]$Installer, [string]$Pictures = "$env:RUNNER_TEMP\pictures")
$ErrorActionPreference = "Stop"
. "$PSScriptRoot/desk.ps1"

Write-Host "The installer has $([math]::Round((Get-Item $Installer).Length / 1MB, 1)) MB"
if ((Get-Item $Installer).Length -gt 12MB) { throw "The installer is too large" }
$p = Start-Process $Installer -ArgumentList "/S" -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "The installer stopped with code $($p.ExitCode)" }
foreach ($name in "Moustache.exe", "moustache-cli.exe", "vcruntime140.dll", "tray.png", "window.png", "NunitoSans-Regular.ttf", "NunitoSans-SemiBold.ttf",
  "Grandstander-Bold.ttf", "MoustacheMarks.ttf", "FONTS-LICENSE.txt", "moustache-ears.exe", "moustache-ears-licenses.txt", "test-en.wav", "uninstall.exe") {
  if (-not (Test-Path "$dir\$name")) { throw "$name is not installed" }
}
if (Get-App) { throw "An installation without questions must not start Moustache" }
$version = (Get-ItemProperty $key).DisplayVersion
$said = (& "$dir\moustache-cli.exe" --version | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or -not $said.Contains($version)) { throw "The command line says '$said', the installer says '$version'" }
if (-not ([Environment]::GetEnvironmentVariable("Path", "User") -split ";" -contains $dir)) { throw "The command line is not in the PATH" }

# A person starts the installer while Moustache and its command line run.
$first = Start-Process $exe -PassThru
$null = $first.Handle
Start-Sleep -Seconds 5
$agent = Start-Process "$dir\moustache-cli.exe" -ArgumentList "mcp" -PassThru -WindowStyle Hidden
$clock = [Diagnostics.Stopwatch]::StartNew()
$again = Start-Process $Installer -PassThru
$null = $again.Handle
Start-Sleep -Milliseconds 700
Save-Screen "installer"
Wait-Until 30 "the installer opens the new copy" { Get-App | Where-Object { $_.Id -ne $first.Id } }
Write-Host "The installation took $([math]::Round($clock.Elapsed.TotalSeconds, 1)) seconds"
if (-not $first.HasExited -or $first.ExitCode -ne 0) { throw "The old copy did not end in the normal way" }
Wait-Until 30 "the installer ends without a question" { $again.HasExited }
if ($again.ExitCode -ne 0) { throw "The installer stopped with code $($again.ExitCode)" }
if (-not $agent.HasExited) { Stop-Process -Id $agent.Id }
Start-Sleep -Seconds 3
Save-Screen "after-installer"

$p = Start-Process "$dir\uninstall.exe" -ArgumentList "/S" -Wait -PassThru
Wait-Until 60 "the uninstaller removes the program" { -not (Test-Path $key) -and -not (Test-Path $exe) }
Start-Sleep -Seconds 2
if (Test-Path $dir) { Get-ChildItem $dir | Out-String | Write-Host; throw "The folder of the program stays" }
if ([Environment]::GetEnvironmentVariable("Path", "User") -split ";" -contains $dir) { throw "The PATH still has the folder" }
if (-not (Test-Path "$env:LOCALAPPDATA\com.moustache.desktop\data")) { throw "The uninstaller removed the data of the user" }

<#
.SYNOPSIS
  Installs an older test version and updates it to the newest release with the button in the window.
#>
param([Parameter(Mandatory = $true)][string]$Installer, [Parameter(Mandatory = $true)][string]$Pictures)
$ErrorActionPreference = "Stop"
$began = Get-Date
. "$PSScriptRoot/desk.ps1"

$p = Start-Process $Installer -ArgumentList "/S" -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "The installer stopped with code $($p.ExitCode)" }
$before = (Get-ItemProperty $key).DisplayVersion
$app = Start-Process $exe -PassThru
$null = $app.Handle
Wait-Until 20 "the window opens" { [Desk]::Find("Moustache") }
Skip-Setup
Wait-Until 180 "Moustache shows the new version" { Test-Name "^(Update now|Update to)" }
Save-Screen "update-ready"
Get-ChildItem "$env:LOCALAPPDATA\com.moustache.desktop\updates" | Format-Table Name, Length | Out-String | Write-Host
$clock = [Diagnostics.Stopwatch]::StartNew()
if (-not (Press "^(Update now|Update to)")) { throw "The button does not work" }
Wait-Until 40 "the new copy runs" { Get-App | Where-Object { $_.Id -ne $app.Id } }
Wait-Until 40 "the old copy ends" { $app.HasExited }
Wait-Until 40 "the new copy shows its window" { [Desk]::Find("Moustache") }
Write-Host "The update took $([math]::Round($clock.Elapsed.TotalSeconds, 1)) seconds"
if ($app.ExitCode -ne 0) { throw "The old copy ended with code $($app.ExitCode)" }
Start-Sleep -Seconds 5
Save-Screen "update-done"
$after = (Get-ItemProperty $key).DisplayVersion
$said = (& "$dir\moustache-cli.exe" --version | Out-String).Trim()
Write-Host "Before: $before, after: $after, command line: $said"
if ($after -eq $before -or -not $said.Contains($after)) { throw "The version did not change" }
if (Get-ChildItem "$dir\*.old") { throw "The old files stay" }
if (Test-Name "without its last steps") { throw "The update looks like a crash" }
Start-Process $exe -ArgumentList "--quit"
Wait-Until 40 "the new copy ends" { -not (Get-App) }
$crashes = Get-Crashes
if ($crashes) { $crashes | ForEach-Object { Write-Host $_.Message }; throw "Windows recorded $($crashes.Count) crashes of Moustache" }

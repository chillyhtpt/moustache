<#
.SYNOPSIS
  Puts this version over version 1.0.1, and tests that Cohere replaces the old model in a safe way.
.DESCRIPTION
  1. Without a connection to the models, the old model stays and still writes the words of a recording.
  2. With a connection, Cohere comes, passes its test, and only then the old model goes away.
  The settings and the data of the user stay.
#>
param([Parameter(Mandatory = $true)][string]$Installer, [Parameter(Mandatory = $true)][string]$Pictures)
$ErrorActionPreference = "Stop"
$began = Get-Date
. "$PSScriptRoot/desk.ps1"

$data = "$env:LOCALAPPDATA\com.moustache.desktop"
$old = "$data\models\parakeet-tdt-v3-int8"
$new = "$data\models\cohere-transcribe-2-nano"
$sound = "$PSScriptRoot\..\..\pkg\app\look\test-en.wav"
$hosts = "$env:SystemRoot\System32\drivers\etc\hosts"
$cli = "$dir\moustache-cli.exe"

function Install-Silent($file) {
  $p = Start-Process $file -ArgumentList "/S" -Wait -PassThru
  if ($p.ExitCode -ne 0) { throw "The installer stopped with code $($p.ExitCode)" }
}
function Stop-WithQuit {
  Start-Process $exe -ArgumentList "--quit"
  Wait-Until 60 "Moustache ends" { -not (Get-App) }
}
function Get-Models { ((& $cli status --json | Out-String) | ConvertFrom-Json).models }
function Test-Words($model) {
  $words = & $cli transcribe $sound --mode memo --model $model --format txt --no-save | Out-String
  Write-Host "Words with ${model}: $words"
  if ($LASTEXITCODE -ne 0 -or $words -notmatch "country") { throw "$model did not write the words" }
}

# The computer of a user: no data of the earlier steps.
if (Get-App) { throw "Moustache runs already" }
Remove-Item $data -Recurse -Force -ErrorAction SilentlyContinue
$first = "$env:RUNNER_TEMP\moustache-1.0.1.exe"
curl.exe -fsSL --retry 3 -o $first "https://github.com/chillyhtpt/moustache/releases/download/v1.0.1/Moustache_1.0.1_x64-setup.exe"
if ($LASTEXITCODE -ne 0) { throw "Version 1.0.1 is not here" }
Install-Silent $first
& $cli models install parakeet
if ($LASTEXITCODE -ne 0) { throw "The old model did not come" }

$normal = Get-Content $hosts -Raw
try {
  # The models of version 1.0.1 are complete enough, so it must not start another download now.
  Add-Content $hosts "`r`n127.0.0.1 huggingface.co`r`n::1 huggingface.co"
  Clear-DnsClientCache
  $null = Start-Process $exe -PassThru
  Wait-Until 20 "version 1.0.1 opens" { [Desk]::Find("Moustache") }
  Skip-Setup
  Stop-WithQuit
  Test-Words "parakeet"

  Install-Silent $Installer
  $null = Start-Process $exe -PassThru
  Wait-Until 20 "the new version opens" { [Desk]::Find("Moustache") }
  Start-Sleep -Seconds 25
  Save-Screen "models-no-connection"
  if (-not (Test-Path "$old\*.onnx")) { throw "The old model went away without a new one" }
  if (-not (Get-App)) { throw "Moustache stopped without a connection" }
  Stop-WithQuit
  Test-Words "auto"
  Write-Host "Yes: without a connection the old model stays and works"
}
finally {
  [IO.File]::WriteAllText($hosts, $normal)
  Clear-DnsClientCache
}

$null = Start-Process $exe -PassThru
Wait-Until 400 "Cohere is here" { (Test-Path "$new\*.gguf") -and (Test-Path "$new\silero_vad*") }
Wait-Until 120 "the old model goes away after the test" { -not (Test-Path "$old\*.onnx") }
Save-Screen "models-changed"
Get-ChildItem "$data\models" -Recurse -File | Format-Table FullName, Length -AutoSize | Out-String -Width 200 | Write-Host
if (Test-Name "does not work on this computer") { throw "Moustache says that Cohere does not work" }
Stop-WithQuit
$state = Get-Models
$state | Format-Table | Out-String | Write-Host
Test-Words "auto"
Test-Words "cohere"

# The next start changes nothing, and it does not get the old model again.
$null = Start-Process $exe -PassThru
Start-Sleep -Seconds 20
if (Test-Path "$old\*.onnx") { throw "The old model came back" }
if (-not (Test-Path "$new\*.gguf")) { throw "Cohere went away" }
Stop-WithQuit
$crashes = Get-Crashes
if ($crashes) { $crashes | ForEach-Object { Write-Host $_.Message }; throw "Windows recorded $($crashes.Count) crashes of Moustache" }
Write-Host "Yes: Cohere replaced the old model, and only after its test"

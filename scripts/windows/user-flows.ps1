<#
.SYNOPSIS
  Does what a user does with the installed Moustache on a real Windows desktop. Each release must pass it.
.DESCRIPTION
  The bar stands in its place from its first moment. The window has no title bar of Windows, and its own buttons work.
  Moustache loads its models for a dictation, ends without a crash, and leaves no mark of a crash.
#>
param([Parameter(Mandatory = $true)][string]$Installer, [Parameter(Mandatory = $true)][string]$Pictures)
$ErrorActionPreference = "Stop"
$began = Get-Date
. "$PSScriptRoot/desk.ps1"

function Get-Ears { Get-Process moustache-ears -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$dir\*" } }
# Cohere and TinyASR run in their own program. The other models are in Moustache itself.
function Get-Megabytes($process) {
  $process.Refresh()
  $sum = $process.PrivateMemorySize64
  foreach ($one in Get-Ears) { $sum += $one.PrivateMemorySize64 }
  [math]::Round($sum / 1MB)
}

# A click on the bar starts a dictation, so Moustache loads its models as it does for a user. The keyboard hook ignores
# simulated keys, and this computer has no microphone, so the dictation itself ends with a message.
function Start-WithModels {
  $app = Start-Process $exe -PassThru
  $null = $app.Handle
  Start-Sleep -Seconds 4
  $before = Get-Megabytes $app
  if (Get-Ears) { throw "Moustache loaded a speech model before the first dictation" }
  $bar = [Desk]::Find("Moustache bar")
  [Desk]::Click(($bar[0] + $bar[2]) / 2, ($bar[1] + $bar[3]) / 2)
  Start-Sleep -Milliseconds 700
  Save-Screen "after-the-click"
  $high = $before; $end = (Get-Date).AddSeconds(45)
  while ((Get-Date) -lt $end -and -not $app.HasExited -and $high -lt $before + 600) { Start-Sleep -Milliseconds 500; if (-not $app.HasExited) { $high = [math]::Max($high, (Get-Megabytes $app)) } }
  if ($app.HasExited) { throw "Moustache stopped with code $($app.ExitCode) while it loaded its models" }
  Write-Host "Memory: $before MB before the click, $high MB after it"
  # The program for Cohere and TinyASR starts for the first dictation, and then has its model. Without it, a large model must be in Moustache.
  $ears = Get-Ears | Select-Object -First 1
  $size = if ($ears) { [math]::Round($ears.PrivateMemorySize64 / 1MB) } else { 0 }
  Write-Host "The recognizer moustache-ears has $size MB"
  if ($size -lt 40 -and $high -lt $before + 300) { Save-Screen "no-models"; throw "A click on the bar loaded no model" }
  $app
}

$p = Start-Process $Installer -ArgumentList "/S" -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "The installer stopped with code $($p.ExitCode)" }

# The start with Windows: no main window, and the bar in the middle of the lower edge from the first moment.
$app = Start-Process $exe -ArgumentList "--background" -PassThru
$null = $app.Handle
Wait-Until 20 "the bar shows" { [Desk]::Find("Moustache bar") }
$area = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
$first = [Desk]::Find("Moustache bar")
Save-Screen "bar-first-moment"
Write-Host "Bar: $first, screen: $area"
if ([Desk]::Find("Moustache")) { throw "The main window opened at the start with Windows" }
if ([math]::Abs(($first[0] + $first[2]) / 2 - ($area.Left + $area.Width / 2)) -gt 12) { throw "The bar is not in the middle of the screen" }
if ($first[3] -gt $area.Bottom -or $first[3] -lt $area.Bottom - 40) { throw "The bar is not at the lower edge" }
Start-Sleep -Seconds 7
$later = [Desk]::Find("Moustache bar")
if ("$first" -ne "$later") { throw "The bar moved by itself from $first to $later" }
Write-Host "Yes: the bar stays in its place"

# A second start opens the window of the first copy.
Start-Process $exe
Wait-Until 10 "a second start opens the window" { [Desk]::Find("Moustache") }
Start-Sleep -Seconds 2
Skip-Setup
Save-Screen "window"
$window = [IntPtr](Get-Window).Current.NativeWindowHandle
$at = [Desk]::Find("Moustache")
if ([Desk]::TitleBar($window) -ne 0) { throw "The window has a title bar of Windows: $([Desk]::TitleBar($window)) points" }
$middle = [int](($at[0] + $at[2]) / 2)
if ([Desk]::Part($window, $middle, $at[1] + 20) -ne 2) { throw "The upper part does not move the window" }
if ([Desk]::Part($window, $middle, $at[1] + 1) -ne 12) { throw "The upper edge does not change the size" }
if ([Desk]::Part($window, $middle, $at[1] + 200) -ne 1) { throw "The content does not get the mouse" }
Write-Host "Yes: the window has no title bar, and it still moves"
# The mouse, because UI Automation does not test the place of a button.
[Desk]::Click($at[2] - 77, $at[1] + 17)
Wait-Until 5 "the button makes the window large" { [Desk]::IsLarge($window) }
Start-Sleep -Seconds 1
Save-Screen "window-large"
if (-not (Press "^Maximize$")) { throw "There is no button for the size" }
Wait-Until 5 "the button makes the window normal again" { -not [Desk]::IsLarge($window) }
if (-not (Press "^Minimize$")) { throw "There is no button that puts the window away" }
Wait-Until 5 "the button puts the window away" { [Desk]::IsSmall($window) }
Start-Process $exe
Wait-Until 10 "a second start brings the window back" { -not [Desk]::IsSmall($window) }
Start-Sleep -Seconds 1
if (-not (Press "^Close the window$")) { throw "There is no button that closes the window" }
Wait-Until 5 "the button closes the window" { -not [Desk]::Find("Moustache") }
Start-Sleep -Seconds 1
if ($app.HasExited) { throw "Moustache ended with its window, with code $($app.ExitCode)" }
Start-Process $exe
Wait-Until 10 "the window opens again" { [Desk]::Find("Moustache") }
if ([Desk]::TitleBar([IntPtr](Get-Window).Current.NativeWindowHandle) -ne 0) { throw "The title bar of Windows came back" }

if (-not (Test-Path $marker)) { throw "Moustache runs without its mark" }
Start-Process $exe -ArgumentList "--quit"
Wait-Until 20 "Moustache ends when it is asked" { $app.HasExited }
if ($app.ExitCode -ne 0) { throw "Moustache ended with code $($app.ExitCode)" }
if (Test-Path $marker) { throw "The mark stays after a normal end" }

# Somebody stops the program. The next start tells it, and Windows has no record of this.
$app = Start-Process $exe -PassThru
Start-Sleep -Seconds 4
Stop-Process -Id $app.Id
Start-Sleep -Seconds 1
$app = Start-Process $exe -PassThru
$null = $app.Handle
Wait-Until 20 "Moustache tells that it did not end in the normal way" { Test-Name "without its last steps" }
Save-Screen "not-ended"
Start-Process $exe -ArgumentList "--quit"
Wait-Until 20 "Moustache ends after the message" { $app.HasExited }

foreach ($round in 1, 2) {
  $app = Start-WithModels
  Start-Process $exe -ArgumentList "--quit"
  Wait-Until 60 "round ${round}: Moustache ends with its models loaded" { $app.HasExited }
  if ($app.ExitCode -ne 0) { throw "Round ${round}: Moustache ended with code $($app.ExitCode)" }
  Wait-Until 10 "round ${round}: the recognizer ends with Moustache" { -not (Get-Ears) }
  if (Test-Path $marker) { throw "Round ${round}: the mark stays after a normal end" }
}

$crashes = Get-Crashes
if ($crashes) { $crashes | ForEach-Object { Write-Host $_.Message }; throw "Windows recorded $($crashes.Count) crashes of Moustache" }
Write-Host "Yes: Windows recorded no crash"

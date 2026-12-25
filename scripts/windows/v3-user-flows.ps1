<#
.SYNOPSIS
  Does what a user does with the installed Moustache 3 on a real Windows desktop. Each release must pass it.
.DESCRIPTION
  The bar stands in its place from its first moment. Moustache loads its models for a dictation and ends without a crash.
  An update installs while the models are in the memory. Windows records no crash.
#>
param([Parameter(Mandatory = $true)][string]$Installer, [Parameter(Mandatory = $true)][string]$Pictures)
$ErrorActionPreference = "Stop"
$began = Get-Date
$dir = Join-Path $env:LOCALAPPDATA "Programs\Moustache 3"
$exe = "$dir\Moustache.exe"
New-Item -ItemType Directory -Force -Path $Pictures | Out-Null
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Text;
public static class Desk {
  public struct Rect { public int Left, Top, Right, Bottom; }
  public delegate bool Each(IntPtr window, IntPtr value);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr value);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr window, StringBuilder text, int size);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window, out Rect rect);
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern void mouse_event(uint flags, uint x, uint y, uint data, UIntPtr extra);
  public static int[] Find(string title) {
    int[] found = null;
    EnumWindows((w, v) => {
      var text = new StringBuilder(200); GetWindowTextW(w, text, 200); Rect r;
      if (text.ToString() == title && IsWindowVisible(w) && GetWindowRect(w, out r)) { found = new[] { r.Left, r.Top, r.Right, r.Bottom }; return false; }
      return true;
    }, IntPtr.Zero);
    return found;
  }
  public static void Click(int x, int y) {
    SetCursorPos(x, y); System.Threading.Thread.Sleep(200);
    mouse_event(2, 0, 0, 0, UIntPtr.Zero); System.Threading.Thread.Sleep(80); mouse_event(4, 0, 0, 0, UIntPtr.Zero);
  }
}
"@
function Save-Screen($name) {
  $area = [System.Windows.Forms.SystemInformation]::VirtualScreen
  $image = New-Object System.Drawing.Bitmap $area.Width, $area.Height
  [System.Drawing.Graphics]::FromImage($image).CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
  $image.Save("$Pictures\$name.png", [System.Drawing.Imaging.ImageFormat]::Png)
}
function Wait-Until($seconds, $what, [scriptblock]$test) {
  $end = (Get-Date).AddSeconds($seconds)
  while (-not (& $test)) {
    if ((Get-Date) -gt $end) { Save-Screen "failed"; throw "Not after $seconds seconds: $what" }
    Start-Sleep -Milliseconds 100
  }
  Write-Host "Yes: $what"
}
function Get-App { Get-Process Moustache -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$dir\*" } }
function Get-Megabytes($process) { $process.Refresh(); [math]::Round($process.PrivateMemorySize64 / 1MB) }
function Get-Crashes { @(Get-WinEvent -FilterHashtable @{ LogName = "Application"; ProviderName = "Application Error"; StartTime = $began } -ErrorAction SilentlyContinue | Where-Object { $_.Message -match "Moustache" }) }

# A click on the bar starts a dictation, so Moustache loads its models as it does for a user. The keyboard hook ignores
# simulated keys, and this computer has no microphone, so the dictation itself ends with a message.
function Start-WithModels {
  $app = Start-Process $exe -PassThru
  $null = $app.Handle
  Start-Sleep -Seconds 4
  $before = Get-Megabytes $app
  $bar = [Desk]::Find("Moustache bar")
  [Desk]::Click(($bar[0] + $bar[2]) / 2, ($bar[1] + $bar[3]) / 2)
  Start-Sleep -Milliseconds 700
  Save-Screen "after-the-click"
  $high = $before; $end = (Get-Date).AddSeconds(45)
  while ((Get-Date) -lt $end -and -not $app.HasExited -and $high -lt $before + 600) { Start-Sleep -Milliseconds 500; if (-not $app.HasExited) { $high = [math]::Max($high, (Get-Megabytes $app)) } }
  if ($app.HasExited) { throw "Moustache stopped with code $($app.ExitCode) while it loaded its models" }
  Write-Host "Memory: $before MB before the click, $high MB after it"
  if ($high -lt $before + 300) { Save-Screen "no-models"; throw "A click on the bar loaded no model" }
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
Start-Process $exe -ArgumentList "--quit"
Wait-Until 20 "Moustache ends when it is asked" { $app.HasExited }
if ($app.ExitCode -ne 0) { throw "Moustache ended with code $($app.ExitCode)" }

foreach ($round in 1, 2) {
  $app = Start-WithModels
  Start-Process $exe -ArgumentList "--quit"
  Wait-Until 60 "round ${round}: Moustache ends with its models loaded" { $app.HasExited }
  if ($app.ExitCode -ne 0) { throw "Round ${round}: Moustache ended with code $($app.ExitCode)" }
}

# The button "Install and restart": the installer starts, and Moustache ends in the normal way.
$app = Start-WithModels
$update = Start-Process $Installer -ArgumentList "/UPDATE" -PassThru
$null = $update.Handle
Start-Sleep -Seconds 2
Save-Screen "update"
Start-Process $exe -ArgumentList "--quit"
Wait-Until 60 "Moustache ends for the update" { $app.HasExited }
if ($app.ExitCode -ne 0) { throw "Moustache ended with code $($app.ExitCode) for the update" }
Wait-Until 90 "the update ends without a question" { $update.HasExited }
if ($update.ExitCode -ne 0) { throw "The update stopped with code $($update.ExitCode)" }
Wait-Until 20 "Moustache is back after the update" { Get-App }
Start-Sleep -Seconds 5
Start-Process $exe -ArgumentList "--quit"
Wait-Until 60 "the new copy ends" { -not (Get-App) }

$crashes = Get-Crashes
if ($crashes) { $crashes | ForEach-Object { Write-Host $_.Message }; throw "Windows recorded $($crashes.Count) crashes of Moustache" }
Write-Host "Yes: Windows recorded no crash"

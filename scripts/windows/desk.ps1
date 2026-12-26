# Helpers for the tests on a Windows desktop. Give $Pictures before you load this file.
$dir = Join-Path $env:LOCALAPPDATA "Programs\Moustache"
$exe = "$dir\Moustache.exe"
$key = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\com.moustache.app"
$marker = "$env:LOCALAPPDATA\com.moustache.desktop\data\running.txt"
New-Item -ItemType Directory -Force -Path $Pictures | Out-Null
Add-Type -AssemblyName System.Windows.Forms, System.Drawing, UIAutomationClient, UIAutomationTypes
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Text;
public static class Desk {
  public struct Rect { public int Left, Top, Right, Bottom; }
  public delegate bool Each(IntPtr window, IntPtr value);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr value);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr window, StringBuilder text, int size);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window, out Rect rect);
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr window, ref Spot spot);
  [DllImport("user32.dll")] static extern IntPtr SendMessageW(IntPtr window, uint message, IntPtr word, IntPtr place);
  [DllImport("user32.dll")] static extern bool IsZoomed(IntPtr window);
  [DllImport("user32.dll")] static extern bool IsIconic(IntPtr window);
  public struct Spot { public int X, Y; }
  // The height of the part above the content: 0 without a title bar.
  public static int TitleBar(IntPtr window) { Rect r; GetWindowRect(window, out r); var s = new Spot(); ClientToScreen(window, ref s); return s.Y - r.Top; }
  // The answer of the window for a place: 1 is the content, 2 moves the window, 12 changes its height.
  public static int Part(IntPtr window, int x, int y) { return (int)SendMessageW(window, 0x84, IntPtr.Zero, (IntPtr)((y << 16) | (x & 0xFFFF))); }
  public static bool IsLarge(IntPtr window) { return IsZoomed(window); }
  public static bool IsSmall(IntPtr window) { return IsIconic(window); }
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
function Get-Crashes { @(Get-WinEvent -FilterHashtable @{ LogName = "Application"; ProviderName = "Application Error"; StartTime = $began } -ErrorAction SilentlyContinue | Where-Object { $_.Message -match "Moustache" }) }

# The main window for a screen reader. The same names are on the screen.
function Get-Window {
  $name = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), "Moustache"
  [System.Windows.Automation.AutomationElement]::RootElement.FindFirst("Children", $name)
}
function Test-Name($pattern) {
  $window = Get-Window
  if (-not $window) { return $false }
  foreach ($one in $window.FindAll("Descendants", [System.Windows.Automation.Condition]::TrueCondition)) { if ($one.Current.Name -match $pattern) { return $true } }
  $false
}
function Press($pattern) {
  $window = Get-Window
  if (-not $window) { return $false }
  foreach ($one in $window.FindAll("Descendants", [System.Windows.Automation.Condition]::TrueCondition)) {
    $press = $null
    if ($one.Current.Name -match $pattern -and $one.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$press)) {
      Write-Host "Press: $($one.Current.Name)"
      $press.Invoke()
      return $true
    }
  }
  $false
}
# The first start shows the setup. The other pages come after it.
function Skip-Setup {
  foreach ($i in 1..12) {
    if (Test-Name "^Settings$") { Write-Host "Yes: the setup is complete"; return }
    $null = Press "^(Skip|Continue|Finish|Done|Later|Start using)"
    Start-Sleep -Seconds 1
  }
  Save-Screen "failed"
  throw "The setup does not end"
}

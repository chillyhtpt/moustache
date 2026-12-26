<#
.SYNOPSIS
  Puts the logo in the program file, so that Explorer and Task Manager show it. Blood 0.0.19 cannot add resources.
#>
param([Parameter(Mandatory = $true)][string]$Program, [Parameter(Mandatory = $true)][string]$Icon)
$ErrorActionPreference = "Stop"
Add-Type @"
using System; using System.ComponentModel; using System.Runtime.InteropServices;
public static class ProgramIcon {
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern IntPtr BeginUpdateResourceW(string file, bool deleteOld);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool UpdateResourceW(IntPtr update, IntPtr type, IntPtr name, ushort language, byte[] data, int size);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool EndUpdateResourceW(IntPtr update, bool discard);
  static void Check(bool good) { if (!good) throw new Win32Exception(Marshal.GetLastWin32Error()); }
  // An .ico file has 16 bytes for each picture: the last 4 are its place. A resource has the number of the picture there, in 2 bytes.
  public static int Put(string program, byte[] ico) {
    int count = BitConverter.ToUInt16(ico, 4);
    var group = new byte[6 + 14 * count];
    Array.Copy(ico, group, 6);
    IntPtr update = BeginUpdateResourceW(program, false);
    Check(update != IntPtr.Zero);
    for (int i = 0; i < count; i++) {
      int entry = 6 + 16 * i, size = BitConverter.ToInt32(ico, entry + 8), place = BitConverter.ToInt32(ico, entry + 12);
      var picture = new byte[size];
      Array.Copy(ico, place, picture, 0, size);
      Check(UpdateResourceW(update, (IntPtr)3, (IntPtr)(i + 1), 0, picture, size));
      Array.Copy(ico, entry, group, 6 + 14 * i, 12);
      BitConverter.GetBytes((ushort)(i + 1)).CopyTo(group, 6 + 14 * i + 12);
    }
    Check(UpdateResourceW(update, (IntPtr)14, (IntPtr)1, 0, group, group.Length));
    Check(EndUpdateResourceW(update, false));
    return count;
  }
}
"@
$count = [ProgramIcon]::Put((Resolve-Path $Program).Path, [IO.File]::ReadAllBytes((Resolve-Path $Icon).Path))
Add-Type -AssemblyName System.Drawing
if (-not [System.Drawing.Icon]::ExtractAssociatedIcon((Resolve-Path $Program).Path)) { throw "The program has no icon" }
Write-Host "$Program has its icon in $count sizes"

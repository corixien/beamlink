# Frischt nach einem Logo-Wechsel den Windows-Symbolcache für BeamLink auf und speichert
# zur Kontrolle das Symbol, das die Shell für die Startmenü-Verknüpfung anzeigt.
param([string]$Out = "$env:TEMP\beamlink-shell-icon.png")

Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class Shell {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  public struct Info {
    public IntPtr hIcon; public int iIcon; public uint attributes;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] public string name;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 80)] public string type;
  }
  [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
  public static extern IntPtr SHGetFileInfo(string path, uint attr, ref Info info, uint size, uint flags);
  [DllImport("shell32.dll")]
  public static extern void SHChangeNotify(int eventId, uint flags, IntPtr a, IntPtr b);
}
'@

$exe = "$env:LOCALAPPDATA\BeamLink\beamlink.exe"
$links = @(
  "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\BeamLink.lnk",
  "$([Environment]::GetFolderPath('Desktop'))\BeamLink.lnk"
)

# Verknüpfungen neu schreiben, mit ausdrücklichem Symbol aus der neuen EXE.
$wsh = New-Object -ComObject WScript.Shell
foreach ($path in $links) {
  if (Test-Path $path) {
    $link = $wsh.CreateShortcut($path)
    $link.IconLocation = "$exe,0"
    $link.Save()
  }
}

# Shell informieren: Symbole neu laden.
& "$env:SystemRoot\System32\ie4uinit.exe" -show
[Shell]::SHChangeNotify(0x08000000, 0, [IntPtr]::Zero, [IntPtr]::Zero)
Start-Sleep -Seconds 3

$info = New-Object Shell+Info
[void][Shell]::SHGetFileInfo($links[0], 0, [ref]$info, [Runtime.InteropServices.Marshal]::SizeOf($info), 0x100)
[System.Drawing.Icon]::FromHandle($info.hIcon).ToBitmap().Save($Out)
Write-Output "Gespeichert: $Out"

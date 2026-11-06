# Dev helper: launch an exe, wait, then save a PNG of every visible top-level window it owns using PrintWindow
# (PW_RENDERFULLCONTENT), so nothing on your real desktop needs to be moved or minimized.
#   pwsh tools\capture.ps1 -Exe target\debug\corral.exe -ProgramArgs '--config','C:\x\config.json' -OutDir out -Wait 4
# The launched process is stopped afterwards unless -Keep is given.
param(
    [Parameter(Mandatory)][string]$Exe,
    [string[]]$ProgramArgs = @(),
    [Parameter(Mandatory)][string]$OutDir,
    [int]$Wait = 3,
    [switch]$Keep
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class Cap {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    public static List<IntPtr> ForProcess(uint pid) {
        var l = new List<IntPtr>();
        EnumWindows((h, x) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) l.Add(h); return true; }, IntPtr.Zero);
        return l;
    }
}
'@
# physical pixels from here on (otherwise a DPI-unaware host sees scaled coordinates and crops the images)
Add-Type -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(System.IntPtr c);' -Name Dpi -Namespace CapNative
[CapNative.Dpi]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null

New-Item -ItemType Directory -Force $OutDir | Out-Null
$p = Start-Process $Exe -ArgumentList $ProgramArgs -PassThru
Start-Sleep $Wait
if ($p.HasExited) { throw "process exited early with code $($p.ExitCode)" }
$i = 0
foreach ($h in [Cap]::ForProcess([uint32]$p.Id)) {
    $r = New-Object Cap+RECT; [Cap]::GetWindowRect($h, [ref]$r) | Out-Null
    $w = $r.R - $r.L; $ht = $r.B - $r.T
    if ($w -le 0 -or $ht -le 0) { continue }
    $bmp = New-Object System.Drawing.Bitmap $w, $ht
    $g = [System.Drawing.Graphics]::FromImage($bmp); $dc = $g.GetHdc()
    [Cap]::PrintWindow($h, $dc, 2) | Out-Null
    $g.ReleaseHdc($dc)
    $name = Join-Path $OutDir "window$i.png"
    $bmp.Save($name, [System.Drawing.Imaging.ImageFormat]::Png)
    "{0}  {1}x{2} at {3},{4}" -f $name, $w, $ht, $r.L, $r.T
    $i++
}
if ($i -eq 0) { 'no visible windows found' }
if (-not $Keep) { Stop-Process $p -Force -ErrorAction SilentlyContinue }

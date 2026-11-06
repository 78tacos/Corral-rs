# Dev helper: show a window ON TOP of everything (not activated) for a few seconds, photograph the REAL screen
# region it covers (so acrylic blur and alpha are what the user would actually see), then click an empty spot inside
# it to check the window receives mouse input there. The test program reports a click by changing its title.
param(
    [Parameter(Mandatory)][string]$Exe,
    [string[]]$ProgramArgs = @(),
    [Parameter(Mandatory)][string]$OutFile,
    [int]$ClickDx = 380, [int]$ClickDy = 40,      # empty spot, as an offset from the window's top-left (physical px)
    [int]$Wait = 3
)
$ErrorActionPreference = 'Stop'
Add-Type @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class Scr {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int n);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
    [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, UIntPtr e);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    public static IntPtr First(uint pid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h, x) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) { found = h; return false; } return true; }, IntPtr.Zero);
        return found;
    }
    public static string Title(IntPtr h) { var sb = new StringBuilder(256); GetWindowText(h, sb, 256); return sb.ToString(); }
}
'@
# physical pixels from here on (must happen before any window API is used)
[Scr]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
Add-Type -AssemblyName System.Drawing

$p = Start-Process $Exe -ArgumentList $ProgramArgs -PassThru
try {
    Start-Sleep $Wait
    $h = [Scr]::First([uint32]$p.Id)
    if ($h -eq [IntPtr]::Zero) { throw 'no visible window' }
    $r = New-Object Scr+RECT; [Scr]::GetWindowRect($h, [ref]$r) | Out-Null
    $w = $r.R - $r.L; $ht = $r.B - $r.T
    "window: ${w}x${ht} at $($r.L),$($r.T)"

    $bmp = New-Object System.Drawing.Bitmap $w, $ht
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size)
    $bmp.Save($OutFile, [System.Drawing.Imaging.ImageFormat]::Png)
    "real-screen capture: $OutFile"

    $before = [Scr]::Title($h)
    $orig = New-Object Scr+POINT; [Scr]::GetCursorPos([ref]$orig) | Out-Null
    [Scr]::SetCursorPos($r.L + $ClickDx, $r.T + $ClickDy) | Out-Null
    Start-Sleep -Milliseconds 150
    [Scr]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); [Scr]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
    Start-Sleep -Milliseconds 400
    [Scr]::SetCursorPos($orig.X, $orig.Y) | Out-Null
    $after = [Scr]::Title($h)
    "title before click: '$before'   after click on an empty spot: '$after'   => window received the click: $($before -ne $after)"
}
finally { Stop-Process $p -Force -ErrorAction SilentlyContinue }

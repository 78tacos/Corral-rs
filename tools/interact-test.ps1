# Dev helper: drives the app on the REAL desktop with synthetic mouse input and checks the results.
#   roll up / unroll (title double-click), move (title drag), resize (corner drag),
#   moving an item between fences (OLE drag and drop), and that the right-click menu opens.
# Results come from window rectangles and from the config the app saves on exit.
#
# SIDE EFFECTS: minimizes your windows (restores them at the end), moves and clicks the mouse for about a
# minute, quits your running Corral and starts it again afterwards. Don't use the PC while it runs.
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$WorkDir)
$ErrorActionPreference = 'Stop'

Add-Type @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class In {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int n);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder sb, int n);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, UIntPtr e);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")] public static extern uint GetDpiForSystem();
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }

    public static Dictionary<string, IntPtr> Fences(uint pid) {
        var d = new Dictionary<string, IntPtr>();
        EnumWindows((h, x) => { uint p; GetWindowThreadProcessId(h, out p); if (p != pid || !IsWindowVisible(h)) return true;
            var c = new StringBuilder(64); GetClassName(h, c, 64); if (c.ToString() != "CorralFence") return true;
            var t = new StringBuilder(128); GetWindowText(h, t, 128); d[t.ToString()] = h; return true; }, IntPtr.Zero);
        return d;
    }
    public static bool HasMenu(uint pid) {
        bool found = false;
        EnumWindows((h, x) => { uint p; GetWindowThreadProcessId(h, out p); if (p != pid || !IsWindowVisible(h)) return true;
            var c = new StringBuilder(64); GetClassName(h, c, 64); if (c.ToString() == "#32768") found = true; return true; }, IntPtr.Zero);
        return found;
    }
    public static bool HasClass(uint pid, string cls) {
        bool found = false;
        EnumWindows((h, x) => { uint p; GetWindowThreadProcessId(h, out p); if (p != pid || !IsWindowVisible(h)) return true;
            var c = new StringBuilder(64); GetClassName(h, c, 64); if (c.ToString() == cls) found = true; return true; }, IntPtr.Zero);
        return found;
    }
    public static void Key(byte vk) { keybd_event(vk, 0, 0, UIntPtr.Zero); keybd_event(vk, 0, 2, UIntPtr.Zero); }
    public static int[] Rect(IntPtr h) { RECT r; GetWindowRect(h, out r); return new[] { r.L, r.T, r.R - r.L, r.B - r.T }; }
    public static void Down() { mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero); }
    public static void Up() { mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero); }
    public static void RDown() { mouse_event(0x0008, 0, 0, 0, UIntPtr.Zero); }
    public static void RUp() { mouse_event(0x0010, 0, 0, 0, UIntPtr.Zero); }
}
'@
[In]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
Add-Type -AssemblyName System.Windows.Forms
$scale = [In]::GetDpiForSystem() / 96.0

function MoveTo($x, $y) { [In]::SetCursorPos([int]$x, [int]$y) | Out-Null; Start-Sleep -Milliseconds 120 }
function Click($x, $y) { MoveTo $x $y; [In]::Down(); Start-Sleep -Milliseconds 40; [In]::Up(); Start-Sleep -Milliseconds 200 }
function DoubleClick($x, $y) { MoveTo $x $y; [In]::Down(); [In]::Up(); Start-Sleep -Milliseconds 60; [In]::Down(); [In]::Up(); Start-Sleep -Milliseconds 400 }
function Drag($x1, $y1, $x2, $y2, $steps = 14) {
    MoveTo $x1 $y1; [In]::Down(); Start-Sleep -Milliseconds 120
    for ($i = 1; $i -le $steps; $i++) { [In]::SetCursorPos([int]($x1 + ($x2 - $x1) * $i / $steps), [int]($y1 + ($y2 - $y1) * $i / $steps)) | Out-Null; Start-Sleep -Milliseconds 30 }
    Start-Sleep -Milliseconds 200; [In]::Up(); Start-Sleep -Milliseconds 500
}
$fail = 0
function Check($name, $ok, $detail = '') { if (-not $ok) { $script:fail++ }; '{0,-64} {1}{2}' -f $name, $(if ($ok) { 'PASS' } else { 'FAIL' }), $(if (-not $ok -and $detail) { "  -> $detail" } else { '' }) }
function Rect-Of($app, $title) { $f = [In]::Fences([uint32]$app.Id); if ($f.ContainsKey($title)) { [In]::Rect($f[$title]) } else { $null } }

# ---- set-up -------------------------------------------------------------------------------------------------
if (Test-Path $WorkDir) { [System.IO.Directory]::Delete($WorkDir, $true) }
New-Item -ItemType Directory -Force $WorkDir | Out-Null
$cfg = Join-Path $WorkDir 'config.json'
$win = $env:WINDIR
function F($t, $x, $y, $w, $h, $items) { [ordered]@{ Title = $t; X = $x; Y = $y; Width = $w; Height = $h; RolledUp = $false; IconSize = 48; Items = @($items) } }
[ordered]@{ SnapToEdges = $false; Fences = @(
    (F 'A' 300 200 440 270 @("$win\notepad.exe", "$win\System32\calc.exe", "$win\System32\mspaint.exe")),
    (F 'B' 900 200 440 270 @())) } | ConvertTo-Json -Depth 6 | Set-Content $cfg -Encoding utf8

function Quit-Corral {
    $running = Get-Process Corral -ErrorAction SilentlyContinue
    if (-not $running) { return $null }
    $path = $running[0].Path
    for ($i = 0; $i -lt 10 -and (Get-Process Corral -ErrorAction SilentlyContinue); $i++) {
        Start-Process $path -ArgumentList '--quit' -Wait
        foreach ($p in $running) { $null = $p.WaitForExit(1500) }
    }
    if (Get-Process Corral -ErrorAction SilentlyContinue) { throw 'a running Corral did not quit gracefully' }
    $path
}

$installed = Quit-Corral
$shell = New-Object -ComObject Shell.Application
$orig = [System.Windows.Forms.Cursor]::Position
$app = $null
try {
    $app = Start-Process $Exe -ArgumentList '--config', "`"$cfg`"" -PassThru
    # wait (up to 12 s) for both fences to appear rather than guessing how long start-up takes
    for ($i = 0; $i -lt 48 -and -not $app.HasExited -and [In]::Fences([uint32]$app.Id).Count -lt 2; $i++) { Start-Sleep -Milliseconds 250 }
    if ($app.HasExited) { throw "the app exited during start-up (exit code $($app.ExitCode))" }
    if ([In]::Fences([uint32]$app.Id).Count -lt 2) { throw 'the fences did not appear within 12 seconds' }
    $shell.MinimizeAll(); Start-Sleep -Milliseconds 900

    $a = Rect-Of $app 'A'; $b = Rect-Of $app 'B'
    Check 'both fences are on screen' ($a -and $b) "A=$a B=$b"
    "   A starts at $($a -join ',')   B at $($b -join ',')   (scale $scale)"
    $titleY = [int](12 * $scale)

    # ---- roll up / unroll ----------------------------------------------------------------------------------
    DoubleClick ($a[0] + $a[2] / 2) ($a[1] + $titleY)
    MoveTo 20 20; Start-Sleep -Milliseconds 800                 # leave the fence so it doesn't peek open
    $r = Rect-Of $app 'A'
    Check 'title double-click rolls the fence up' ($r[3] -lt 80 * $scale) "height now $($r[3])"
    DoubleClick ($r[0] + $r[2] / 2) ($r[1] + $titleY)
    MoveTo 20 20; Start-Sleep -Milliseconds 800
    $r = Rect-Of $app 'A'
    Check 'double-clicking again unrolls it to its full height' ([math]::Abs($r[3] - $a[3]) -le 2) "height $($r[3]) vs $($a[3])"

    # ---- move ----------------------------------------------------------------------------------------------
    $a = Rect-Of $app 'A'
    Drag ($a[0] + $a[2] / 2) ($a[1] + $titleY) ($a[0] + $a[2] / 2 + 40) ($a[1] + $titleY + 120)
    $r = Rect-Of $app 'A'
    Check 'dragging the title moves the fence' ([math]::Abs(($r[0] - $a[0]) - 40) -le 3 -and [math]::Abs(($r[1] - $a[1]) - 120) -le 3) "moved by $($r[0]-$a[0]),$($r[1]-$a[1])"
    Check '...and the size is unchanged' ($r[2] -eq $a[2] -and $r[3] -eq $a[3])

    # ---- resize --------------------------------------------------------------------------------------------
    $a = Rect-Of $app 'A'
    Drag ($a[0] + $a[2] - 4) ($a[1] + $a[3] - 4) ($a[0] + $a[2] + 56) ($a[1] + $a[3] + 36)
    $r = Rect-Of $app 'A'
    Check 'dragging the bottom-right corner resizes the fence' ([math]::Abs(($r[2] - $a[2]) - 60) -le 4 -and [math]::Abs(($r[3] - $a[3]) - 40) -le 4) "grew by $($r[2]-$a[2]),$($r[3]-$a[3])"
    Check '...and the top-left did not move' ($r[0] -eq $a[0] -and $r[1] -eq $a[1])

    # ---- a context menu opens ------------------------------------------------------------------------------
    $a = Rect-Of $app 'A'
    MoveTo ($a[0] + $a[2] - 30) ($a[1] + $a[3] - 40)
    [In]::RDown(); Start-Sleep -Milliseconds 40; [In]::RUp(); Start-Sleep -Milliseconds 600
    Check 'right-clicking a fence opens a menu' ([In]::HasMenu([uint32]$app.Id))
    [In]::keybd_event(0x1B, 0, 0, [UIntPtr]::Zero); [In]::keybd_event(0x1B, 0, 2, [UIntPtr]::Zero); Start-Sleep -Milliseconds 500
    Check '...and Escape closes it' (-not [In]::HasMenu([uint32]$app.Id))

    # ---- rename through the menu and the dialog (keystrokes only after each window is confirmed on screen) ------
    $a = Rect-Of $app 'A'
    MoveTo ($a[0] + $a[2] - 30) ($a[1] + $a[3] - 40)
    [In]::RDown(); Start-Sleep -Milliseconds 40; [In]::RUp(); Start-Sleep -Milliseconds 600
    if ([In]::HasMenu([uint32]$app.Id)) {
        [In]::Key(0x28); Start-Sleep -Milliseconds 150          # Down: first item is "Rename..."
        [In]::Key(0x0D); Start-Sleep -Milliseconds 800          # Enter
        $dlg = [In]::HasClass([uint32]$app.Id, 'CorralInputDialog')
        Check 'choosing Rename... opens the rename dialog' $dlg
        if ($dlg) {
            foreach ($k in 0x5A, 0x45, 0x44) { [In]::Key($k); Start-Sleep -Milliseconds 80 }   # Z E D (replaces the selected text)
            [In]::Key(0x0D); Start-Sleep -Milliseconds 700
            Check '...typing a name and pressing Enter renames the fence' ($null -ne (Rect-Of $app 'zed') -and $null -eq (Rect-Of $app 'A')) 'no fence titled zed'
            Check '...and the dialog is gone' (-not [In]::HasClass([uint32]$app.Id, 'CorralInputDialog'))
        }
    } else { Check 'the menu opened for the rename test' $false }

    # ---- move an item from A to B (OLE drag and drop) -------------------------------------------------------
    $a = Rect-Of $app 'zed'; $b = Rect-Of $app 'B'
    $item0x = $a[0] + [int](8 * $scale / 1.5) + [int](64 * $scale / 1.5 * 1.0) + 8; $item0y = $a[1] + [int](47 * $scale / 1.5) + [int](40 * $scale / 1.5)
    # (no separate click first: a second press within the double-click time would be read as a double-click and open the item)
    Drag $item0x $item0y ($b[0] + $b[2] / 2) ($b[1] + $b[3] / 2 + 20) 20
    Start-Sleep -Milliseconds 600
}
finally {
    [System.Windows.Forms.Cursor]::Position = $orig
    try { $shell.UndoMinimizeALL() } catch {}
    if ($app -and -not $app.HasExited) { Start-Process $Exe -ArgumentList '--quit' -Wait; $null = $app.WaitForExit(8000) }
    Get-Process Corral -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Exe } | Stop-Process -Force -ErrorAction SilentlyContinue
    if ($installed -and -not (Get-Process Corral -ErrorAction SilentlyContinue)) { Start-Process $installed }
}

# ---- what the app saved ---------------------------------------------------------------------------------------
try {
    $saved = Get-Content $cfg -Raw | ConvertFrom-Json
    $fa = $saved.Fences | Where-Object Title -eq 'zed'; $fb = $saved.Fences | Where-Object Title -eq 'B'
    "   saved A: $($fa.X),$($fa.Y) $($fa.Width)x$($fa.Height) items=$(@($fa.Items).Count)   B: items=$(@($fb.Items).Count)"
    Check 'saved config remembers the moved/resized position' ($fa.X -gt 300 -and $fa.Y -gt 200 -and $fa.Width -gt 440 -and $fa.Height -gt 270)
    Check 'dragging an item between fences moves it: A has 2 items' (@($fa.Items).Count -eq 2) "A=$(@($fa.Items).Count)"
    Check '...and B now has 1' (@($fb.Items).Count -eq 1) "B=$(@($fb.Items).Count)"
    Check '...and it is the notepad shortcut target' ((@($fb.Items) -join '') -like '*notepad.exe')
}
catch { Check 'config could be read after exit' $false $_.Exception.Message }
$log = Join-Path $WorkDir 'corral.log'
if (Test-Path $log) { '--- corral.log ---'; Get-Content $log | Select-Object -First 12 }
if ($fail -eq 0) { 'ALL PASSED' } else { "$fail FAILED"; exit 1 }

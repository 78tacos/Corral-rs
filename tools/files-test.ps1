# Dev helper: checks, with REAL Explorer drags, that files dragged from the desktop into a fence are moved into
# Corral's own folder, and that they can be dragged back out (to the desktop or to another fence).
#   pwsh tools\files-test.ps1 -Exe target\release\corral.exe -WorkDir out\files-test
#
# It creates a few throwaway files named corral-livetest-* on your real desktop and removes them (and anything
# derived from them) when it ends. Corral's own folder for the run is <WorkDir>\Files, not your real one.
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
    public static int[] Rect(IntPtr h) { RECT r; GetWindowRect(h, out r); return new[] { r.L, r.T, r.R - r.L, r.B - r.T }; }
    public static void Down() { mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero); }
    public static void Up() { mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero); }
    public static void RDown() { mouse_event(0x0008, 0, 0, 0, UIntPtr.Zero); }
    public static void RUp() { mouse_event(0x0010, 0, 0, 0, UIntPtr.Zero); }
    public static void Key(byte vk) { keybd_event(vk, 0, 0, UIntPtr.Zero); keybd_event(vk, 0, 2, UIntPtr.Zero); }
    public static void CtrlDown() { keybd_event(0x11, 0, 0, UIntPtr.Zero); }
    public static void CtrlUp() { keybd_event(0x11, 0, 2, UIntPtr.Zero); }
}
'@
[In]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$scale = [In]::GetDpiForSystem() / 96.0

function MoveTo($x, $y) { [In]::SetCursorPos([int]$x, [int]$y) | Out-Null; Start-Sleep -Milliseconds 120 }
function Drag($x1, $y1, $x2, $y2, [switch]$Ctrl, $steps = 18) {
    MoveTo $x1 $y1; [In]::Down(); Start-Sleep -Milliseconds 150
    if ($Ctrl) { [In]::CtrlDown() }
    for ($i = 1; $i -le $steps; $i++) { [In]::SetCursorPos([int]($x1 + ($x2 - $x1) * $i / $steps), [int]($y1 + ($y2 - $y1) * $i / $steps)) | Out-Null; Start-Sleep -Milliseconds 40 }
    Start-Sleep -Milliseconds 400; [In]::Up()
    if ($Ctrl) { [In]::CtrlUp() }
    Start-Sleep -Milliseconds 1200
}
$fail = 0
function Check($name, $ok, $detail = '') { if (-not $ok) { $script:fail++ }; '{0,-70} {1}{2}' -f $name, $(if ($ok) { 'PASS' } else { 'FAIL' }), $(if (-not $ok -and $detail) { "  -> $detail" } else { '' }) }
function Rect-Of($app, $title) { $f = [In]::Fences([uint32]$app.Id); if ($f.ContainsKey($title)) { [In]::Rect($f[$title]) } else { $null } }

# Centre (physical px) of a desktop icon whose label starts with $prefix, or $null.
function Desktop-Icon($prefix) {
    $root = [System.Windows.Automation.AutomationElement]::RootElement
    $cond = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::ControlTypeProperty), ([System.Windows.Automation.ControlType]::ListItem)
    foreach ($top in $root.FindAll([System.Windows.Automation.TreeScope]::Children, [System.Windows.Automation.Condition]::TrueCondition)) {
        $cls = $top.Current.ClassName
        if ($cls -ne 'Progman' -and $cls -ne 'WorkerW') { continue }
        foreach ($item in $top.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)) {
            if ($item.Current.Name -like "$prefix*") {
                $r = $item.Current.BoundingRectangle
                if (-not $r.IsEmpty) { return @([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2)) }
            }
        }
    }
    $null
}
function Wait-Icon($prefix, $gone = $false) {
    for ($i = 0; $i -lt 40; $i++) {
        $p = Desktop-Icon $prefix
        if ((-not $gone -and $p) -or ($gone -and -not $p)) { return $p }
        Start-Sleep -Milliseconds 250
    }
    $null
}
# Centre of item number $n (0-based) in a fence with 48px icons.
function Item-Pos($rect, $n) { @([int]($rect[0] + (48 + 86 * $n) * $scale), [int]($rect[1] + 78 * $scale)) }

# ---- set-up -------------------------------------------------------------------------------------------------
if (Test-Path $WorkDir) { [System.IO.Directory]::Delete($WorkDir, $true) }
New-Item -ItemType Directory -Force $WorkDir | Out-Null
$cfg = Join-Path $WorkDir 'config.json'
$files = Join-Path $WorkDir 'Files'
$desktop = [Environment]::GetFolderPath('Desktop')
$prim = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$fx = $prim.Left + [int]($prim.Width * 0.30); $fy = $prim.Top + [int]($prim.Height * 0.20)
function F($t, $x, $y, $items) { [ordered]@{ Title = $t; X = $x; Y = $y; Width = [int](440 * $scale); Height = [int](270 * $scale); RolledUp = $false; IconSize = 48; Items = @($items) } }
[ordered]@{ SnapToEdges = $false; Fences = @((F 'A' $fx $fy @()), (F 'B' ($fx + [int](520 * $scale)) $fy @())) } | ConvertTo-Json -Depth 6 | Set-Content $cfg -Encoding utf8

function Remove-Any($p) {
    try {
        if (Test-Path -LiteralPath $p -PathType Container) { [System.IO.Directory]::Delete($p, $true) }
        elseif (Test-Path -LiteralPath $p) { [System.IO.File]::Delete($p) }
    } catch {}
}
# the test files, and any numbered copies Explorer or Corral made of them
function Clean-Desktop {
    Get-ChildItem -LiteralPath $desktop -Filter 'corral-livetest-*' -Force -ErrorAction SilentlyContinue | ForEach-Object { Remove-Any $_.FullName }
}
Clean-Desktop
Set-Content (Join-Path $desktop 'corral-livetest-a.txt') 'AAA'
Set-Content (Join-Path $desktop 'corral-livetest-b.txt') 'BBB'
Set-Content (Join-Path $desktop 'corral-livetest-c.txt') 'CCC'
New-Item -ItemType Directory (Join-Path $desktop 'corral-livetest-dir') | Out-Null
Set-Content (Join-Path $desktop 'corral-livetest-dir\inside.txt') 'IN'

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
    for ($i = 0; $i -lt 48 -and -not $app.HasExited -and [In]::Fences([uint32]$app.Id).Count -lt 2; $i++) { Start-Sleep -Milliseconds 250 }
    if ($app.HasExited) { throw "the app exited during start-up (exit code $($app.ExitCode))" }
    if ([In]::Fences([uint32]$app.Id).Count -lt 2) { throw 'the fences did not appear within 12 seconds' }
    $shell.MinimizeAll(); Start-Sleep -Milliseconds 900

    $a = Rect-Of $app 'A'; $b = Rect-Of $app 'B'
    "   fence A at $($a -join ','), B at $($b -join ','), scale $scale, desktop $desktop"
    $aCentre = @([int]($a[0] + $a[2] / 2), [int]($a[1] + $a[3] / 2))
    $bCentre = @([int]($b[0] + $b[2] / 2), [int]($b[1] + $b[3] / 2))

    # ---- move a file in --------------------------------------------------------------------------------------
    $icon = Wait-Icon 'corral-livetest-a'
    Check 'the test file shows on the desktop' ($null -ne $icon)
    if ($icon) { Drag $icon[0] $icon[1] $aCentre[0] $aCentre[1] }
    Check 'dragging a desktop file into a fence removes it from the desktop' (-not (Test-Path (Join-Path $desktop 'corral-livetest-a.txt')))
    Check '...and it is now in Corral''s own folder' ((Test-Path (Join-Path $files 'corral-livetest-a.txt')) -and ((Get-Content (Join-Path $files 'corral-livetest-a.txt')) -eq 'AAA'))

    # ---- move a folder in ------------------------------------------------------------------------------------
    $icon = Wait-Icon 'corral-livetest-dir'
    if ($icon) { Drag $icon[0] $icon[1] $aCentre[0] $aCentre[1] }
    Check 'a desktop folder is moved in with its contents' ((-not (Test-Path (Join-Path $desktop 'corral-livetest-dir'))) -and ((Get-Content (Join-Path $files 'corral-livetest-dir\inside.txt')) -eq 'IN'))

    # ---- Ctrl = copy -----------------------------------------------------------------------------------------
    $icon = Wait-Icon 'corral-livetest-c'
    if ($icon) { Drag $icon[0] $icon[1] $aCentre[0] $aCentre[1] -Ctrl }
    Check 'Ctrl + drag copies in and leaves the original on the desktop' ((Test-Path (Join-Path $desktop 'corral-livetest-c.txt')) -and (Test-Path (Join-Path $files 'corral-livetest-c.txt')))

    # ---- between fences --------------------------------------------------------------------------------------
    $before = @(Get-ChildItem $files -Force | ForEach-Object Name | Sort-Object)
    $first = Item-Pos $a 0
    Drag $first[0] $first[1] $bCentre[0] $bCentre[1]
    $after = @(Get-ChildItem $files -Force | ForEach-Object Name | Sort-Object)
    Check 'moving an item to another fence leaves the stored files alone' (($before -join '|') -eq ($after -join '|')) "$($before -join ',') vs $($after -join ',')"

    # ---- back to the desktop ---------------------------------------------------------------------------------
    # the dragged item is now first in B; drop it on an empty part of the desktop (right of the fences)
    $b = Rect-Of $app 'B'
    $item = Item-Pos $b 0
    $spot = @([int]($prim.Left + $prim.Width * 0.85), [int]($prim.Top + $prim.Height * 0.55))
    Drag $item[0] $item[1] $spot[0] $spot[1]
    $backOnDesktop = @(Get-ChildItem $desktop -Filter 'corral-livetest-*' -Force | ForEach-Object Name)
    $leftStore = @(Get-ChildItem $files -Force | ForEach-Object Name)
    $movedName = $before | Where-Object { $leftStore -notcontains $_ } | Select-Object -First 1
    Check 'dragging an item out onto the desktop moves it back there' ($null -ne $movedName -and ($backOnDesktop -contains $movedName)) "gone from store: $movedName; desktop has: $($backOnDesktop -join ', ')"

    # ---- "Move back to desktop" from the item menu -----------------------------------------------------------
    # item 0 in A is the stored folder; its menu's last entry is "Move back to desktop" (Up from nothing = last)
    $a = Rect-Of $app 'A'
    $item = Item-Pos $a 0
    MoveTo ($item[0] - 6) ($item[1] - 6); Start-Sleep -Milliseconds 400; MoveTo $item[0] $item[1]; Start-Sleep -Milliseconds 400
    [In]::RDown(); Start-Sleep -Milliseconds 40; [In]::RUp(); Start-Sleep -Milliseconds 700
    [In]::Key(0x26); Start-Sleep -Milliseconds 200; [In]::Key(0x0D); Start-Sleep -Milliseconds 1200
    Check '"Move back to desktop" puts the stored folder on the desktop' ((Test-Path (Join-Path $desktop 'corral-livetest-dir\inside.txt')) -and (-not (Test-Path (Join-Path $files 'corral-livetest-dir'))))
}
finally {
    [System.Windows.Forms.Cursor]::Position = $orig
    try { $shell.UndoMinimizeAll() } catch {}
    if ($app -and -not $app.HasExited) {
        for ($i = 0; $i -lt 10 -and -not $app.HasExited; $i++) { Start-Process $Exe -ArgumentList '--quit' -Wait; $null = $app.WaitForExit(1500) }
        if (-not $app.HasExited) { $app.Kill() }
    }
    Start-Sleep -Milliseconds 500
}

# ---- what Corral saved on exit ---------------------------------------------------------------------------------
$saved = Get-Content $cfg -Raw | ConvertFrom-Json
$aItems = @(($saved.Fences | Where-Object Title -eq 'A').Items)
$bItems = @(($saved.Fences | Where-Object Title -eq 'B').Items)
"   saved: A = [$($aItems -join '; ')]   B = [$($bItems -join '; ')]"
Check 'the saved fences point at the stored copies, not the desktop' (($aItems + $bItems | Where-Object { $_ -like "$desktop*" }).Count -eq 0)
Check 'the items that went back to the desktop are no longer in any fence' (@($aItems + $bItems).Count -eq 1) "$(@($aItems + $bItems).Count) items remain"

# ---- clean up --------------------------------------------------------------------------------------------------
Clean-Desktop
if ($installed) { Start-Process $installed }
''
if ($fail -eq 0) { 'ALL CHECKS PASSED' } else { "$fail CHECK(S) FAILED"; exit 1 }

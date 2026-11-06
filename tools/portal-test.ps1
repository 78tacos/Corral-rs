# Dev helper: a folder portal must follow its folder live. Starts the app with one portal fence on a temp folder,
# captures it, adds files to the folder, captures again and checks the picture changed (and shows the new names).
# Also checks Windows registered a tray icon for the exe. Quits any running Corral first and restarts it after.
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$WorkDir)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(System.IntPtr c);' -Name Dpi -Namespace PortalNative
[PortalNative.Dpi]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
Add-Type @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class Pt {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    public static IntPtr First(uint pid) { IntPtr f = IntPtr.Zero; EnumWindows((h, x) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) { f = h; return false; } return true; }, IntPtr.Zero); return f; }
}
'@
function Shot($h, $file) {
    $r = New-Object Pt+RECT; [Pt]::GetWindowRect($h, [ref]$r) | Out-Null
    $bmp = New-Object System.Drawing.Bitmap ($r.R - $r.L), ($r.B - $r.T)
    $g = [System.Drawing.Graphics]::FromImage($bmp); $dc = $g.GetHdc(); [Pt]::PrintWindow($h, $dc, 2) | Out-Null; $g.ReleaseHdc($dc)
    $bmp.Save($file, [System.Drawing.Imaging.ImageFormat]::Png)
}
$fail = 0
function Check($n, $ok, $d = '') { if (-not $ok) { $script:fail++ }; '{0,-60} {1}{2}' -f $n, $(if ($ok) { 'PASS' } else { 'FAIL' }), $(if (-not $ok -and $d) { "  -> $d" } else { '' }) }

if (Test-Path $WorkDir) { [System.IO.Directory]::Delete($WorkDir, $true) }
$folder = Join-Path $WorkDir 'watched'; New-Item -ItemType Directory -Force $folder | Out-Null
'x' | Set-Content (Join-Path $folder 'alpha.txt')
$cfg = Join-Path $WorkDir 'config.json'
[ordered]@{ Fences = @([ordered]@{ Title = 'Portal'; X = 300; Y = 200; Width = 440; Height = 270; IconSize = 48; PortalPath = $folder; Items = @() }) } | ConvertTo-Json -Depth 5 | Set-Content $cfg -Encoding utf8

$running = Get-Process Corral -ErrorAction SilentlyContinue
$installed = if ($running) { $running[0].Path }
for ($i = 0; $i -lt 10 -and (Get-Process Corral -ErrorAction SilentlyContinue); $i++) { if ($installed) { Start-Process $installed -ArgumentList '--quit' -Wait }; Start-Sleep -Milliseconds 700 }
$app = $null
try {
    $app = Start-Process $Exe -ArgumentList '--config', "`"$cfg`"" -PassThru
    Start-Sleep 3
    $h = [Pt]::First([uint32]$app.Id)
    Check 'the portal fence is on screen' ($h -ne [IntPtr]::Zero)
    Shot $h (Join-Path $WorkDir 'before.png')

    'y' | Set-Content (Join-Path $folder 'bravo.txt'); 'z' | Set-Content (Join-Path $folder 'charlie.txt')
    New-Item -ItemType Directory (Join-Path $folder 'A sub folder') | Out-Null
    Start-Sleep -Milliseconds 1800                                  # change notification + 300 ms debounce
    Shot $h (Join-Path $WorkDir 'after-add.png')
    $b = (Get-FileHash (Join-Path $WorkDir 'before.png')).Hash; $a = (Get-FileHash (Join-Path $WorkDir 'after-add.png')).Hash
    Check 'adding files to the folder changes what the portal shows' ($a -ne $b)

    Remove-Item (Join-Path $folder 'alpha.txt'), (Join-Path $folder 'bravo.txt'), (Join-Path $folder 'charlie.txt')
    Start-Sleep -Milliseconds 1800
    Shot $h (Join-Path $WorkDir 'after-remove.png')
    $c = (Get-FileHash (Join-Path $WorkDir 'after-remove.png')).Hash
    Check 'deleting files updates it again' ($c -ne $a)

    # Windows keeps a record of every tray icon, keyed by the exe path
    $tray = Get-ChildItem 'HKCU:\Control Panel\NotifyIconSettings' -ErrorAction SilentlyContinue | ForEach-Object { Get-ItemProperty $_.PSPath } | Where-Object { $_.ExecutablePath -eq $Exe }
    Check 'Windows registered a tray icon for this exe' ($null -ne $tray)
}
finally {
    if ($app -and -not $app.HasExited) { Start-Process $Exe -ArgumentList '--quit' -Wait; $null = $app.WaitForExit(8000) }
    if ($installed -and -not (Get-Process Corral -ErrorAction SilentlyContinue)) { Start-Process $installed }
}
"pictures: $WorkDir\before.png  after-add.png  after-remove.png"
if ($fail -eq 0) { 'ALL PASSED' } else { "$fail FAILED"; exit 1 }

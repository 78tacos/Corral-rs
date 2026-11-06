# Dev helper: launch the app on a throwaway config with four test fences (colored, rolled-up, a folder portal),
# capture each fence window with PrintWindow, then stop it.
#   pwsh tools\smoke.ps1 -Exe target\debug\corral.exe -OutDir out\smoke
# Any running Corral (including an installed one) is quit gracefully first, because only one can run per session,
# and is started again afterwards.
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$OutDir,
    [int]$Wait = 4
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent

function Quit-Corral {
    $running = Get-Process Corral -ErrorAction SilentlyContinue
    if (-not $running) { return $null }
    $path = $running[0].Path
    # A copy that started a moment ago may not be listening yet, so keep asking until it is gone.
    for ($i = 0; $i -lt 10 -and (Get-Process Corral -ErrorAction SilentlyContinue); $i++) {
        Start-Process $path -ArgumentList '--quit' -Wait
        foreach ($p in $running) { $null = $p.WaitForExit(1500) }
    }
    if (Get-Process Corral -ErrorAction SilentlyContinue) { throw 'a running Corral did not quit gracefully' }
    $path
}

New-Item -ItemType Directory -Force $OutDir | Out-Null
$cfgPath = Join-Path $OutDir 'config.json'
function F($t, $x, $y, $w, $h, $roll, $sz, $portal, $items, $tint = $null) {
    [ordered]@{ Title = $t; X = $x; Y = $y; Width = $w; Height = $h; RolledUp = $roll; IconSize = $sz; PortalPath = $portal; Items = @($items); Tint = $tint }
}
$win = $env:WINDIR
[ordered]@{ Opacity = 55; Tint = '#12141A'; Fences = @(
    (F 'Programs' 560 140 440 270 $false 48 $null @("$win\notepad.exe", "$win\System32\calc.exe", "$win\explorer.exe", "$win\System32\mspaint.exe", "$win\System32\cmd.exe", "$win\System32\taskmgr.exe", "$win\regedit.exe") '#1B4FB8'),
    (F 'Folders' 1040 140 320 200 $false 32 $null @("$win", 'C:\Users', 'C:\Program Files') '#B02A2A'),
    (F 'Rolled up' 1040 380 320 200 $true 48 $null @("$win\notepad.exe") '#1F7A3E'),
    (F 'Windows\Web (portal)' 560 450 440 270 $false 64 "$win\Web" @())
) } | ConvertTo-Json -Depth 6 | Set-Content $cfgPath -Encoding utf8

$installed = Quit-Corral
try {
    & "$PSScriptRoot\capture.ps1" -Exe $Exe -ProgramArgs '--config', "`"$cfgPath`"" -OutDir $OutDir -Wait $Wait -Keep
}
finally {
    Get-Process Corral -ErrorAction SilentlyContinue | ForEach-Object { Start-Process $_.Path -ArgumentList '--quit' -Wait }
    Start-Sleep -Milliseconds 600
    Get-Process Corral -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    $log = Join-Path $OutDir 'corral.log'
    if (Test-Path $log) { '--- corral.log ---'; Get-Content $log | Select-Object -First 20 }
    if ($installed) { Start-Process $installed }
}

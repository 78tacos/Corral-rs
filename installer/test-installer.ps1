# Dev helper: exercises the installer end to end (silent) in a throwaway folder, then cleans up after itself.
# Use the TEST build (installeruild.ps1 -Test -> Corral-Setup-test.exe): it has its own AppId, name, folder and Run
# value, so this cannot disturb a real install of Corral.
#   install -> files/shortcut/uninstall entry exist -> run app -> upgrade over the running app -> uninstall.
param([Parameter(Mandatory)][string]$Setup, [Parameter(Mandatory)][string]$WorkDir)
$ErrorActionPreference = 'Stop'

New-Item -ItemType Directory -Force $WorkDir | Out-Null
$dir = Join-Path $WorkDir 'installed'
$cfg = Join-Path $WorkDir 'config.json'
$log = Join-Path $WorkDir 'setup.log'
$appId = '{C4A9D2E0-5B7F-4C1A-8E3D-0F6B2A9D7C11}_is1'
$uninstKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$appId"
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'Corral (test).lnk'

function Check($name, $ok) { '{0,-58} {1}' -f $name, $(if ($ok) { 'PASS' } else { 'FAIL' }) }

# Your real Corral (if running) is asked to quit gracefully first, because only one can run per session, and is
# started again at the end whatever happens. A copy that started a moment ago may not be listening yet, so retry.
$userCorral = $null
$running = Get-Process Corral -ErrorAction SilentlyContinue
if ($running) {
    $userCorral = $running[0].Path
    for ($i = 0; $i -lt 10 -and (Get-Process Corral -ErrorAction SilentlyContinue); $i++) {
        Start-Process $userCorral -ArgumentList '--quit' -Wait
        foreach ($p in $running) { $null = $p.WaitForExit(1500) }
    }
    if (Get-Process Corral -ErrorAction SilentlyContinue) { throw 'a running Corral did not quit gracefully' }
}

try {

    # ---- 1. fresh install (startup task NOT selected) --------------------------------------------------
    $p = Start-Process $Setup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/DIR=`"$dir`"", '/TASKS=""', "/LOG=`"$log`"" -Wait -PassThru
    Check 'setup exit code 0' ($p.ExitCode -eq 0)
    Check 'Corral.exe installed' (Test-Path "$dir\Corral.exe")
    Check 'uninstaller installed' (Test-Path "$dir\unins000.exe")
    Check 'Start menu shortcut created' (Test-Path $lnk)
    Check 'Add/Remove Programs entry created' (Test-Path $uninstKey)
    Check 'Run-at-sign-in NOT set (task unchecked)' (-not (Get-ItemProperty $runKey -Name Corral-test -ErrorAction SilentlyContinue))
    $ver = (Get-Item "$dir\Corral.exe").VersionInfo.ProductVersion
    "   installed exe version: $ver"

    # ---- 2. app runs from the install, then --quit exits it gracefully -----------------------------------
    $app = Start-Process "$dir\Corral.exe" -ArgumentList '--config', "`"$cfg`"" -PassThru
    Start-Sleep 3
    Check 'installed app runs' (-not $app.HasExited)
    $sw = [Diagnostics.Stopwatch]::StartNew()
    Start-Process "$dir\Corral.exe" -ArgumentList '--quit' -Wait
    $null = $app.WaitForExit(8000)
    $sw.Stop()
    Check "--quit exits the running app gracefully ($([int]$sw.ElapsedMilliseconds) ms)" ($app.HasExited -and $sw.ElapsedMilliseconds -lt 4000)

    # ---- 3. upgrade over a RUNNING app (installer must stop it itself) -----------------------------------
    $app = Start-Process "$dir\Corral.exe" -ArgumentList '--config', "`"$cfg`"" -PassThru
    Start-Sleep 3
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process $Setup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/DIR=`"$dir`"", '/TASKS=startup', "/LOG=`"$log`"" -Wait -PassThru
    $sw.Stop()
    Check "upgrade over running app succeeded (exit $($p.ExitCode), $([int]$sw.Elapsed.TotalSeconds)s)" ($p.ExitCode -eq 0)
    Check 'running app was closed by the installer' ($app.HasExited)
    Check 'Run-at-sign-in set (startup task selected)' ([bool](Get-ItemProperty $runKey -Name Corral-test -ErrorAction SilentlyContinue))

    # ---- 4. uninstall --------------------------------------------------------------------------------
    $p = Start-Process "$dir\unins000.exe" -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait -PassThru
    Start-Sleep 2
    Check 'uninstall exit code 0' ($p.ExitCode -eq 0)
    Check 'Corral.exe removed' (-not (Test-Path "$dir\Corral.exe"))
    Check 'Start menu shortcut removed' (-not (Test-Path $lnk))
    Check 'Add/Remove Programs entry removed' (-not (Test-Path $uninstKey))
    Check 'Run-at-sign-in entry removed' (-not (Get-ItemProperty $runKey -Name Corral-test -ErrorAction SilentlyContinue))

}
finally {
    # only ever force-stop a copy that is running from the test folder
    Get-Process Corral -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path -like "$dir*" } | Stop-Process -Force
    if ($userCorral -and -not (Get-Process Corral -ErrorAction SilentlyContinue)) { Start-Process $userCorral }
}

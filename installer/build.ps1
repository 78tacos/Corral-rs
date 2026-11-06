# Builds the installer: compiles the release exe, then compiles installer\Corral.iss with Inno Setup.
#   pwsh installer\build.ps1          -> installer\Output\Corral-Setup-<version>.exe   (the real installer)
#   pwsh installer\build.ps1 -Test    -> installer\Output\Corral-Setup-test.exe        (own AppId/name/folder, for tests)
# Needs Inno Setup 6:  winget install JRSoftware.InnoSetup
param([switch]$Test)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent

$iscc = @(
    (Get-Command iscc -ErrorAction SilentlyContinue).Source,
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 not found. Install it with: winget install JRSoftware.InnoSetup' }

# the version comes from Cargo.toml so the app and installer always agree
$version = (Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches.Groups[1].Value
if (-not $version) { throw 'No version in Cargo.toml' }

Push-Location $root
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw 'cargo build --release failed' }
}
finally { Pop-Location }

$defines = @("/DAppVersion=$version")
if ($Test) { $defines += '/DTestBuild' }
& $iscc @defines (Join-Path $PSScriptRoot 'Corral.iss')
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup compile failed' }

$name = if ($Test) { 'Corral-Setup-test.exe' } else { "Corral-Setup-$version.exe" }
$setup = Join-Path $PSScriptRoot "Output\$name"
"{0}`n{1:N2} MB" -f $setup, ((Get-Item $setup).Length / 1MB)

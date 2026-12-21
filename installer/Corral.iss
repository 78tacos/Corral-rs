; Inno Setup script for Corral (the Rust build).
; Build with installer\build.ps1 (it compiles the release exe first and passes /DAppVersion).
;
; The production AppId and the exe name (Corral.exe) are the same as the earlier .NET build's, so running this
; installer over an existing 1.x install upgrades it in place and keeps the user's settings.
; /DTestBuild builds a variant with its own AppId, name, folder and Run value, so the installer can be tested
; on a PC that already has the real Corral installed without touching it.

#define AppExe "Corral.exe"
#ifndef AppVersion
  #define AppVersion "2.2.1"
#endif

#ifdef TestBuild
  #define AppName "Corral (test)"
  #define AppGuid "{{C4A9D2E0-5B7F-4C1A-8E3D-0F6B2A9D7C11}"
  #define AppDir "Corral-test"
  #define RunName "Corral-test"
  #define OutName "Corral-Setup-test"
#else
  #define AppName "Corral"
  ; Never change this: it is how upgrades and uninstalls find the existing install.
  #define AppGuid "{{5F1B2C4E-7A3D-4E8B-9C21-6D0A8B7E3F54}"
  #define AppDir "Corral"
  #define RunName "Corral"
  #define OutName "Corral-Setup-" + AppVersion
#endif

[Setup]
AppId={#AppGuid}
AppName={#AppName}
AppVersion={#AppVersion}
VersionInfoVersion={#AppVersion}
AppComments=Desktop fences for Windows
DefaultDirName={autopf}\{#AppDir}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\{#AppExe}
SetupIconFile=..\resources\corral.ico
OutputDir=Output
OutputBaseFilename={#OutName}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
; Per-user install by default (no admin prompt); the wizard offers "all users" if wanted.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
; We close the running app ourselves (gracefully, via --quit) rather than letting Restart Manager kill it.
CloseApplications=no
RestartApplications=no

[Tasks]
Name: "startup"; Description: "Start {#AppName} when I sign in to Windows"; GroupDescription: "Startup:"

[Files]
Source: "..\target\release\corral.exe"; DestDir: "{app}"; DestName: "{#AppExe}"; Flags: ignoreversion
Source: "..\target\release\corral-cli.exe"; DestDir: "{app}"; DestName: "corral-cli.exe"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autoprograms}\Uninstall {#AppName}"; Filename: "{uninstallexe}"

[Registry]
; Same key/value the app's own "Start with Windows" menu item uses, so the two stay in sync.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "{#RunName}"; \
    ValueData: """{app}\{#AppExe}"""; Flags: uninsdeletevalue; Tasks: startup

[Run]
Filename: "{app}\{#AppExe}"; Description: "Launch {#AppName} now"; Flags: nowait postinstall skipifsilent

[Code]
{ ---- stop a running copy gracefully (so it can restore the desktop icons) ------------------------ }

function CorralRunning: Boolean;
var
  Code: Integer;
begin
  { Full paths: a PATH that lists another `find` first (Git Bash does) must not break the check. }
  Result := Exec(ExpandConstant('{cmd}'),
    ExpandConstant('/C ""{sys}\tasklist.exe" /FI "IMAGENAME eq {#AppExe}" | "{sys}\find.exe" /I "{#AppExe}""'),
    '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0);
end;

procedure StopCorral(const ExePath: string);
var
  Code, Tries: Integer;
begin
  if not CorralRunning then
    Exit;

  if FileExists(ExePath) then
    Exec(ExePath, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);

  Tries := 0;
  while CorralRunning and (Tries < 20) do
  begin
    Sleep(250);
    Tries := Tries + 1;
  end;

  { Last resort so the file is not locked; the graceful path above should normally have worked. }
  if CorralRunning then
    Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM {#AppExe}', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopCorral(ExpandConstant('{app}\{#AppExe}'));
  Result := '';
end;

function InitializeUninstall: Boolean;
begin
  StopCorral(ExpandConstant('{app}\{#AppExe}'));
  Result := True;
end;

{ ---- uninstall: offer to remove the user's fences/settings ------------------------------------------ }

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Data: string;
begin
  if CurUninstallStep <> usPostUninstall then
    Exit;

  { Remove the start-with-Windows entry even if it was switched on from the app's own menu. }
  RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', '{#RunName}');

  Data := ExpandConstant('{userappdata}\Corral');
  if DirExists(Data) and (not UninstallSilent) then
  begin
    if MsgBox('Also delete your fences and settings?' + #13#10#13#10 + Data + #13#10#13#10 +
              'Files you moved into fences are not deleted: they stay in' + #13#10 +
              ExpandConstant('{localappdata}\Corral\Files') + #13#10#13#10 +
              'Choose No to keep your fences and settings in case you reinstall later.',
              mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      DelTree(Data, True, True, True);
  end;
end;

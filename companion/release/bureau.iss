; Inno Setup 6 or 7 script for the Bureau companion (Windows). build.ps1 compiles it with
; /DAppVersion /DSourceDir (the PyInstaller folder) /DOutputDir /DIconFile.
; Per-user install (no admin) to %LOCALAPPDATA%\Programs\Bureau.
; %APPDATA%\bureau (config.toml, pairing) is never touched, not even on uninstall.
; Structure follows github.com/zacharyinserra/deskhub (MIT), companion/release/deskhub.iss.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef IconFile
  #define IconFile ""
#endif
; The release source: one place (companion/src/bureau/selfupdate.py has DEFAULT_REPO too).
#define RepoUrl "https://github.com/Georgeos-Development-Good-Morning/Bureau"

[Setup]
AppId={{B7D2A9E4-5C1F-4A63-8E0B-3F6C9D14A7B2}
AppName=Bureau
AppVersion={#AppVersion}
AppVerName=Bureau {#AppVersion}
AppPublisher=Bureau
AppPublisherURL={#RepoUrl}
AppSupportURL={#RepoUrl}/issues
AppUpdatesURL={#RepoUrl}/releases
DefaultDirName={autopf}\Bureau
DefaultGroupName=Bureau
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=Bureau-Setup-{#AppVersion}
#if IconFile != ""
SetupIconFile={#IconFile}
#endif
UninstallDisplayIcon={app}\Bureau.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "startup"; Description: "Start Bureau when I sign in to Windows"

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\Bureau"; Filename: "{app}\Bureau.exe"
Name: "{group}\Pair with the board"; Filename: "{app}\bureau-cli.exe"; Parameters: "pair"
Name: "{group}\Third-party licenses"; Filename: "{app}\licenses\THIRD_PARTY_LICENSES.txt"
Name: "{group}\Uninstall Bureau"; Filename: "{uninstallexe}"

[Registry]
; The same value `bureau autostart --enable` writes, so the tray's "Start at login" sees it.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Bureau"; \
    ValueData: """{app}\Bureau.exe"""; Flags: uninsdeletevalue; Tasks: startup

[Run]
; After an interactive install: offer to start. After a self-update (/UPDATE=1, silent): start again.
Filename: "{app}\Bureau.exe"; Description: "Start Bureau"; Flags: postinstall nowait skipifsilent
Filename: "{app}\Bureau.exe"; Flags: nowait runasoriginaluser; Check: IsSelfUpdate

[UninstallRun]
; Stop the tray before its files are removed. (taskkill by image name: no external input.)
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM Bureau.exe"; Flags: runhidden; RunOnceId: "StopBureau"

[Code]
function IsSelfUpdate: Boolean;
begin
  Result := ExpandConstant('{param:UPDATE|0}') = '1';
end;

// Removes the Run entry even if the user turned it on from the tray after installing.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Bureau');
end;

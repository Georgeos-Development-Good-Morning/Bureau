; Per-user NSIS installer for the Bureau companion (Rust). Built by installer/build.sh:
;   makensis -DVERSION=0.3.0 -DSTAGE=<folder with Bureau.exe, bureau-cli.exe, WebView2Loader.dll>
;            -DOUTDIR=<folder> -DICON=<bureau.ico> bureau.nsi
;
; Installs to %LOCALAPPDATA%\Programs\Bureau (the folder the Python app's Inno Setup used, so
; the Run entry, the Start menu entries and the Claude hook commands that name
; ...\Bureau\bureau-cli.exe keep working). No admin rights. %APPDATA%\bureau (config, pairing),
; the Credential Manager and %LOCALAPPDATA%\Bureau (the kept copy of the Python app) are never
; removed by the uninstaller.
;
; Everything that decides something lives in bureau-cli (tested): `stop-app`, `migrate apply`,
; `shortcut`. This script only calls it. The helper runs from a temporary copy so that the
; installer may replace bureau-cli.exe and the uninstaller may delete it.
;
; Command line (what the app's self-update passes, and Inno's switches an older updater or
; script may pass): /S /SILENT /VERYSILENT (no windows), /UPDATE=1 (close a running Bureau, start
; it again afterwards), /DIR=<folder>; /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS are
; accepted and ignored.

Unicode true
SetCompressor lzma ; not /SOLID: solid and maximum compression looked like a packer to the antivirus
CRCCheck on

!ifndef VERSION
  !error "pass -DVERSION=x.y.z"
!endif
!ifndef STAGE
  !error "pass -DSTAGE=<folder>"
!endif
!ifndef OUTDIR
  !define OUTDIR "."
!endif

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "StrFunc.nsh"
!include "replace_file.nsh"
${StrStr}

!insertmacro GetParameters
!insertmacro GetOptions

!define INNO_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\{B7D2A9E4-5C1F-4A63-8E0B-3F6C9D14A7B2}_is1"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Bureau"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define REPO "https://github.com/Georgeos-Development-Good-Morning/Bureau"
!define EXIT_APP_RUNNING 3
!define EXIT_FILE_LOCKED 6
!define EXIT_MIGRATED 20
!define EXIT_LEFT_ALONE 21

Name "Bureau"
OutFile "${OUTDIR}\Bureau-Setup-${VERSION}.exe"
InstallDir "$LOCALAPPDATA\Programs\Bureau"
InstallDirRegKey HKCU "Software\Bureau" "InstallDir"
RequestExecutionLevel user
ManifestDPIAware true
BrandingText "Bureau ${VERSION}"
ShowInstDetails show
ShowUninstDetails show

; Version information on the installer and uninstaller (antivirus hygiene, as for every exe).
VIProductVersion "${VERSION}.0"
VIAddVersionKey "CompanyName" "Bureau"
VIAddVersionKey "ProductName" "Bureau"
VIAddVersionKey "FileDescription" "Bureau companion setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "OriginalFilename" "Bureau-Setup-${VERSION}.exe"
VIAddVersionKey "LegalCopyright" "MIT License"

!ifdef ICON
  !define MUI_ICON "${ICON}"
  !define MUI_UNICON "${ICON}"
!endif

Var IsUpdate
Var Migrated
Var Existing

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\Bureau.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Start Bureau"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Not elevated: an install as administrator would go into the administrator's profile and
; registry, and trust keys that aren't the person's.
Function RefuseElevated
  System::Call 'shell32::IsUserAnAdmin()i.r9'
  ${If} $9 != 0
    SetErrorLevel 5
    MessageBox MB_OK|MB_ICONSTOP "Run this setup as yourself, not as administrator. Bureau installs for one person and needs no administrator rights." /SD IDOK
    Abort "Not for administrators."
  ${EndIf}
FunctionEnd

; $INSTDIR must be a plain local absolute path (X:\...), with no quote in it and no "..", which
; could lead out of the person's own folder after the check below; outside the person's own folder it is allowed only after asking, and never silently.
Function CheckInstDir
  ${StrStr} $R0 "$INSTDIR" '"'
  ${StrStr} $R5 "$INSTDIR" ".."
  StrCpy $R1 $INSTDIR 1 1
  StrCpy $R2 $INSTDIR 1 2
  ${If} $R0 != ""
  ${OrIf} $R1 != ":"
  ${OrIf} $R2 != "\"
  ${OrIf} $R5 != ""
    SetErrorLevel 4
    MessageBox MB_OK|MB_ICONSTOP "The install folder must be a local folder such as C:\Users\you\AppData\Local\Programs\Bureau, with no .. in it:$\r$\n$INSTDIR" /SD IDOK
    Abort "Bad install folder."
  ${EndIf}
  ; "$PROFILE\" with its separator, so C:\Users\you2\... is not taken as inside C:\Users\you.
  StrLen $R3 "$PROFILE\"
  StrCpy $R4 $INSTDIR $R3
  ${If} $R4 != "$PROFILE\"
    ${If} ${Silent}
      SetErrorLevel 4
      Abort "The install folder is outside your user folder; run the setup without /S to confirm it."
    ${EndIf}
    MessageBox MB_YESNO|MB_ICONEXCLAMATION "The install folder is outside your user folder:$\r$\n$INSTDIR$\r$\n$\r$\nOther people may be able to change programs there. Install anyway?" IDYES +2
    Abort "Install folder not confirmed."
  ${EndIf}
FunctionEnd

Function un.onInit
  System::Call 'shell32::IsUserAnAdmin()i.r9'
  ${If} $9 != 0
    SetErrorLevel 5
    MessageBox MB_OK|MB_ICONSTOP "Run the uninstaller as yourself, not as administrator." /SD IDOK
    Abort "Not for administrators."
  ${EndIf}
FunctionEnd

Function .onInit
  Call RefuseElevated
  StrCpy $IsUpdate 0
  StrCpy $Migrated 0
  ${GetParameters} $0

  ; Inno switches: any of these means "no windows".
  ClearErrors
  ${GetOptions} $0 "/SILENT" $1
  ${IfNot} ${Errors}
    SetSilent silent
  ${EndIf}
  ClearErrors
  ${GetOptions} $0 "/VERYSILENT" $1
  ${IfNot} ${Errors}
    SetSilent silent
  ${EndIf}

  ClearErrors
  ${GetOptions} $0 "/UPDATE=" $1
  ${IfNot} ${Errors}
    ${If} $1 == "1"
      StrCpy $IsUpdate 1
    ${EndIf}
  ${EndIf}

  ; Where to install: /DIR=, else where this installer put Bureau before, else the folder the
  ; Python app is installed in (so it is replaced in place), else the default.
  ClearErrors
  ${GetOptions} $0 "/DIR=" $1
  ${IfNot} ${Errors}
  ${AndIf} $1 != ""
    StrCpy $INSTDIR $1
  ${Else}
    ReadRegStr $2 HKCU "Software\Bureau" "InstallDir"
    ${If} $2 == ""
      ReadRegStr $2 HKCU "${INNO_KEY}" "InstallLocation"
      ${If} $2 != ""
        ; Inno writes a trailing backslash.
        StrCpy $3 $2 1 -1
        ${If} $3 == "\"
          StrLen $4 $2
          IntOp $4 $4 - 1
          StrCpy $2 $2 $4
        ${EndIf}
        ; Only a folder that really holds the Python app (a stale entry is ignored).
        ${If} ${FileExists} "$2\Bureau.exe"
          StrCpy $INSTDIR $2
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${EndIf}
  Call CheckInstDir
FunctionEnd

; A program file stayed locked: say so and stop (Abort ends the install, so the marker, the
; registry and the shortcuts are not touched). An update closed the app: start it again.
!macro REPLACE_FAILED PATH
  SetErrorLevel ${EXIT_FILE_LOCKED}
  MessageBox MB_OK|MB_ICONSTOP "Another program is using this file, so it could not be replaced:$\r$\n${PATH}$\r$\n$\r$\nClose Claude Code sessions and run this setup again." /SD IDOK
  ${If} $IsUpdate == 1
  ${AndIf} ${FileExists} "$INSTDIR\Bureau.exe"
    Exec '"$INSTDIR\Bureau.exe"'
  ${EndIf}
  Abort "Could not replace ${PATH}: it is in use."
!macroend

Section "Bureau" SecMain
  SectionIn RO
  InitPluginsDir
  IfFileExists "$INSTDIR\installed.marker" 0 +3
    StrCpy $Existing 1
    Goto +2
  StrCpy $Existing 0

  ; The helper, from a temporary copy (the one in $INSTDIR is replaced below).
  SetOutPath "$PLUGINSDIR"
  File "/oname=$PLUGINSDIR\helper.exe" "${STAGE}\bureau-cli.exe"

  ; 1. Close a running Bureau (the window of the program in this folder, by title and path).
  DetailPrint "Closing Bureau if it is running"
  nsExec::ExecToLog '"$PLUGINSDIR\helper.exe" stop-app --exe "$INSTDIR\Bureau.exe"'
  Pop $0
  ${If} $0 == ${EXIT_APP_RUNNING}
    SetErrorLevel ${EXIT_APP_RUNNING}
    MessageBox MB_OK|MB_ICONSTOP "Bureau is running and did not close. Quit it from its tray icon and run this setup again." /SD IDOK
    Abort "Bureau is still running."
  ${EndIf}

  ; 2. The Python app, if it is installed: keep a copy to go back to, then remove it.
  ; Not on an update or over an existing Rust install: nothing to migrate from.
  StrCpy $0 0
  ${If} $IsUpdate == 0
  ${AndIf} $Existing == 0
    DetailPrint "Looking for the Python version of Bureau"
    nsExec::ExecToLog '"$PLUGINSDIR\helper.exe" migrate apply --exe "$INSTDIR\Bureau.exe"'
    Pop $0
  ${EndIf}
  ${If} $0 == ${EXIT_MIGRATED}
    StrCpy $Migrated 1
  ${ElseIf} $0 == ${EXIT_APP_RUNNING}
    SetErrorLevel ${EXIT_APP_RUNNING}
    MessageBox MB_OK|MB_ICONSTOP "The Python Bureau is running and did not close. Quit it from its tray icon and run this setup again. Nothing was changed." /SD IDOK
    Abort "The Python Bureau is still running."
  ${ElseIf} $0 == ${EXIT_LEFT_ALONE}
    SetErrorLevel ${EXIT_LEFT_ALONE}
    MessageBox MB_OK|MB_ICONSTOP "Bureau found a Python install it does not trust (see the details above), so it will not install over it. Nothing was changed." /SD IDOK
    Abort "An untrusted Python install is registered."
  ${ElseIf} $0 != 0
    SetErrorLevel 1
    MessageBox MB_OK|MB_ICONSTOP "Bureau could not move from the Python version (see the details above). Your settings are untouched. Run this setup again to try once more." /SD IDOK
    Abort "Migration stopped."
  ${EndIf}

  ; 3. The files. bureau-cli.exe first: Claude Code's hooks run it all the time, so it is the one
  ; that may stay locked, and stopping there leaves the installed version whole.
  SetOutPath "$INSTDIR"
  ${ReplaceFile} "${STAGE}\bureau-cli.exe" "$INSTDIR\bureau-cli.exe"
  ${ReplaceFile} "${STAGE}\Bureau.exe" "$INSTDIR\Bureau.exe"
  !if /FileExists "${STAGE}\WebView2Loader.dll"
    ${ReplaceFile} "${STAGE}\WebView2Loader.dll" "$INSTDIR\WebView2Loader.dll"
  !endif
  ; Only a program with this file beside it updates itself.
  FileOpen $0 "$INSTDIR\installed.marker" w
  FileClose $0
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; 4. Registry: where we are, and Apps & features.
  WriteRegStr HKCU "Software\Bureau" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "Bureau"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "Bureau"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\Bureau.exe"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegStr HKCU "${UNINST_KEY}" "URLInfoAbout" "${REPO}"
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1

  ; 5. Start menu. The main entry carries the AppUserModelID, so toasts show as "Bureau".
  CreateDirectory "$SMPROGRAMS\Bureau"
  nsExec::ExecToLog '"$PLUGINSDIR\helper.exe" shortcut --lnk "$SMPROGRAMS\Bureau\Bureau.lnk" --target "$INSTDIR\Bureau.exe"'
  Pop $0
  ${If} $0 != 0
    DetailPrint "The Start menu entry could not be written (code $0)"
  ${EndIf}
  CreateShortCut "$SMPROGRAMS\Bureau\Pair with the board.lnk" "$INSTDIR\bureau-cli.exe" "pair"
  CreateShortCut "$SMPROGRAMS\Bureau\Uninstall Bureau.lnk" "$INSTDIR\uninstall.exe"
  ; The way back, while the migration's copy of the Python app is kept.
  ${If} ${FileExists} "$LOCALAPPDATA\Bureau\rollback\rollback.json"
    CreateShortCut "$SMPROGRAMS\Bureau\Return to the Python version.lnk" "$INSTDIR\bureau-cli.exe" "rollback"
  ${EndIf}
SectionEnd

Section "Start Bureau when I sign in" SecAutostart
  ; Only on a first install: an update or a migration keeps what the person had (the migration
  ; already put the Run entry back if the Python app had one).
  ${If} $IsUpdate == 0
  ${AndIf} $Migrated == 0
  ${AndIf} $Existing == 0
    WriteRegStr HKCU "${RUN_KEY}" "Bureau" '"$INSTDIR\Bureau.exe"'
  ${EndIf}
SectionEnd

Section "-Finish"
  ; After a self-update the app was closed for the install: start it again.
  ${If} $IsUpdate == 1
    Exec '"$INSTDIR\Bureau.exe"'
  ${EndIf}
SectionEnd

Section "Uninstall"
  InitPluginsDir
  ${If} ${FileExists} "$INSTDIR\bureau-cli.exe"
    CopyFiles /SILENT "$INSTDIR\bureau-cli.exe" "$PLUGINSDIR\helper.exe"
    DetailPrint "Closing Bureau if it is running"
    nsExec::ExecToLog '"$PLUGINSDIR\helper.exe" stop-app --exe "$INSTDIR\Bureau.exe"'
    Pop $0
    ${If} $0 == ${EXIT_APP_RUNNING}
      SetErrorLevel ${EXIT_APP_RUNNING}
      MessageBox MB_OK|MB_ICONSTOP "Bureau is running and did not close. Quit it from its tray icon and uninstall again." /SD IDOK
      Abort "Bureau is still running."
    ${EndIf}
  ${EndIf}

  Delete "$INSTDIR\Bureau.exe"
  Delete "$INSTDIR\bureau-cli.exe"
  Delete "$INSTDIR\WebView2Loader.dll"
  Delete "$INSTDIR\installed.marker"
  ; What a rollback may have left beside running programs, by name (never a wildcard).
  Delete "$INSTDIR\Bureau.exe.old"
  Delete "$INSTDIR\bureau-cli.exe.old"
  Delete "$INSTDIR\WebView2Loader.dll.old"
  Delete "$INSTDIR\installed.marker.old"
  Delete "$INSTDIR\uninstall.exe.old"
  Delete "$INSTDIR\uninstall.exe"

  Delete "$SMPROGRAMS\Bureau\Bureau.lnk"
  Delete "$SMPROGRAMS\Bureau\Pair with the board.lnk"
  Delete "$SMPROGRAMS\Bureau\Uninstall Bureau.lnk"
  Delete "$SMPROGRAMS\Bureau\Return to the Python version.lnk"
  RMDir "$SMPROGRAMS\Bureau"

  ; The Run entry, only if it is ours.
  ReadRegStr $0 HKCU "${RUN_KEY}" "Bureau"
  ${If} $0 == '"$INSTDIR\Bureau.exe"'
    DeleteRegValue HKCU "${RUN_KEY}" "Bureau"
  ${EndIf}
  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "Software\Bureau"

  ; Not recursive: the folder goes only if nothing else is in it. Settings, pairing and the
  ; keychain entries stay (%APPDATA%\bureau, Credential Manager).
  RMDir "$INSTDIR"
SectionEnd

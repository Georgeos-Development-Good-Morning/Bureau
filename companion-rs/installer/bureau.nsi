; Per-user NSIS installer for the Bureau companion (Rust). Built by installer/build.sh:
;   makensis -DVERSION=0.3.0 -DSTAGE=<folder with Bureau.exe, bureau-cli.exe, WebView2Loader.dll>
;            -DOUTDIR=<folder> -DICON=<bureau.ico> bureau.nsi
;
; Installs to %LOCALAPPDATA%\Programs\Bureau. No admin rights. %APPDATA%\bureau (config, pairing)
; and the Credential Manager are never removed by the uninstaller.
;
; Closing the running app and the shortcut that carries an AppUserModelID are bureau-cli's
; (`stop-app`, `shortcut`; tested); this script only calls it. The helper runs from a temporary
; copy so that the installer may replace bureau-cli.exe and the uninstaller may delete it.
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

!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Bureau"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define REPO "https://github.com/Georgeos-Development-Good-Morning/Bureau"
!define EXIT_APP_RUNNING 3
!define EXIT_FILE_LOCKED 6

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
Var Existing
Var AskedDir ; the folder outside the user folder the person said yes to

!define MUI_PAGE_CUSTOMFUNCTION_LEAVE DirectoryChosen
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
  !ifdef TEST_AS_ADMIN ; installer/test/run.ps1 only: CI's user is an administrator
    StrCpy $9 0
  !endif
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
  ${AndIf} $AskedDir != $INSTDIR
    ${If} ${Silent}
      SetErrorLevel 4
      Abort "The install folder is outside your user folder; run the setup without /S to confirm it."
    ${EndIf}
    MessageBox MB_YESNO|MB_ICONEXCLAMATION "The install folder is outside your user folder:$\r$\n$INSTDIR$\r$\n$\r$\nOther people may be able to change programs there. Install anyway?" IDYES +2
    Abort "Install folder not confirmed."
    StrCpy $AskedDir $INSTDIR
  ${EndIf}
FunctionEnd

; The folder page's Next: a folder picked there by hand is held to the same rules (Abort stays on
; the page, so an exit code the last try set is taken back once one is good).
Function DirectoryChosen
  Call CheckInstDir
  SetErrorLevel -1
FunctionEnd

Function un.onInit
  System::Call 'shell32::IsUserAnAdmin()i.r9'
  !ifdef TEST_AS_ADMIN ; installer/test/run.ps1 only: CI's user is an administrator
    StrCpy $9 0
  !endif
  ${If} $9 != 0
    SetErrorLevel 5
    MessageBox MB_OK|MB_ICONSTOP "Run the uninstaller as yourself, not as administrator." /SD IDOK
    Abort "Not for administrators."
  ${EndIf}
FunctionEnd

Function .onInit
  Call RefuseElevated
  StrCpy $IsUpdate 0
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

  ; Where to install: /DIR=, else where this installer put Bureau before (InstallDirRegKey), else
  ; the default.
  ClearErrors
  ${GetOptions} $0 "/DIR=" $1
  ${IfNot} ${Errors}
  ${AndIf} $1 != ""
    StrCpy $INSTDIR $1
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

  ; 2. The files. bureau-cli.exe first: Claude Code's hooks run it all the time and a self-update
  ; waits in it, so it is the one that may be in use, and stopping there leaves the installed
  ; version whole.
  SetOutPath "$INSTDIR"
  ${DeleteOld} "$INSTDIR\bureau-cli.exe"
  ${DeleteOld} "$INSTDIR\Bureau.exe"
  ${DeleteOld} "$INSTDIR\WebView2Loader.dll"
  ${ReplaceFile} "${STAGE}\bureau-cli.exe" "$INSTDIR\bureau-cli.exe"
  ${ReplaceFile} "${STAGE}\Bureau.exe" "$INSTDIR\Bureau.exe"
  !if /FileExists "${STAGE}\WebView2Loader.dll"
    ${ReplaceFile} "${STAGE}\WebView2Loader.dll" "$INSTDIR\WebView2Loader.dll"
  !endif
  ; Only a program with this file beside it updates itself.
  FileOpen $0 "$INSTDIR\installed.marker" w
  FileClose $0
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; 3. Registry: where we are, and Apps & features.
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

  ; 4. Start menu. The main entry carries the AppUserModelID, so toasts show as "Bureau".
  CreateDirectory "$SMPROGRAMS\Bureau"
  nsExec::ExecToLog '"$PLUGINSDIR\helper.exe" shortcut --lnk "$SMPROGRAMS\Bureau\Bureau.lnk" --target "$INSTDIR\Bureau.exe"'
  Pop $0
  ${If} $0 != 0
    DetailPrint "The Start menu entry could not be written (code $0)"
  ${EndIf}
  CreateShortCut "$SMPROGRAMS\Bureau\Pair with the board.lnk" "$INSTDIR\bureau-cli.exe" "pair"
  CreateShortCut "$SMPROGRAMS\Bureau\Uninstall Bureau.lnk" "$INSTDIR\uninstall.exe"
  ; Made by a setup up to 0.3.x that replaced the old Python app; its command is gone.
  Delete "$SMPROGRAMS\Bureau\Return to the Python version.lnk"
SectionEnd

Section "Start Bureau when I sign in" SecAutostart
  ; Only on a first install: later ones keep what the person chose.
  ${If} $IsUpdate == 0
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

  ; Claude Code's and omp's settings call bureau-cli.exe on every prompt: taken out while there is
  ; still a program that can (nothing of theirs to take out is no failure).
  ${If} ${FileExists} "$PLUGINSDIR\helper.exe"
    DetailPrint "Taking Bureau out of Claude Code's and omp's settings"
    nsExec::ExecToLog '"$PLUGINSDIR\helper.exe" claude-setup --remove --write'
    Pop $0
    ${If} $0 != 0
      MessageBox MB_OK|MB_ICONEXCLAMATION "Bureau could not take its hooks out of Claude Code's settings (.claude\settings.json in your user folder). Take out the lines that name bureau-cli.exe by hand." /SD IDOK
    ${EndIf}
    nsExec::ExecToLog '"$PLUGINSDIR\helper.exe" omp-setup --remove --write'
    Pop $0
    ${If} $0 != 0
      MessageBox MB_OK|MB_ICONEXCLAMATION "Bureau could not take its extension out of omp. Delete it by hand from omp's extensions folder." /SD IDOK
    ${EndIf}
  ${EndIf}

  Delete "$INSTDIR\Bureau.exe"
  Delete "$INSTDIR\bureau-cli.exe"
  Delete "$INSTDIR\WebView2Loader.dll"
  ${DeleteOld} "$INSTDIR\Bureau.exe"
  ${DeleteOld} "$INSTDIR\bureau-cli.exe"
  ${DeleteOld} "$INSTDIR\WebView2Loader.dll"
  Delete "$INSTDIR\installed.marker"
  Delete "$INSTDIR\uninstall.exe"

  Delete "$SMPROGRAMS\Bureau\Bureau.lnk"
  Delete "$SMPROGRAMS\Bureau\Pair with the board.lnk"
  Delete "$SMPROGRAMS\Bureau\Uninstall Bureau.lnk"
  ; Made by a setup up to 0.3.x that replaced the old Python app.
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

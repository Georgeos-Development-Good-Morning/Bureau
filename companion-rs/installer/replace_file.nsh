; Stage a complete update on the destination volume. Hold every original until every
; replacement is in place. Windows permits renaming a running CLI even during self-update.
; Uses LogicLib.nsh, $R8, $R9 and the variables below.
!define REPLACE_TRIES 40
!define REPLACE_WAIT_MS 250
!define REPLACE_OLD_MAX 9

Var Batch
Var FailedFile
Var RecoveryFailed
Var PrevCli
Var PrevApp
!if /FileExists "${STAGE}\WebView2Loader.dll"
  !define HAS_LOADER
  Var PrevLoader
!endif
Var PrevMarker
Var PrevUninstaller

; Limit cleanup to the numbered copies this installer creates.
!macro DeleteOld DST
  ${For} $R9 1 ${REPLACE_OLD_MAX}
    Delete "${DST}.$R9.old"
  ${Next}
!macroend
!define DeleteOld '!insertmacro DeleteOld'

!macro StageFile NAME
  StrCpy $FailedFile "$INSTDIR\${NAME}"
  ClearErrors
  File "/oname=$Batch\${NAME}" "${STAGE}\${NAME}"
  IfErrors stage_failed
!macroend

; PREV remains empty until the original has been moved, or a new file has been installed.
!macro ReserveFile NAME PREV
  StrCpy $FailedFile "$INSTDIR\${NAME}"
  ; A directory with this name is never an installed file.
  IfFileExists "$FailedFile\*.*" rollback
  ${If} ${FileExists} "$FailedFile"
    ${For} $R9 1 ${REPLACE_OLD_MAX}
      ${IfNot} ${FileExists} "$FailedFile.$R9.old"
        ${ExitFor}
      ${EndIf}
    ${Next}
    ${If} $R9 > ${REPLACE_OLD_MAX}
      Goto rollback
    ${EndIf}
    StrCpy $R8 0
    ${Do}
      ClearErrors
      Rename "$FailedFile" "$FailedFile.$R9.old"
      ${IfNot} ${Errors}
        StrCpy ${PREV} "$FailedFile.$R9.old"
        ${ExitDo}
      ${EndIf}
      IntOp $R8 $R8 + 1
      ${If} $R8 >= ${REPLACE_TRIES}
        Goto rollback
      ${EndIf}
      Sleep ${REPLACE_WAIT_MS}
    ${Loop}
  ${EndIf}
!macroend

!macro PublishFile NAME PREV
  StrCpy $FailedFile "$INSTDIR\${NAME}"
  ClearErrors
  Rename "$Batch\${NAME}" "$FailedFile"
  IfErrors rollback
  ${If} ${PREV} == ""
    StrCpy ${PREV} "new"
  ${EndIf}
!macroend

; Move a published file back out, then restore the original. A new file that is in neither place
; (an antivirus took it) must not keep the original from coming back. If Windows refuses the restore,
; keep the backup and do not launch a partial installation.
!macro RestoreFile NAME PREV
  ${If} ${PREV} != ""
    StrCpy $R8 0
    ${Do}
      ClearErrors
      ${If} ${FileExists} "$INSTDIR\${NAME}"
        Rename "$INSTDIR\${NAME}" "$Batch\${NAME}"
      ${EndIf}
      ${IfNot} ${Errors}
        ${If} ${PREV} != "new"
          Rename "${PREV}" "$INSTDIR\${NAME}"
        ${EndIf}
        ${IfNot} ${Errors}
          ${ExitDo}
        ${EndIf}
      ${EndIf}
      IntOp $R8 $R8 + 1
      ${If} $R8 >= ${REPLACE_TRIES}
        StrCpy $RecoveryFailed 1
        ${ExitDo}
      ${EndIf}
      Sleep ${REPLACE_WAIT_MS}
    ${Loop}
  ${EndIf}
!macroend

!macro CleanBatch
  Delete "$Batch\bureau-cli.exe"
  Delete "$Batch\Bureau.exe"
  Delete "$Batch\WebView2Loader.dll"
  Delete "$Batch\installed.marker"
  Delete "$Batch\uninstall.exe"
  RMDir "$Batch"
!macroend

; The staging folders of any setup that was stopped half way.
!macro CleanBatches
  ${For} $R9 1 ${REPLACE_OLD_MAX}
    StrCpy $Batch "$INSTDIR\setup.$R9.tmp"
    !insertmacro CleanBatch
  ${Next}
  StrCpy $Batch ""
!macroend

; $Batch is "" except while files are staged or being replaced (.onInstFailed reads it).
!macro InstallFiles
  StrCpy $FailedFile "$INSTDIR"
  ClearErrors
  SetOutPath "$INSTDIR"
  IfErrors install_failed
  !insertmacro CleanBatches
  ${For} $R9 1 ${REPLACE_OLD_MAX}
    ${IfNot} ${FileExists} "$INSTDIR\setup.$R9.tmp"
      ${ExitFor}
    ${EndIf}
  ${Next}
  ${If} $R9 > ${REPLACE_OLD_MAX}
    Goto install_failed
  ${EndIf}
  StrCpy $Batch "$INSTDIR\setup.$R9.tmp"
  ClearErrors
  CreateDirectory "$Batch"
  IfErrors install_failed
  SetOverwrite try
  !insertmacro StageFile "bureau-cli.exe"
  !insertmacro StageFile "Bureau.exe"
  !ifdef HAS_LOADER
    !insertmacro StageFile "WebView2Loader.dll"
  !endif
  SetOverwrite on
  StrCpy $FailedFile "$INSTDIR\installed.marker"
  ClearErrors
  FileOpen $0 "$Batch\installed.marker" w
  IfErrors stage_failed
  FileClose $0
  IfErrors stage_failed
  StrCpy $FailedFile "$INSTDIR\uninstall.exe"
  WriteUninstaller "$Batch\uninstall.exe"
  IfErrors stage_failed

  !insertmacro ReserveFile "bureau-cli.exe" $PrevCli
  !insertmacro ReserveFile "Bureau.exe" $PrevApp
  !ifdef HAS_LOADER
    !insertmacro ReserveFile "WebView2Loader.dll" $PrevLoader
  !endif
  !insertmacro ReserveFile "installed.marker" $PrevMarker
  !insertmacro ReserveFile "uninstall.exe" $PrevUninstaller

  !ifdef TEST_LOSE_STAGED ; installer/test/run.ps1 only: what an antivirus does to a staged program
    Delete "$Batch\Bureau.exe"
  !endif
  !insertmacro PublishFile "bureau-cli.exe" $PrevCli
  !insertmacro PublishFile "Bureau.exe" $PrevApp
  !ifdef HAS_LOADER
    !insertmacro PublishFile "WebView2Loader.dll" $PrevLoader
  !endif
  !insertmacro PublishFile "uninstall.exe" $PrevUninstaller
  !insertmacro PublishFile "installed.marker" $PrevMarker
  RMDir "$Batch"
  Goto files_ready

rollback:
  !insertmacro RestoreFile "installed.marker" $PrevMarker
  !insertmacro RestoreFile "uninstall.exe" $PrevUninstaller
  !ifdef HAS_LOADER
    !insertmacro RestoreFile "WebView2Loader.dll" $PrevLoader
  !endif
  !insertmacro RestoreFile "Bureau.exe" $PrevApp
  !insertmacro RestoreFile "bureau-cli.exe" $PrevCli
stage_failed:
  !insertmacro CleanBatch
install_failed:
  StrCpy $Batch ""
  !insertmacro REPLACE_FAILED "$FailedFile"
files_ready:
  StrCpy $Batch ""
!macroend

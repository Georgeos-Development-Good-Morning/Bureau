; ${ReplaceFile}: writes one program file, moving a copy that is running out of the way.
;
; Claude Code's hooks and status line run bureau-cli.exe on every prompt and tool call, and
; `bureau-cli self-update` waits for this very installer. Windows won't let a running program be
; overwritten or deleted, but it can be renamed: it runs on under its new name
; (<file>.<n>.old), and the new file takes its place. The renamed copy is deleted by the next
; install or by the uninstaller (${DeleteOld}); until then it only takes up room.
;
; A plain `File` in a silent install skips a locked file and says nothing, which left the old
; bureau-cli.exe beside a new Bureau.exe. Here a file that can be neither written nor renamed (a
; scanner reading it) is tried again for about 10 seconds; if it never opens, REPLACE_FAILED (a
; macro the including script defines, given the file's path) decides what to do.
; Uses $R8 and $R9. Needs LogicLib.nsh.

!define REPLACE_TRIES 40
!define REPLACE_WAIT_MS 250
!define REPLACE_OLD_MAX 9 ; copies moved aside and still running, at most

!macro ReplaceFile SRC DST
  StrCpy $R8 0
  SetOverwrite try ; a file that can't be opened sets the error flag
  ${Do}
    ClearErrors
    File "/oname=${DST}" "${SRC}"
    ${IfNot} ${Errors}
      ${ExitDo}
    ${EndIf}
    ; The first name that is free, or whose program has ended.
    ${For} $R9 1 ${REPLACE_OLD_MAX}
      Delete "${DST}.$R9.old"
      ${IfNot} ${FileExists} "${DST}.$R9.old"
        ${ExitFor}
      ${EndIf}
    ${Next}
    ClearErrors
    Rename "${DST}" "${DST}.$R9.old"
    ${IfNot} ${Errors}
      File "/oname=${DST}" "${SRC}"
      ${IfNot} ${Errors}
        ${ExitDo}
      ${EndIf}
      ; Still not written: the old program goes back where it was.
      Delete "${DST}"
      Rename "${DST}.$R9.old" "${DST}"
    ${EndIf}
    IntOp $R8 $R8 + 1
    ${If} $R8 >= ${REPLACE_TRIES}
      !insertmacro REPLACE_FAILED "${DST}"
    ${EndIf}
    Sleep ${REPLACE_WAIT_MS}
  ${Loop}
  SetOverwrite on
!macroend
!define ReplaceFile '!insertmacro ReplaceFile'

; ${DeleteOld}: deletes the copies an update moved aside, except one that is still running.
!macro DeleteOld DST
  Delete "${DST}.*.old"
!macroend
!define DeleteOld '!insertmacro DeleteOld'

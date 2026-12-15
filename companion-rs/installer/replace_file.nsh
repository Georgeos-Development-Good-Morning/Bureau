; ${ReplaceFile}: writes one program file, waiting for a copy that is running to end.
;
; Claude Code's hooks and status line run bureau-cli.exe on every prompt and tool call, and
; Windows locks a running program. A plain `File` in a silent install skips a locked file and
; says nothing, which left the old bureau-cli.exe beside a new Bureau.exe. Here a locked file is
; tried again for about 10 seconds; if it never opens, REPLACE_FAILED (a macro the including
; script defines, given the file's path) decides what to do.
; Uses $R8. Needs LogicLib.nsh.

!define REPLACE_TRIES 40
!define REPLACE_WAIT_MS 250

!macro ReplaceFile SRC DST
  StrCpy $R8 0
  SetOverwrite try ; a file that can't be opened sets the error flag
  ${Do}
    ClearErrors
    File "/oname=${DST}" "${SRC}"
    ${IfNot} ${Errors}
      ${ExitDo}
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

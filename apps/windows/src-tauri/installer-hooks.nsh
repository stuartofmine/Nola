!include "Win\RestartManager.nsh"

; Shut down the running Nola desktop shell AND any packaged `$INSTDIR\bin\*.exe`
; processes (including detached `nola.exe worker supervise`, `nola.exe web`,
; `srt-win.exe`, and `llama-server.exe`) before NSIS overwrites or removes files.
; Path-scoped RestartManager registration + `$INSTDIR` path filtering leaves any
; standalone CLI `nola.exe` outside `$INSTDIR` completely untouched.
!macro NOLA_SHUTDOWN_DESKTOP
  Push $0
  Push $1
  Push $2
  Push $R0

  ; 1. Signal `nola-desktop.exe` to exit cleanly instead of hiding to the tray,
  ;    and ask any installed Desktop Worker supervisor to stop gracefully first.
  CreateDirectory "$LOCALAPPDATA\com.nola.assistant.windows"
  FileOpen $0 "$LOCALAPPDATA\com.nola.assistant.windows\installer-shutdown" w
  ${If} $0 != ""
    FileWrite $0 "shutdown"
    FileClose $0
  ${EndIf}
  ${If} ${FileExists} "$INSTDIR\bin\nola.exe"
    nsExec::ExecToStack '"$INSTDIR\bin\nola.exe" worker stop --desktop'
    Pop $0
    Pop $0
  ${EndIf}

  ; 2. Register ALL packaged executables inside `$INSTDIR` with Windows Restart
  ;    Manager and invoke `RmShutdown` directly with `RmForceShutdown = 1`
  ;    (avoiding NSIS's `RestartManager_Shutdown` macro which omits force-shutdown
  ;    and restores `$0 = 0`, masking `ERROR_FAIL_SHUTDOWN`).
  StrCpy $1 "1"
  !insertmacro RestartManager_StartSession $R0
  ${If} $R0 != ""
    ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
      !insertmacro RestartManager_RegisterFile $R0 "$INSTDIR\${MAINBINARYNAME}.exe"
    ${EndIf}
    ${If} ${FileExists} "$INSTDIR\bin\nola.exe"
      !insertmacro RestartManager_RegisterFile $R0 "$INSTDIR\bin\nola.exe"
    ${EndIf}
    ${If} ${FileExists} "$INSTDIR\bin\srt-win.exe"
      !insertmacro RestartManager_RegisterFile $R0 "$INSTDIR\bin\srt-win.exe"
    ${EndIf}
    ${If} ${FileExists} "$INSTDIR\bin\llama-server.exe"
      !insertmacro RestartManager_RegisterFile $R0 "$INSTDIR\bin\llama-server.exe"
    ${EndIf}
    System::Call 'RSTRTMGR::RmShutdown(p R0, i 1, p 0) i .r2'
    ${If} $2 = 0
      StrCpy $1 "0"
    ${EndIf}
    !insertmacro RestartManager_EndSession $R0
  ${EndIf}

  ; 3. Unconditional tree-kill fallback on `${MAINBINARYNAME}.exe` plus `$INSTDIR`-scoped
  ;    process cleanup so hidden tray instances and detached `bin\nola.exe` workers always exit.
  nsExec::ExecToStack '"$SYSDIR\taskkill.exe" /F /T /IM "${MAINBINARYNAME}.exe"'
  Pop $0
  Pop $0
  ${If} ${FileExists} "$INSTDIR\bin\nola.exe"
    System::Call 'Kernel32::SetEnvironmentVariable(t "NOLA_INSTDIR", t "$INSTDIR")'
    nsExec::ExecToStack `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -WindowStyle Hidden -Command "$$root = [IO.Path]::GetFullPath($$env:NOLA_INSTDIR).TrimEnd('\','/') + [IO.Path]::DirectorySeparatorChar; Get-CimInstance Win32_Process -Filter \"Name='nola.exe' OR Name='srt-win.exe' OR Name='llama-server.exe'\" -ErrorAction SilentlyContinue | Where-Object { $$_.ExecutablePath -and ([IO.Path]::GetFullPath($$_.ExecutablePath)).StartsWith($$root, [StringComparison]::OrdinalIgnoreCase) } | ForEach-Object { Stop-Process -Id $$_.ProcessId -Force -ErrorAction SilentlyContinue }"`
    Pop $0
    Pop $0
  ${EndIf}

  ; 4. Wait up to 3 seconds (20 x 150ms) for Windows kernel file handles on
  ;    `${MAINBINARYNAME}.exe` and `bin\nola.exe` to release before copying files.
  StrCpy $2 0
  ${DoWhile} $2 < 20
    StrCpy $1 "0"
    ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
      ClearErrors
      FileOpen $0 "$INSTDIR\${MAINBINARYNAME}.exe" a
      ${If} ${Errors}
        StrCpy $1 "1"
      ${Else}
        FileClose $0
      ${EndIf}
    ${EndIf}
    ${If} $1 == "0"
    ${AndIf} ${FileExists} "$INSTDIR\bin\nola.exe"
      ClearErrors
      FileOpen $0 "$INSTDIR\bin\nola.exe" a
      ${If} ${Errors}
        StrCpy $1 "1"
      ${Else}
        FileClose $0
      ${EndIf}
    ${EndIf}
    ${If} $1 == "0"
      ${Break}
    ${EndIf}
    Sleep 150
    IntOp $2 $2 + 1
  ${Loop}

  Delete "$LOCALAPPDATA\com.nola.assistant.windows\installer-shutdown"
  Pop $R0
  Pop $2
  Pop $1
  Pop $0
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro NOLA_SHUTDOWN_DESKTOP
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro NOLA_SHUTDOWN_DESKTOP
!macroend

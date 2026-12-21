!include "Win\RestartManager.nsh"

; The desktop process owns the bundled host and model server through a
; kill-on-close Job Object. Never target standalone nola.exe processes by name.
!macro NOLA_SHUTDOWN_DESKTOP
  ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    Push $0
    Push $1
    Push $R0
    StrCpy $1 "1"
    ; Signal nola-desktop.exe to exit cleanly on WM_CLOSE instead of hiding to the tray.
    CreateDirectory "$LOCALAPPDATA\com.nola.assistant.windows"
    FileOpen $0 "$LOCALAPPDATA\com.nola.assistant.windows\installer-shutdown" w
    ${If} $0 != ""
      FileWrite $0 "shutdown"
      FileClose $0
    ${EndIf}
    !insertmacro RestartManager_StartSession $R0
    ${If} $R0 != ""
      !insertmacro RestartManager_RegisterFile $R0 "$INSTDIR\${MAINBINARYNAME}.exe"
      ${If} $0 = 0
        !insertmacro RestartManager_Shutdown $R0
        ${If} $0 = 0
          StrCpy $1 "0"
        ${EndIf}
      ${EndIf}
      !insertmacro RestartManager_EndSession $R0
    ${EndIf}
    Delete "$LOCALAPPDATA\com.nola.assistant.windows\installer-shutdown"
    ${If} $1 != "0"
      nsExec::ExecToStack '"$SYSDIR\taskkill.exe" /F /IM "${MAINBINARYNAME}.exe"'
      Pop $0
      Pop $0
    ${EndIf}
    Pop $R0
    Pop $1
    Pop $0
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro NOLA_SHUTDOWN_DESKTOP
  ; Tauri's normal running-app check follows, including permission errors.
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro NOLA_SHUTDOWN_DESKTOP
!macroend

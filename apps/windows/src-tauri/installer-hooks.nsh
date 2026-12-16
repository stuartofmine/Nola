!include "Win\RestartManager.nsh"

; The desktop process owns the bundled host and model server through a
; kill-on-close Job Object. Never target standalone nola.exe processes by name.
!macro NSIS_HOOK_PREINSTALL
  ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    Push $0
    Push $R0
    !insertmacro RestartManager_StartSession $R0
    ${If} $R0 != ""
      !insertmacro RestartManager_RegisterFile $R0 "$INSTDIR\${MAINBINARYNAME}.exe"
      ${If} $0 = 0
        !insertmacro RestartManager_Shutdown $R0
      ${EndIf}
      !insertmacro RestartManager_EndSession $R0
    ${EndIf}
    Pop $R0
    Pop $0
  ${EndIf}
  ; Tauri's normal running-app check follows, including permission errors.
!macroend

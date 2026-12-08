; Use the application icon for the uninstaller executable and wizard as well.
!define MUI_UNICON "${TAURIDIR}\icons\icon.ico"

!macro NSIS_HOOK_PREINSTALL
  ; Stop any running DB Studio instance (and its child sidecar/WebView2 tree)
  ; so in-place upgrades overwrite files cleanly without requiring manual uninstall.
  nsExec::ExecToStack 'taskkill /F /T /IM db-studio-desktop.exe'
  Pop $0
  Pop $1
!macroend

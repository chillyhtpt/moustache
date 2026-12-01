; Moustache NSIS installer hooks (included by the Tauri NSIS template).
;
; - Stops Moustache and its bundled llama-server child before files are
;   replaced or removed. Only processes that run from $INSTDIR are stopped,
;   so a llama-server that the user runs for other tools is never touched.
; - User data lives in %LOCALAPPDATA%\com.moustache.desktop (models\ and
;   data\moustache.db), never in $INSTDIR, so upgrades keep every model.
;   The standard "Delete the application data" checkbox of the uninstaller
;   removes that folder. When it is checked, this hook also removes the
;   v2.0 alpha data folder %LOCALAPPDATA%\moustache\Moustache (that is
;   $INSTDIR\Moustache for a default per-user install).

!macro MOUSTACHE_STOP_PROCESSES
  DetailPrint "Stopping Moustache and the built-in AI runtime..."
  nsExec::Exec `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$d = [IO.Path]::GetFullPath('$INSTDIR'); Get-Process -Name llama-server,Moustache,moustache-desktop -ErrorAction SilentlyContinue | Where-Object { $$_.Path -and $$_.Path.StartsWith($$d, [StringComparison]::OrdinalIgnoreCase) } | Stop-Process -Force -ErrorAction SilentlyContinue"`
  Pop $0
  Sleep 400
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro MOUSTACHE_STOP_PROCESSES
!macroend

!macro NSIS_HOOK_POSTINSTALL
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro MOUSTACHE_STOP_PROCESSES
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    RMDir /r "$LOCALAPPDATA\moustache\Moustache"
    RMDir "$LOCALAPPDATA\moustache"
  ${EndIf}
!macroend

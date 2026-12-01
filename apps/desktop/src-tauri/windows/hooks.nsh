; Moustache NSIS installer hooks (included by the Tauri NSIS template).
;
; - Stops Moustache and its bundled llama-server child before files are
;   replaced or removed. Only processes that run from $INSTDIR are stopped,
;   so a llama-server that the user runs for other tools is never touched.
;   A running moustache-cli (for example an MCP server in a coding agent)
;   is stopped too, so its exe is never locked during an update.
; - User data lives in %LOCALAPPDATA%\com.moustache.desktop (models\ and
;   data\moustache.db), never in $INSTDIR, so upgrades keep every model.
;   The standard "Delete the application data" checkbox of the uninstaller
;   removes that folder. When it is checked, this hook also removes the
;   v2.0 alpha data folder %LOCALAPPDATA%\moustache\Moustache (that is
;   $INSTDIR\Moustache for a default per-user install).
; - Adds the install folder (with moustache-cli.exe) to the user PATH
;   (HKCU\Environment, no admin) and removes it on uninstall. The registry
;   value keeps its type (REG_EXPAND_SZ), so %USERPROFILE% entries keep
;   working. WM_SETTINGCHANGE tells Explorer and new terminals at once.

!macro MOUSTACHE_STOP_PROCESSES
  DetailPrint "Stopping Moustache and the built-in AI runtime..."
  nsExec::Exec `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$d = [IO.Path]::GetFullPath('$INSTDIR'); Get-Process -Name llama-server,Moustache,moustache-desktop,moustache-cli -ErrorAction SilentlyContinue | Where-Object { $$_.Path -and $$_.Path.StartsWith($$d, [StringComparison]::OrdinalIgnoreCase) } | Stop-Process -Force -ErrorAction SilentlyContinue"`
  Pop $0
  Sleep 400
!macroend

!macro MOUSTACHE_PATH_ADD
  DetailPrint "Adding Moustache to your PATH (moustache-cli)..."
  nsExec::Exec `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$d = [IO.Path]::GetFullPath('$INSTDIR').TrimEnd('\'); $$k = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment'); $$v = [string]$$k.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); $$kind = if ($$v) { $$k.GetValueKind('Path') } else { [Microsoft.Win32.RegistryValueKind]::ExpandString }; $$parts = @($$v -split ';' | Where-Object { $$_ -ne '' }); if (-not ($$parts | Where-Object { $$_.TrimEnd('\') -ieq $$d })) { $$k.SetValue('Path', (($$parts + $$d) -join ';'), $$kind) }; $$k.Close()"`
  Pop $0
  SendMessage 0xFFFF 0x1A 0 "STR:Environment" /TIMEOUT=5000
!macroend

!macro MOUSTACHE_PATH_REMOVE
  DetailPrint "Removing Moustache from your PATH..."
  nsExec::Exec `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$d = [IO.Path]::GetFullPath('$INSTDIR').TrimEnd('\'); $$k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $$true); if ($$k) { $$v = [string]$$k.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); if ($$v) { $$kind = $$k.GetValueKind('Path'); $$parts = @($$v -split ';' | Where-Object { $$_ -ne '' -and $$_.TrimEnd('\') -ine $$d }); $$k.SetValue('Path', ($$parts -join ';'), $$kind) }; $$k.Close() }"`
  Pop $0
  SendMessage 0xFFFF 0x1A 0 "STR:Environment" /TIMEOUT=5000
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro MOUSTACHE_STOP_PROCESSES
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro MOUSTACHE_PATH_ADD
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro MOUSTACHE_STOP_PROCESSES
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    !insertmacro MOUSTACHE_PATH_REMOVE
  ${EndIf}
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    RMDir /r "$LOCALAPPDATA\moustache\Moustache"
    RMDir "$LOCALAPPDATA\moustache"
  ${EndIf}
!macroend

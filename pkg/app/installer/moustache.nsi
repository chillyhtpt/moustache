; The installer of Moustache for one user. It needs no administrator rights, asks nothing and sends nothing.
;   makensis -DVERSION=1.0.0 -DPROGRAM=C:\path\to\files -DOUTPUT=C:\path\to\setup.exe moustache.nsi
; It copies all files of PROGRAM, and then opens Moustache. The models and the speech libraries are not in it.
; Moustache updates itself without this installer (pkg/app/updates.blood).
; NSIS is the only language that makes this installer, so this file is not Blood.

Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include "LogicLib.nsh"
!include "x64.nsh"

!ifndef PROGRAM
  !error "Give the folder with the files of the program: -DPROGRAM=path"
!endif
!ifndef VERSION
  !error "Give the version: -DVERSION=1.0.0"
!endif
!ifndef OUTPUT
  !define OUTPUT "Moustache_${VERSION}_x64-setup.exe"
!endif

; pkg/platform/win/computer.blood writes the version of an update to the same key.
!define APP_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\com.moustache.app"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define PINNED "$APPDATA\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"
!define DATA "$LOCALAPPDATA\com.moustache.desktop"

Name "Moustache"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\Moustache"
Icon "${__FILEDIR__}\icon.ico"
UninstallIcon "${__FILEDIR__}\icon.ico"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Moustache"
VIAddVersionKey "FileDescription" "Moustache"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "MIT license"

UninstPage uninstConfirm
UninstPage instfiles

Var StartsWithWindows
; 1 when the user started the installer without "/S".
Var IsSeen
Var Card

; A message of Windows shows also when the installer has no window of its own.
!macro TELL TEXT
  ${If} $IsSeen = 1
    System::Call 'user32::MessageBoxW(p 0, w "${TEXT}", w "Moustache", i 0x10030)'
  ${EndIf}
!macroend

Function .onInit
  StrCpy $IsSeen 1
  ${If} ${Silent}
    StrCpy $IsSeen 0
  ${EndIf}
  ${IfNot} ${RunningX64}
    !insertmacro TELL "Moustache needs 64-bit Windows."
    SetErrorLevel 2
    Abort
  ${EndIf}
  ; The normal window of NSIS never shows. The card takes its place.
  SetSilent silent
  ${If} $IsSeen = 1
    Call ShowCard
  ${EndIf}
FunctionEnd

; A picture with round corners in the middle of the screen: 380 x 220.
Function ShowCard
  InitPluginsDir
  File "/oname=$PLUGINSDIR\card.bmp" "${__FILEDIR__}\card.bmp"
  System::Call 'user32::LoadImageW(p 0, w "$PLUGINSDIR\card.bmp", i 0, i 0, i 0, i 0x10) p .r1'
  System::Call 'user32::GetSystemMetrics(i 0) i .r2'
  System::Call 'user32::GetSystemMetrics(i 1) i .r3'
  IntOp $2 $2 - 380
  IntOp $2 $2 / 2
  IntOp $3 $3 - 220
  IntOp $3 $3 / 2
  ; `WS_EX_TOPMOST | WS_EX_TOOLWINDOW`, `WS_POPUP | SS_BITMAP`
  System::Call 'user32::CreateWindowExW(i 0x88, w "STATIC", w "Moustache setup", i 0x8000000E, i r2, i r3, i 380, i 220, p 0, p 0, p 0, p 0) p .r4'
  StrCpy $Card $4
  System::Call 'user32::SendMessageW(p r4, i 0x172, p 0, p r1)'
  System::Call 'gdi32::CreateRoundRectRgn(i 0, i 0, i 381, i 221, i 36, i 36) p .r5'
  System::Call 'user32::SetWindowRgn(p r4, p r5, i 1)'
  System::Call 'user32::ShowWindow(p r4, i 4)'
  System::Call 'user32::UpdateWindow(p r4)'
FunctionEnd

; Asks the copy that runs to save its data and end. Moustache holds this mutex while it runs. After 45 seconds nothing changes.
!macro END_MOUSTACHE PROGRAM_FILE
  StrCpy $1 0
  ${Do}
    System::Call 'kernel32::OpenMutexW(i 0x100000, i 0, w "Local\com.moustache.desktop") p .r0'
    ${If} $0 P= 0
      ${ExitDo}
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r0)'
    ${If} $1 = 0
    ${AndIf} ${FileExists} "${PROGRAM_FILE}"
      Exec '"${PROGRAM_FILE}" --quit'
    ${EndIf}
    IntOp $1 $1 + 1
    ${If} $1 > 300
      SetErrorLevel 2
      !insertmacro TELL "Moustache still works. Quit Moustache, and then try again."
      Quit
    ${EndIf}
    Sleep 150
  ${Loop}
!macroend

; Windows can rename a program that runs. Claude Code can still use the old command line. Moustache deletes the old files later.
!macro SET_ASIDE FILE_NAME
  ${If} ${FileExists} "$INSTDIR\${FILE_NAME}"
    Delete "$INSTDIR\${FILE_NAME}.old"
    Delete "$INSTDIR\${FILE_NAME}"
    ${If} ${FileExists} "$INSTDIR\${FILE_NAME}"
      Rename "$INSTDIR\${FILE_NAME}" "$INSTDIR\${FILE_NAME}.old"
    ${EndIf}
  ${EndIf}
!macroend

; The PATH of a user can be longer than a text of NSIS, so PowerShell changes it. The kind of the value stays.
!macro CHANGE_PATH NEW_PARTS
  nsExec::Exec `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$d = '$INSTDIR'; $$k = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment'); $$v = [string]$$k.GetValue('Path', '', 'DoNotExpandEnvironmentNames'); $$kind = if ($$v) { $$k.GetValueKind('Path') } else { 'ExpandString' }; $$rest = @($$v -split ';' | Where-Object { $$_ -ne '' -and $$_.TrimEnd('\') -ine $$d }); $$k.SetValue('Path', ((${NEW_PARTS}) -join ';'), $$kind); $$k.Close()"`
  Pop $0
  SendMessage 0xFFFF 0x1A 0 "STR:Environment" /TIMEOUT=2000
!macroend

; The speech libraries of an earlier version are the same files, so nobody downloads them again.
!macro KEEP_LIBRARY FILE_NAME
  ${If} ${FileExists} "$R0\${FILE_NAME}"
  ${AndIfNot} ${FileExists} "${DATA}\models\libraries\${FILE_NAME}"
    CreateDirectory "${DATA}\models\libraries"
    Rename "$R0\${FILE_NAME}" "${DATA}\models\libraries\${FILE_NAME}"
  ${EndIf}
!macroend

; Removes an earlier program with its own uninstaller. The data of the user stays.
Function RemoveEarlier
  ; $R0 is the folder, and $R1 is the name of the uninstall key.
  ${If} $R0 != ""
  ${AndIf} $R0 != $INSTDIR
  ${AndIf} ${FileExists} "$R0\uninstall.exe"
    ExecWait '"$R0\uninstall.exe" /S _?=$R0'
    Delete "$R0\uninstall.exe"
    RMDir "$R0"
  ${EndIf}
  DeleteRegKey HKCU "${UNINSTALL}\$R1"
FunctionEnd

; A button on the taskbar keeps the program and the picture of its shortcut.
!macro RENEW_PIN SHORTCUT
  ${If} ${FileExists} "${PINNED}\${SHORTCUT}.lnk"
    Delete "${PINNED}\${SHORTCUT}.lnk"
    CreateShortcut "${PINNED}\${SHORTCUT}.lnk" "$INSTDIR\Moustache.exe" "" "$INSTDIR\Moustache.exe" 0
  ${EndIf}
!macroend

Section
  SetShellVarContext current
  ReadRegStr $R0 HKCU "${UNINSTALL}\Moustache 3" "InstallLocation"
  ${If} ${FileExists} "$INSTDIR\Moustache.exe"
    StrCpy $R2 "$INSTDIR\Moustache.exe"
  ${Else}
    StrCpy $R2 "$R0\Moustache.exe"
  ${EndIf}
  !insertmacro END_MOUSTACHE $R2

  ; The uninstallers below remove this value.
  ReadRegStr $StartsWithWindows HKCU "${RUN_KEY}" "Moustache"

  ; The previews with the name "Moustache 3".
  !insertmacro KEEP_LIBRARY "litert-lm.dll"
  !insertmacro KEEP_LIBRARY "dxcompiler.dll"
  !insertmacro KEEP_LIBRARY "dxil.dll"
  !insertmacro KEEP_LIBRARY "sherpa-onnx-c-api.dll"
  !insertmacro KEEP_LIBRARY "onnxruntime.dll"
  StrCpy $R1 "Moustache 3"
  Call RemoveEarlier
  ; The first Moustache. Its values have quotation marks.
  ReadRegStr $R0 HKCU "${UNINSTALL}\Moustache" "InstallLocation"
  StrCpy $R3 $R0 1
  ${If} $R3 == '"'
    StrCpy $R0 $R0 -1 1
  ${EndIf}
  StrCpy $R1 "Moustache"
  Call RemoveEarlier

  SetOutPath "$INSTDIR"
  !insertmacro SET_ASIDE "Moustache.exe"
  !insertmacro SET_ASIDE "moustache-cli.exe"
  ; The command line can still use the recognizer.
  !insertmacro SET_ASIDE "moustache-ears.exe"
  !insertmacro SET_ASIDE "vcruntime140.dll"
  File "${PROGRAM}\*.*"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$SMPROGRAMS\Moustache.lnk" "$INSTDIR\Moustache.exe" "" "$INSTDIR\Moustache.exe" 0
  !insertmacro RENEW_PIN "Moustache 3"
  !insertmacro RENEW_PIN "Moustache"
  ${If} $StartsWithWindows != ""
    WriteRegStr HKCU "${RUN_KEY}" "Moustache" '"$INSTDIR\Moustache.exe" --background'
  ${EndIf}
  WriteRegStr HKCU "${APP_KEY}" "DisplayName" "Moustache"
  WriteRegStr HKCU "${APP_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${APP_KEY}" "DisplayIcon" "$INSTDIR\Moustache.exe"
  WriteRegStr HKCU "${APP_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${APP_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${APP_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${APP_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${APP_KEY}" "NoRepair" 1
  ; `SHCNE_ASSOCCHANGED`: Explorer and the taskbar read the pictures of the programs again.
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0x1000, p 0, p 0)'

  ; Moustache opens now, and the slow step comes after it.
  ${If} $IsSeen = 1
    Exec '"$INSTDIR\Moustache.exe"'
    Sleep 900
    StrCpy $4 $Card
    System::Call 'user32::DestroyWindow(p r4)'
  ${EndIf}
  !insertmacro CHANGE_PATH "$$rest + $$d"
SectionEnd

Function un.onInit
  StrCpy $IsSeen 1
  ${If} ${Silent}
    StrCpy $IsSeen 0
  ${EndIf}
FunctionEnd

Section "Uninstall"
  SetShellVarContext current
  !insertmacro END_MOUSTACHE "$INSTDIR\Moustache.exe"
  !insertmacro CHANGE_PATH "$$rest"
  DeleteRegValue HKCU "${RUN_KEY}" "Moustache"
  ; The program of Claude Code can still run. Windows deletes its file at the next start of the computer.
  Delete /REBOOTOK "$INSTDIR\moustache-cli.exe"
  Delete /REBOOTOK "$INSTDIR\moustache-ears.exe"
  Delete /REBOOTOK "$INSTDIR\vcruntime140.dll"
  Delete /REBOOTOK "$INSTDIR\Moustache.exe"
  Delete "$INSTDIR\*.old"
  Delete "$INSTDIR\*.ttf"
  Delete "$INSTDIR\tray.png"
  Delete "$INSTDIR\window.png"
  Delete "$INSTDIR\FONTS-LICENSE.txt"
  Delete "$INSTDIR\moustache-ears-licenses.txt"
  Delete "$INSTDIR\test-en.wav"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Moustache.lnk"
  Delete "${PINNED}\Moustache.lnk"
  DeleteRegKey HKCU "${APP_KEY}"
SectionEnd

; The installer of Moustache 3 for one user. It needs no administrator rights and sends nothing.
; It uses the pictures and the hooks of version 2, and does not change version 2 or its data.
;
; Put the files of the program in one folder, and give the full path of that folder:
;   makensis -DVERSION=3.0.0 -DPROGRAM=C:\path\to\files -DOUTPUT=C:\path\to\setup.exe moustache.nsi
; Moustache starts the installer of a new version with "/UPDATE" (pkg/app/updates.blood). Version 3.1.0 and older also give "/S". The installer then waits
; until Moustache ended, installs without questions, and starts Moustache again.
; The folder must have Moustache.exe, moustache-cli.exe and the libraries that native_archives in
; pkg/speech/catalog.blood gives for Windows, and vcruntime140.dll. The models are not in the installer. Moustache downloads them.
; NSIS is the only language that makes this installer, so this file is not Blood.

Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"

!ifndef PROGRAM
  !error "Give the folder with the files of the program: -DPROGRAM=path"
!endif
!ifndef VERSION
  !error "Give the version: -DVERSION=3.0.0"
!endif
!ifndef OUTPUT
  !define OUTPUT "Moustache_${VERSION}_x64-setup.exe"
!endif

!define V2 "${__FILEDIR__}\..\..\..\apps\desktop\src-tauri"
; The letters, the logo and the icons of the windows.
!define LOOK "${__FILEDIR__}\..\look"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Moustache 3"

Name "Moustache 3"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\Moustache 3"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
AllowSkipFiles off

Var IsUpdate

; The hooks of version 2 read these. This installer never removes the data of the user.
Var UpdateMode
Var DeleteAppDataCheckboxState
!include "${V2}\windows\hooks.nsh"

!define MUI_ICON "${V2}\icons\icon.ico"
!define MUI_UNICON "${V2}\icons\icon.ico"
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_BITMAP "${V2}\windows\nsis-header.bmp"
!define MUI_WELCOMEFINISHPAGE_BITMAP "${V2}\windows\nsis-sidebar.bmp"
!define MUI_FINISHPAGE_RUN "$INSTDIR\Moustache.exe"

; An update has no questions: only the page with the progress shows, and it closes by itself.
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipInUpdate
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipInUpdate
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function SkipInUpdate
  ${If} $IsUpdate = 1
    Abort
  ${EndIf}
FunctionEnd

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "Moustache needs 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
  StrCpy $IsUpdate 0
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/UPDATE" $R1
  ${IfNot} ${Errors}
    StrCpy $IsUpdate 1
    SetAutoClose true
  ${EndIf}
FunctionEnd

; Moustache holds this mutex while it runs (pkg/platform/win/computer.blood). It can still write the words of a meeting,
; so the installer waits a maximum of 10 minutes and then changes nothing.
; Stops the programs that run from the folder of version 3, and no others. The hook of version 2 cannot do this: NSIS starts
; the 32-bit PowerShell, and its Get-Process does not see the path of a 64-bit program. CIM does.
; Windows keeps the file of a program locked until the program is completely gone. After 30 seconds nothing changes.
!macro REMOVE_OLD_PROGRAM
  nsExec::Exec `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$d = '$INSTDIR\'; Get-CimInstance Win32_Process | Where-Object { ($$_.Name -eq 'Moustache.exe' -or $$_.Name -eq 'moustache-cli.exe') -and $$_.ExecutablePath -and $$_.ExecutablePath.StartsWith($$d, [StringComparison]::OrdinalIgnoreCase) } | ForEach-Object { Stop-Process -Id $$_.ProcessId -Force -ErrorAction SilentlyContinue }"`
  Pop $0
  StrCpy $1 0
  ${Do}
    Delete "$INSTDIR\Moustache.exe"
    ${IfNot} ${FileExists} "$INSTDIR\Moustache.exe"
      ${ExitDo}
    ${EndIf}
    IntOp $1 $1 + 1
    ${If} $1 > 60
      SetErrorLevel 2
      MessageBox MB_ICONSTOP "Close Moustache and try again." /SD IDOK
      Quit
    ${EndIf}
    Sleep 500
  ${Loop}
!macroend

Function WaitForMoustache
  StrCpy $1 0
  ${Do}
    System::Call 'kernel32::OpenMutexW(i 0x100000, i 0, w "Local\com.moustache.desktop") p .r0'
    ${If} $0 = 0
      ${ExitDo}
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r0)'
    IntOp $1 $1 + 1
    ${If} $1 > 1200
      SetErrorLevel 2
      Quit
    ${EndIf}
    Sleep 500
  ${Loop}
FunctionEnd

Section
  SetShellVarContext current
  ${If} $IsUpdate = 1
    DetailPrint "Moustache saves your words and closes."
    Call WaitForMoustache
  ${EndIf}
  !insertmacro REMOVE_OLD_PROGRAM
  SetOutPath "$INSTDIR"
  File "${PROGRAM}\Moustache.exe"
  File "${PROGRAM}\moustache-cli.exe"
  File "${PROGRAM}\litert-lm.dll"
  File "${PROGRAM}\dxcompiler.dll"
  File "${PROGRAM}\dxil.dll"
  File "${PROGRAM}\sherpa-onnx-c-api.dll"
  File "${PROGRAM}\onnxruntime.dll"
  File "${PROGRAM}\vcruntime140.dll"
  File "${V2}\icons\tray.png"
  File "${V2}\icons\icon.ico"
  File "${LOOK}\window.png"
  File "${LOOK}\NunitoSans-Regular.ttf"
  File "${LOOK}\NunitoSans-SemiBold.ttf"
  File "${LOOK}\Grandstander-Bold.ttf"
  File "${LOOK}\MoustacheMarks.ttf"
  File "${LOOK}\FONTS-LICENSE.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Moustache 3.lnk" "$INSTDIR\Moustache.exe" "" "$INSTDIR\icon.ico"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Moustache 3"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  !insertmacro NSIS_HOOK_POSTINSTALL
  ${If} $IsUpdate = 1
    Exec '"$INSTDIR\Moustache.exe"'
  ${EndIf}
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  StrCpy $UpdateMode 0
  StrCpy $DeleteAppDataCheckboxState 0
  !insertmacro REMOVE_OLD_PROGRAM
  ; Version 2 uses the same name for the start with Windows. Remove the value only when it starts this copy.
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Moustache"
  StrLen $1 '"$INSTDIR\'
  StrCpy $2 $0 $1
  ${If} $2 == '"$INSTDIR\'
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Moustache"
  ${EndIf}
  Delete "$INSTDIR\moustache-cli.exe"
  Delete "$INSTDIR\litert-lm.dll"
  Delete "$INSTDIR\dxcompiler.dll"
  Delete "$INSTDIR\dxil.dll"
  Delete "$INSTDIR\sherpa-onnx-c-api.dll"
  Delete "$INSTDIR\onnxruntime.dll"
  Delete "$INSTDIR\vcruntime140.dll"
  Delete "$INSTDIR\tray.png"
  Delete "$INSTDIR\icon.ico"
  Delete "$INSTDIR\window.png"
  Delete "$INSTDIR\NunitoSans-Regular.ttf"
  Delete "$INSTDIR\NunitoSans-SemiBold.ttf"
  Delete "$INSTDIR\Grandstander-Bold.ttf"
  Delete "$INSTDIR\MoustacheMarks.ttf"
  Delete "$INSTDIR\FONTS-LICENSE.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Moustache 3.lnk"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  !insertmacro NSIS_HOOK_POSTUNINSTALL
SectionEnd

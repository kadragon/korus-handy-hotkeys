Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include LogicLib.nsh

!ifndef APP_ID
!define APP_ID "KorusHandyHotkeys"
!endif
!define APP_NAME "KORUS Handy Hotkeys"
!define APP_EXE "korus-handy-hotkeys.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

Name "${APP_NAME}"
OutFile "${PACKAGE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_ID}"
ShowInstDetails show
ShowUninstDetails show

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "FileDescription" "${APP_NAME} installer"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "KORUS Handy Hotkeys contributors"

Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

!macro RequireStopped
  ${If} ${FileExists} "$LOCALAPPDATA\${APP_ID}\instance.lock"
    System::Call 'kernel32::CreateFileW(w "$LOCALAPPDATA\${APP_ID}\instance.lock", i 0x80000000, i 0, p 0, i 3, i 0, p 0) p.r0'
    ${If} $0 == -1
      MessageBox MB_ICONEXCLAMATION "Exit ${APP_NAME} from the tray and try again." /SD IDOK
      SetErrorLevel 2
      Abort
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r0)'
  ${EndIf}
!macroend

Section "Install"
  SetShellVarContext current
  SetRegView 64
  !insertmacro RequireStopped
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File "/oname=${APP_EXE}" "${INPUT_EXE}"
  SetOutPath "$INSTDIR"
  ClearErrors
  GetTempFileName $0 "$INSTDIR"
  IfErrors failed
  CopyFiles /SILENT "$PLUGINSDIR\${APP_EXE}" "$0"
  IfErrors replace_failed
  System::Call 'kernel32::MoveFileExW(w r0, w "$INSTDIR\${APP_EXE}", i 9) i.r1'
  StrCmp $1 0 replace_failed
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  IfErrors failed
  CreateShortcut "$SMPROGRAMS\${APP_ID}.lnk" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '$\"$INSTDIR\Uninstall.exe$\"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  IfErrors failed
  Goto installed
replace_failed:
  Delete "$0"
failed:
  MessageBox MB_ICONEXCLAMATION "The installation could not be completed." /SD IDOK
  SetErrorLevel 1
  Abort
installed:
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  SetRegView 64
  !insertmacro RequireStopped
  ClearErrors
  Delete "$INSTDIR\${APP_EXE}"
  ${If} ${Errors}
    MessageBox MB_ICONEXCLAMATION "The installed executable could not be removed." /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}
  ReadRegStr $0 HKCU "${RUN_KEY}" "${APP_ID}"
  ${If} $0 == '$\"$INSTDIR\${APP_EXE}$\"'
    DeleteRegValue HKCU "${RUN_KEY}" "${APP_ID}"
  ${EndIf}
  Delete "$SMPROGRAMS\${APP_ID}.lnk"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd

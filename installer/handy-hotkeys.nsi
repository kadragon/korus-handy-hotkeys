Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include LogicLib.nsh
!include FileFunc.nsh

!ifndef APP_ID
!define APP_ID "KorusHandyHotkeys"
!endif
!define APP_NAME "KORUS Handy Hotkeys"
!define APP_EXE "korus-handy-hotkeys.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
Var UpdateFromVersion

Name "${APP_NAME}"
Icon "${__FILEDIR__}\..\assets\app.ico"
UninstallIcon "${__FILEDIR__}\..\assets\app.ico"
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
  CreateDirectory "$LOCALAPPDATA\${APP_ID}"
  System::Call 'kernel32::CreateFileW(w "$LOCALAPPDATA\${APP_ID}\instance.lock", i 0xC0000000, i 0, p 0, i 4, i 0x80, p 0) p.r9'
  ${If} $9 == -1
      MessageBox MB_ICONEXCLAMATION "Exit ${APP_NAME} from the tray and try again." /SD IDOK
      SetErrorLevel 2
      Abort
  ${EndIf}
!macroend

Function WaitForHelper
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} "$0" "/WAITHELPER" $1
  ${If} ${Errors}
    ClearErrors
    Return
  ${EndIf}
  ${GetOptions} "$0" "/FROMVERSION=" $UpdateFromVersion
  ${If} ${Errors}
    Goto wait_failed
  ${EndIf}
  System::Call 'kernel32::GetStdHandle(i -10) p.r2'
  ${If} $2 == 0
  ${OrIf} $2 == -1
    Goto wait_failed
  ${EndIf}
  System::Call 'kernel32::WaitForSingleObject(p r2, i 30000) i.r3'
  ${If} $3 != 0
    Goto wait_failed
  ${EndIf}
  System::Call 'kernel32::GetExitCodeProcess(p r2, *i .r4) i.r3'
  System::Call 'kernel32::CloseHandle(p r2)'
  ${If} $3 == 0
  ${OrIf} $4 != 0
    Goto wait_failed
  ${EndIf}
  System::Call 'user32::GetSystemMetrics(i 8192) i.r3'
  ${If} $3 == 0
    Return
  ${EndIf}
wait_failed:
  MessageBox MB_ICONEXCLAMATION "The tray helper did not stop. Try again after it exits." /SD IDOK
  SetErrorLevel 2
  Abort
FunctionEnd

Section "Install"
  SetShellVarContext current
  SetRegView 64
  Call WaitForHelper
  !insertmacro RequireStopped
  ${If} $UpdateFromVersion != ""
    ReadRegStr $0 HKCU "${UNINSTALL_KEY}" "DisplayVersion"
    ReadRegStr $1 HKCU "${UNINSTALL_KEY}" "InstallLocation"
    ${If} $0 != $UpdateFromVersion
    ${OrIf} $1 != $INSTDIR
      MessageBox MB_ICONEXCLAMATION "The installed version or location changed. Run the update again from the tray." /SD IDOK
      SetErrorLevel 2
      Abort
    ${EndIf}
    IfFileExists "$INSTDIR\${APP_EXE}" +3
    SetErrorLevel 2
    Abort
  ${EndIf}
  ClearErrors
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  IfErrors failed
  File "/oname=${APP_EXE}" "${INPUT_EXE}"
  IfErrors failed
  SetOutPath "$INSTDIR"
  IfErrors failed
  ReadRegStr $4 HKCU "${UNINSTALL_KEY}" "DisplayVersion"
  StrCpy $2 ""
  StrCpy $5 ""
  ClearErrors
  GetTempFileName $0 "$INSTDIR"
  IfErrors failed
  System::Call 'kernel32::CopyFileW(w "$PLUGINSDIR\${APP_EXE}", w r0, i 0) i.r1'
  StrCmp $1 0 replace_failed
  IfFileExists "$INSTDIR\${APP_EXE}" 0 replace
  GetTempFileName $2 "$INSTDIR"
  IfErrors replace_failed
  System::Call 'kernel32::CopyFileW(w "$INSTDIR\${APP_EXE}", w r2, i 0) i.r1'
  StrCmp $1 0 replace_failed
replace:
  GetTempFileName $5 "$INSTDIR"
  IfErrors replace_failed
  WriteUninstaller "$5"
  IfErrors replace_failed
  System::Call 'kernel32::MoveFileExW(w r0, w "$INSTDIR\${APP_EXE}", i 9) i.r1'
  StrCmp $1 0 replace_failed
  System::Call 'kernel32::MoveFileExW(w r5, w "$INSTDIR\Uninstall.exe", i 9) i.r1'
  StrCmp $1 0 rollback
  CreateShortcut "$SMPROGRAMS\${APP_ID}.lnk" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '$\"$INSTDIR\Uninstall.exe$\"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  IfErrors rollback
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  IfErrors rollback
  ${If} $2 != ""
    Delete "$2"
  ${EndIf}
  Goto installed
rollback:
  Delete "$5"
  ${If} $2 != ""
    System::Call 'kernel32::MoveFileExW(w r2, w "$INSTDIR\${APP_EXE}", i 9) i.r1'
  ${ElseIf} $4 == ""
    Delete "$INSTDIR\${APP_EXE}"
    Delete "$INSTDIR\Uninstall.exe"
    Delete "$SMPROGRAMS\${APP_ID}.lnk"
    DeleteRegKey HKCU "${UNINSTALL_KEY}"
  ${EndIf}
  Goto failed
replace_failed:
  Delete "$0"
  ${If} $5 != ""
    Delete "$5"
  ${EndIf}
  ${If} $2 != ""
    Delete "$2"
  ${EndIf}
failed:
  MessageBox MB_ICONEXCLAMATION "The installation could not be completed." /SD IDOK
  SetErrorLevel 1
  Abort
installed:
  System::Call 'kernel32::CloseHandle(p r9)'
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  SetRegView 64
  !insertmacro RequireStopped
  ClearErrors
  Delete "$INSTDIR\${APP_EXE}"
  IfErrors uninstall_failed
  ReadRegStr $0 HKCU "${RUN_KEY}" "${APP_ID}"
  ClearErrors
  ${If} $0 == '$\"$INSTDIR\${APP_EXE}$\"'
    DeleteRegValue HKCU "${RUN_KEY}" "${APP_ID}"
    IfErrors uninstall_failed
  ${EndIf}
  Delete "$SMPROGRAMS\${APP_ID}.lnk"
  IfErrors uninstall_failed
  ReadRegStr $0 HKCU "${UNINSTALL_KEY}" "DisplayName"
  ClearErrors
  ${If} $0 != ""
    DeleteRegKey HKCU "${UNINSTALL_KEY}"
    IfErrors uninstall_failed
  ${EndIf}
  Delete "$INSTDIR\Uninstall.exe"
  IfErrors uninstall_failed
  RMDir "$INSTDIR"
  System::Call 'kernel32::CloseHandle(p r9)'
  Goto uninstalled
uninstall_failed:
  MessageBox MB_ICONEXCLAMATION "The installation could not be fully removed." /SD IDOK
  SetErrorLevel 1
  Abort
uninstalled:
SectionEnd

Unicode true
RequestExecutionLevel user

!include "MUI2.nsh"

!define APP_ID "com.pandacover.browser"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_ID}"
!define MUTEX "Local\${APP_ID}.setup"

Name "Browser"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\Browser"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Browser"
VIAddVersionKey "FileDescription" "Browser Setup"
VIAddVersionKey "CompanyName" "pandacover"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Copyright pandacover"
SetCompressor /SOLID lzma

!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Var SetupMutex
Var Stage

Function .onInit
  SetShellVarContext current
  SetRegView 64
  StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Browser"
  StrCpy $Stage "$INSTDIR.installing"
  System::Call 'kernel32::CreateMutexW(p 0, i 0, w "${MUTEX}") p .r0 ?e'
  Pop $1
  StrCpy $SetupMutex $0
  StrCmp $0 0 busy
  StrCmp $1 183 busy ready
  busy:
    SetErrorLevel 1
    Abort
  ready:
FunctionEnd

Section "Browser"
  SetOutPath "$LOCALAPPDATA\Programs"
  # Recover an interrupted directory swap before starting a new one.
  IfFileExists "$INSTDIR\browser.exe" recover_done
  IfFileExists "$INSTDIR.previous\browser.exe" 0 recover_done
  ClearErrors
  Rename "$INSTDIR.previous" "$INSTDIR"
  IfErrors failed
  recover_done:
  ClearErrors
  RMDir /r "$Stage"
  RMDir /r "$INSTDIR.previous"
  ClearErrors
  SetOutPath "$Stage"
  File "${PAYLOAD}\browser.exe"
  File /r "${PAYLOAD}\ui"
  IfErrors failed
  FileOpen $0 "$Stage\version" w
  IfErrors failed
  FileWrite $0 "${VERSION}"
  FileClose $0
  IfErrors failed
  WriteUninstaller "$Stage\Uninstall.exe"
  IfErrors failed
  SetOutPath "$LOCALAPPDATA\Programs"

  # A running copy can keep its directory locked. Leave it intact and allow a retry.
  IfFileExists "$INSTDIR\browser.exe" 0 commit
  ClearErrors
  Rename "$INSTDIR" "$INSTDIR.previous"
  IfErrors failed
  commit:
  ClearErrors
  Rename "$Stage" "$INSTDIR"
  IfErrors rollback

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Browser"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "pandacover"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\browser.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  CreateShortcut "$SMPROGRAMS\Browser.lnk" "$INSTDIR\browser.exe"
  RMDir /r "$INSTDIR.previous"
  Goto done

  rollback:
    Rename "$INSTDIR.previous" "$INSTDIR"
  failed:
    SetOutPath "$LOCALAPPDATA\Programs"
    RMDir /r "$Stage"
    SetErrorLevel 1
    MessageBox MB_OK|MB_ICONSTOP "Browser setup couldn't finish. Close Browser and try again." /SD IDOK
    Abort
  done:
SectionEnd

Function .onInstSuccess
  # Silent installation leaves relaunching to the updater.
  IfSilent done
  Exec '"$INSTDIR\browser.exe"'
  done:
FunctionEnd

Function un.onInit
  SetShellVarContext current
  SetRegView 64
  StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Browser"
  System::Call 'kernel32::CreateMutexW(p 0, i 0, w "${MUTEX}") p .r0 ?e'
  Pop $1
  StrCpy $SetupMutex $0
  StrCmp $0 0 busy
  StrCmp $1 183 busy ready
  busy:
    SetErrorLevel 1
    Abort
  ready:
FunctionEnd

Section "Uninstall"
  ClearErrors
  Delete "$INSTDIR\browser.exe"
  IfErrors busy
  Delete "$SMPROGRAMS\Browser.lnk"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  RMDir /r "$INSTDIR\ui"
  Delete "$INSTDIR\version"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Goto done

  busy:
    SetErrorLevel 1
    MessageBox MB_OK|MB_ICONSTOP "Close Browser before uninstalling it." /SD IDOK
    Abort
  done:
SectionEnd

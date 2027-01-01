Unicode true
!include "MUI2.nsh"
Name "SnapTr"
OutFile "SnapTr-Setup.exe"
VIProductVersion "1.0.0.0"
VIAddVersionKey "ProductName" "SnapTr"
VIAddVersionKey "FileDescription" "SnapTr screenshot OCR and translation"
VIAddVersionKey "FileVersion" "1.0.0"
VIAddVersionKey "ProductVersion" "1.0.0"
VIAddVersionKey "LegalCopyright" "SnapTr"
InstallDir "$LOCALAPPDATA\Programs\SnapTr"
RequestExecutionLevel user
!define UN "Software\Microsoft\Windows\CurrentVersion\Uninstall\SnapTr"
!define MUI_ICON "app.ico"
!define MUI_UNICON "app.ico"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\snaptr.exe"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Russian"
Section
  SetOutPath "$INSTDIR"
  File "snaptr.exe"
  WriteRegStr HKCU "${UN}" "DisplayIcon" "$INSTDIR\snaptr.exe"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\SnapTr.lnk" "$INSTDIR\snaptr.exe"
  CreateShortcut "$DESKTOP\SnapTr.lnk" "$INSTDIR\snaptr.exe"
  WriteRegStr HKCU "${UN}" "DisplayName" "SnapTr"
  WriteRegStr HKCU "${UN}" "UninstallString" '"$INSTDIR\uninstall.exe"'
SectionEnd
Section "Uninstall"
  Delete "$INSTDIR\snaptr.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\SnapTr.lnk"
  Delete "$DESKTOP\SnapTr.lnk"
  DeleteRegKey HKCU "${UN}"
SectionEnd

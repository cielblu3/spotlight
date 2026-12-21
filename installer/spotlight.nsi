; Installs Spotlight for every user of the PC. Build with installer\build.ps1.
Unicode true
!include MUI2.nsh
!include x64.nsh
!include WinVer.nsh
!include FileFunc.nsh
!include LogicLib.nsh
!include Sections.nsh

!ifndef VERSION
  !error "Pass /DVERSION=x.y.z"
!endif
!define UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\Spotlight"
!define SERVICE "SpotlightLauncher"
Var HadService

Name "Spotlight"
BrandingText "Spotlight ${VERSION}"
SetCompressor /SOLID lzma
ManifestDPIAware true
ManifestSupportedOS all
VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "Spotlight"
VIAddVersionKey FileDescription "Spotlight Setup"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey LegalCopyright ""

!ifdef TEST
  ; Unelevated dry run: same steps, but per-user locations.
  RequestExecutionLevel user
  OutFile "${OUT}"
  InstallDir "${TEST}"
  !define ROOT HKCU
  !define WHO current
!else
  RequestExecutionLevel admin
  OutFile "${OUT}"
  InstallDir "$PROGRAMFILES64\Spotlight"
  !define ROOT HKLM
  !define WHO all
!endif

!define MUI_ICON "..\res\app.ico"
!define MUI_UNICON "..\res\app.ico"
!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!ifndef TEST
  !define MUI_COMPONENTSPAGE_NODESC
  !insertmacro MUI_PAGE_COMPONENTS
!endif
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Open Spotlight now"
!define MUI_FINISHPAGE_RUN_FUNCTION Launch
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Setup runs as administrator. Going through Explorer starts Spotlight as the
; signed-in user, so the apps it opens don't inherit administrator rights.
Function Launch
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\Spotlight.exe"'
FunctionEnd

!macro CloseRunning
  ; Settings are saved as they change, so ending the program loses nothing.
  nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM Spotlight.exe'
  Pop $0
  ${If} $0 = 0
    Sleep 500
  ${EndIf}
!macroend

; Stops the service first, or it would start Spotlight again mid-upgrade.
!macro StopService
  !ifndef TEST
    nsExec::Exec '"$SYSDIR\net.exe" stop ${SERVICE}'
    Pop $0
  !endif
!macroend


Section "Spotlight" SecMain
  SectionIn RO
  !insertmacro StopService
  !insertmacro CloseRunning
  SetOutPath "$INSTDIR"
  File /oname=Spotlight.exe "..\target\release\spotlight.exe"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Spotlight.lnk" "$INSTDIR\Spotlight.exe"
  WriteRegStr ${ROOT} "${UNINST}" "DisplayName" "Spotlight"
  WriteRegStr ${ROOT} "${UNINST}" "DisplayVersion" "${VERSION}"
  WriteRegStr ${ROOT} "${UNINST}" "DisplayIcon" "$INSTDIR\Spotlight.exe"
  WriteRegStr ${ROOT} "${UNINST}" "Publisher" "Spotlight"
  WriteRegStr ${ROOT} "${UNINST}" "InstallLocation" "$INSTDIR"
  WriteRegStr ${ROOT} "${UNINST}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr ${ROOT} "${UNINST}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD ${ROOT} "${UNINST}" "NoModify" 1
  WriteRegDWORD ${ROOT} "${UNINST}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD ${ROOT} "${UNINST}" "EstimatedSize" $0
SectionEnd

!ifndef TEST
; Starts Spotlight for every user at sign-in, and again if it closes unexpectedly.
Section /o "Run as a system service (starts for every user, restarts if it closes)" SecService
  nsExec::Exec '"$INSTDIR\Spotlight.exe" --install-service'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONEXCLAMATION "The Spotlight service could not be set up. Spotlight itself is installed." /SD IDOK
  ${EndIf}
SectionEnd

Section "-RemoveService"
  ${IfNot} ${SectionIsSelected} ${SecService}
  ${AndIf} $HadService = 1
    nsExec::Exec '"$INSTDIR\Spotlight.exe" --uninstall-service'
    Pop $0
  ${EndIf}
SectionEnd
!endif

; After the sections, so their names are known.
Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_ICONSTOP "Spotlight needs 64-bit Windows 10 or 11." /SD IDOK
    Abort
  ${EndIf}
  SetRegView 64
  SetShellVarContext ${WHO}
  ; Upgrade in place.
  ReadRegStr $0 ${ROOT} "${UNINST}" "InstallLocation"
  ${If} $0 != ""
    StrCpy $INSTDIR $0
  ${EndIf}
  ; Keep the service choice from the last install; /SERVICE=1 or /SERVICE=0 overrides it.
  StrCpy $HadService 0
  !ifndef TEST
    nsExec::Exec '"$SYSDIR\sc.exe" query ${SERVICE}'
    Pop $0
    ${If} $0 = 0
      StrCpy $HadService 1
    ${EndIf}
    StrCpy $1 $HadService
    ${GetParameters} $2
    ClearErrors
    ${GetOptions} $2 "/SERVICE=" $3
    ${IfNot} ${Errors}
      StrCpy $1 $3
    ${EndIf}
    ${If} $1 = 1
      SectionSetFlags ${SecService} ${SF_SELECTED}
    ${Else}
      SectionSetFlags ${SecService} 0
    ${EndIf}
  !endif
FunctionEnd

Function un.onInit
  SetRegView 64
  SetShellVarContext ${WHO}
FunctionEnd

Section Uninstall
  !ifndef TEST
    nsExec::Exec '"$INSTDIR\Spotlight.exe" --uninstall-service'
    Pop $0
  !endif
  !insertmacro CloseRunning
  ; Only our own files, then the folder if nothing else is in it.
  Delete "$INSTDIR\Spotlight.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Spotlight.lnk"
  DeleteRegKey ${ROOT} "${UNINST}"
  ; Remove "Start with Windows" for signed-in users, if it points at this copy.
  StrCpy $1 0
  ${Do}
    EnumRegKey $2 HKU "" $1
    ${If} $2 == ""
      ${Break}
    ${EndIf}
    ReadRegStr $3 HKU "$2\Software\Microsoft\Windows\CurrentVersion\Run" "Spotlight"
    ${If} $3 == '"$INSTDIR\Spotlight.exe" --hidden'
      DeleteRegValue HKU "$2\Software\Microsoft\Windows\CurrentVersion\Run" "Spotlight"
    ${EndIf}
    IntOp $1 $1 + 1
  ${Loop}
SectionEnd

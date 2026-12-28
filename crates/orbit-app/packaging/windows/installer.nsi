; Presenter Orbit installer. Compiled by scripts/package-gpui.mts with these defines:
;   VERSION (semver text), VERSIONNUM (a.b.c.d), OUTFILE, ICON, LICENSEFILE,
;   FILES_INSTALL and FILES_UNINSTALL (generated .nsh lists of the staged app files).
;
; It replaces the Tauri NSIS installer in place: same product name, publisher, registry keys, install directory,
; per-machine scope, shortcuts, and the /P /UPDATE /R command line of the Tauri updater.
Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma

!include MUI2.nsh
!include FileFunc.nsh
!include x64.nsh
!include LogicLib.nsh

!define MANUFACTURER "Orvion Lab"
!define PRODUCTNAME "Presenter Orbit"
!define MAINBINARY "Presenter Orbit.exe"
!define DEFAULTDIR "Orvionlab\PresenterOrbit"
!define DATADIR "Orvionlab\OrbitPresenter"
!define BUNDLEID "com.presenterorbit.desktop"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCTNAME}"
!define MANUPRODUCTKEY "Software\${MANUFACTURER}\${PRODUCTNAME}"
; Windows names the rules of its own prompt after the product, so this name must differ from it.
!define FIREWALLRULE "Presenter Orbit network control"
!define WEBVIEW2GUID "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"

Name "${PRODUCTNAME}"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\${DEFAULTDIR}"
RequestExecutionLevel admin
BrandingText "${MANUFACTURER}"

VIProductVersion "${VERSIONNUM}"
VIAddVersionKey "ProductName" "${PRODUCTNAME}"
VIAddVersionKey "FileDescription" "${PRODUCTNAME}"
VIAddVersionKey "LegalCopyright" "Copyright (C) 2026 ${MANUFACTURER}"
VIAddVersionKey "CompanyName" "${MANUFACTURER}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

Var PassiveMode
Var UpdateMode
Var NoShortcutMode

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_LANGDLL_REGISTRY_ROOT "HKCU"
!define MUI_LANGDLL_REGISTRY_KEY "${MANUPRODUCTKEY}"
!define MUI_LANGDLL_REGISTRY_VALUENAME "Installer Language"

!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_WELCOME
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_LICENSE "${LICENSEFILE}"
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_NOAUTOCLOSE
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "$(createDesktop)"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION CreateDesktopShortcut
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION RunApplication
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_FINISH

!define MUI_PAGE_CUSTOMFUNCTION_PRE un.SkipIfPassive
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Dutch"
!insertmacro MUI_RESERVEFILE_LANGDLL

LangString createDesktop ${LANG_ENGLISH} "Create a desktop shortcut"
LangString createDesktop ${LANG_DUTCH} "Een snelkoppeling op het bureaublad maken"
LangString appRunning ${LANG_ENGLISH} "Presenter Orbit is running. Click OK to close it and continue."
LangString appRunning ${LANG_DUTCH} "Presenter Orbit is geopend. Klik op OK om het te sluiten en door te gaan."
LangString deleteData ${LANG_ENGLISH} "Also delete the current user's application settings and data? Workspaces are kept."
LangString deleteData ${LANG_DUTCH} "Ook de instellingen en applicatiegegevens van de huidige gebruiker verwijderen? Werkruimtes blijven behouden."
LangString webview2Failed ${LANG_ENGLISH} "The Microsoft Edge WebView2 runtime could not be installed. Web backgrounds need it; the rest of the application works without."
LangString webview2Failed ${LANG_DUTCH} "De Microsoft Edge WebView2-runtime kon niet worden geinstalleerd. Webachtergronden hebben die nodig; de rest van de applicatie werkt zonder."
LangString firewallFailed ${LANG_ENGLISH} "Windows Firewall could not be set up. Allow Presenter Orbit there to use OSC and remote control."
LangString firewallFailed ${LANG_DUTCH} "Windows Firewall kon niet worden ingesteld. Sta Presenter Orbit daar toe om OSC en afstandsbediening te gebruiken."

Function .onInit
  ${GetOptions} $CMDLINE "/P" $PassiveMode
  ${IfNot} ${Errors}
    StrCpy $PassiveMode 1
  ${EndIf}
  ${GetOptions} $CMDLINE "/NS" $NoShortcutMode
  ${IfNot} ${Errors}
    StrCpy $NoShortcutMode 1
  ${EndIf}
  ${GetOptions} $CMDLINE "/UPDATE" $UpdateMode
  ${IfNot} ${Errors}
    StrCpy $UpdateMode 1
  ${EndIf}
  Call SetContext
  ; An existing installation keeps its folder, whichever version installed it.
  ReadRegStr $0 SHCTX "${MANUPRODUCTKEY}" ""
  ${If} $0 != ""
    StrCpy $INSTDIR $0
  ${EndIf}
  ${If} $PassiveMode <> 1
  ${AndIfNot} ${Silent}
    !insertmacro MUI_LANGDLL_DISPLAY
  ${EndIf}
FunctionEnd

Function SetContext
  SetShellVarContext all
  ${If} ${RunningX64}
    SetRegView 64
  ${EndIf}
FunctionEnd

Function SkipIfPassive
  ${If} $PassiveMode = 1
    Abort
  ${EndIf}
FunctionEnd

Function un.SkipIfPassive
  ${If} $PassiveMode = 1
    Abort
  ${EndIf}
FunctionEnd

; A stdio client may keep its bridge open while Orbit updates. Move that image
; aside so the next connection starts the new binary without closing the client.
!macro RetireMcpBridge
  ${If} ${FileExists} "$INSTDIR\orbit-mcp.exe"
    GetTempFileName $R1 "$INSTDIR"
    Delete "$R1"
    Rename "$INSTDIR\orbit-mcp.exe" "$R1"
    Delete /REBOOTOK "$R1"
  ${EndIf}
!macroend

; Closes a running instance. The output process runs from the same executable, so it is checked by name.
Function CloseRunningApplication
  StrCpy $1 0
  check:
    nsExec::Exec 'cmd /c tasklist /FI "IMAGENAME eq ${MAINBINARY}" /NH | find /I "${MAINBINARY}"'
    Pop $0
    ${If} $0 <> 0
      Return
    ${EndIf}
    ${If} $1 = 0
    ${AndIf} $PassiveMode <> 1
    ${AndIfNot} ${Silent}
      MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION "$(appRunning)" IDOK +2
      Abort
    ${EndIf}
    ; An updating application is already closing itself: give it a few seconds before forcing it.
    ${If} $1 >= 20
      nsExec::Exec 'taskkill /F /T /IM "${MAINBINARY}"'
      Pop $0
      Sleep 500
      Return
    ${EndIf}
    IntOp $1 $1 + 1
    Sleep 500
    Goto check
FunctionEnd

Section "WebView2"
  ${If} $UpdateMode <> 1
    ReadRegStr $4 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\${WEBVIEW2GUID}" "pv"
    ${If} $4 == ""
      ReadRegStr $4 HKCU "SOFTWARE\Microsoft\EdgeUpdate\Clients\${WEBVIEW2GUID}" "pv"
    ${EndIf}
    ${If} $4 == ""
      Delete "$TEMP\MicrosoftEdgeWebview2Setup.exe"
      DetailPrint "Downloading the Microsoft Edge WebView2 runtime"
      NSISdl::download "https://go.microsoft.com/fwlink/p/?LinkId=2124703" "$TEMP\MicrosoftEdgeWebview2Setup.exe"
      Pop $0
      ${If} $0 == "success"
        ExecWait '"$TEMP\MicrosoftEdgeWebview2Setup.exe" /silent /install' $1
        ${If} $1 <> 0
          DetailPrint "$(webview2Failed)"
        ${EndIf}
      ${Else}
        DetailPrint "$(webview2Failed)"
      ${EndIf}
    ${EndIf}
  ${EndIf}
SectionEnd

!macro RegisterDocument EXT LABEL
  ReadRegStr $0 SHCTX "Software\Classes\.${EXT}" ""
  ${If} $0 == ""
    WriteRegStr SHCTX "Software\Classes\.${EXT}" "" "PresenterOrbit.${EXT}"
  ${EndIf}
  WriteRegStr SHCTX "Software\Classes\.${EXT}\OpenWithProgids" "PresenterOrbit.${EXT}" ""
  WriteRegStr SHCTX "Software\Classes\PresenterOrbit.${EXT}" "" "Presenter Orbit - ${LABEL}"
  WriteRegStr SHCTX "Software\Classes\PresenterOrbit.${EXT}\DefaultIcon" "" '"$INSTDIR\${MAINBINARY}",0'
  WriteRegStr SHCTX "Software\Classes\PresenterOrbit.${EXT}\shell\open\command" "" '"$INSTDIR\${MAINBINARY}" "%1"'
!macroend

!macro UnregisterDocument EXT
  ReadRegStr $0 SHCTX "Software\Classes\.${EXT}" ""
  ${If} $0 == "PresenterOrbit.${EXT}"
    DeleteRegValue SHCTX "Software\Classes\.${EXT}" ""
  ${EndIf}
  DeleteRegValue SHCTX "Software\Classes\.${EXT}\OpenWithProgids" "PresenterOrbit.${EXT}"
  DeleteRegKey /ifempty SHCTX "Software\Classes\.${EXT}\OpenWithProgids"
  DeleteRegKey /ifempty SHCTX "Software\Classes\.${EXT}"
  DeleteRegKey SHCTX "Software\Classes\PresenterOrbit.${EXT}"
!macroend

; Lets OSC and remote control in on private and domain networks. Runs once, so a later choice of the user survives
; updates. A dismissed Windows prompt leaves block rules, which win over an allow rule and are removed first.
Function AllowThroughFirewall
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall show rule name="${FIREWALLRULE}"'
  Pop $0
  ${If} $0 == "0"
    Return
  ${EndIf}
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name=all dir=in program="$INSTDIR\${MAINBINARY}"'
  Pop $0
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall add rule name="${FIREWALLRULE}" dir=in action=allow program="$INSTDIR\${MAINBINARY}" profile=private,domain'
  Pop $0
  ${If} $0 != "0"
    DetailPrint "$(firewallFailed)"
  ${EndIf}
FunctionEnd

Section "Install"
  Call CloseRunningApplication
  !insertmacro RetireMcpBridge
  SetOutPath $INSTDIR
  !include "${FILES_INSTALL}"
  !insertmacro RegisterDocument orbitpackage "Shared content"
  !insertmacro RegisterDocument orbitworkspace "Workspace backup"
  !insertmacro RegisterDocument orbitbundle "Presentation bundle"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
  WriteUninstaller "$INSTDIR\uninstall.exe"

  WriteRegStr SHCTX "${MANUPRODUCTKEY}" "" $INSTDIR
  WriteRegStr SHCTX "${UNINSTKEY}" "MainBinaryName" "${MAINBINARY}"
  WriteRegStr SHCTX "${UNINSTKEY}" "DisplayName" "${PRODUCTNAME}"
  WriteRegStr SHCTX "${UNINSTKEY}" "DisplayIcon" "$\"$INSTDIR\${MAINBINARY}$\""
  WriteRegStr SHCTX "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr SHCTX "${UNINSTKEY}" "Publisher" "${MANUFACTURER}"
  WriteRegStr SHCTX "${UNINSTKEY}" "InstallLocation" "$\"$INSTDIR$\""
  WriteRegStr SHCTX "${UNINSTKEY}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""
  WriteRegDWORD SHCTX "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD SHCTX "${UNINSTKEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD SHCTX "${UNINSTKEY}" "EstimatedSize" $0

  Call AllowThroughFirewall
  Call CreateStartMenuShortcut
  ${If} $PassiveMode = 1
  ${OrIf} ${Silent}
    Call CreateDesktopShortcut
  ${EndIf}
  ${If} $PassiveMode = 1
    SetAutoClose true
  ${EndIf}
SectionEnd

; An update keeps the shortcuts the user has (they point at the same executable); a new install creates them.
Function CreateStartMenuShortcut
  ${If} $UpdateMode = 1
  ${OrIf} $NoShortcutMode = 1
    Return
  ${EndIf}
  CreateShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARY}"
FunctionEnd

Function CreateDesktopShortcut
  ${If} $UpdateMode = 1
  ${OrIf} $NoShortcutMode = 1
    Return
  ${EndIf}
  CreateShortcut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARY}"
FunctionEnd

; The installer is elevated; Explorer starts the application with the user's own rights.
Function RunApplication
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\${MAINBINARY}"'
FunctionEnd

Function .onInstSuccess
  ${If} $PassiveMode = 1
  ${OrIf} ${Silent}
    ${GetOptions} $CMDLINE "/R" $R0
    ${IfNot} ${Errors}
      Call RunApplication
    ${EndIf}
  ${EndIf}
FunctionEnd

Function un.onInit
  ${GetOptions} $CMDLINE "/P" $PassiveMode
  ${IfNot} ${Errors}
    StrCpy $PassiveMode 1
  ${EndIf}
  ${GetOptions} $CMDLINE "/UPDATE" $UpdateMode
  ${IfNot} ${Errors}
    StrCpy $UpdateMode 1
  ${EndIf}
  SetShellVarContext all
  ${If} ${RunningX64}
    SetRegView 64
  ${EndIf}
  !insertmacro MUI_UNGETLANGUAGE
FunctionEnd

Section "Uninstall"
  Call un.CloseRunningApplication
  !insertmacro RetireMcpBridge
  !include "${FILES_UNINSTALL}"
  !insertmacro UnregisterDocument orbitpackage
  !insertmacro UnregisterDocument orbitworkspace
  !insertmacro UnregisterDocument orbitbundle
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  ${If} $UpdateMode <> 1
    nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="${FIREWALLRULE}"'
    Pop $0
    Delete "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    Delete "$DESKTOP\${PRODUCTNAME}.lnk"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
  ${EndIf}
  DeleteRegKey SHCTX "${UNINSTKEY}"
  ${If} $UpdateMode <> 1
    DeleteRegKey SHCTX "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty SHCTX "Software\${MANUFACTURER}"
    DeleteRegKey HKCU "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKCU "Software\${MANUFACTURER}"
    ; The data folder holds the settings; it goes only when the user says so in an interactive uninstall.
    ${If} $PassiveMode <> 1
    ${AndIfNot} ${Silent}
      MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "$(deleteData)" IDNO keepData
      SetShellVarContext current
      Delete "$APPDATA\${DATADIR}\*.json"
      RMDir /r "$APPDATA\${DATADIR}\Bibles"
      RMDir /r "$APPDATA\${DATADIR}\logs"
      RMDir /r "$APPDATA\${DATADIR}\output-process"
      RMDir /r "$APPDATA\${DATADIR}\web-fills"
      RMDir "$APPDATA\${DATADIR}"
      RMDir /r "$APPDATA\${BUNDLEID}"
      RMDir /r "$LOCALAPPDATA\${BUNDLEID}"
      keepData:
    ${EndIf}
  ${EndIf}
  ${If} $PassiveMode = 1
  ${OrIf} $UpdateMode = 1
    SetAutoClose true
  ${EndIf}
SectionEnd

Function un.CloseRunningApplication
  nsExec::Exec 'cmd /c tasklist /FI "IMAGENAME eq ${MAINBINARY}" /NH | find /I "${MAINBINARY}"'
  Pop $0
  ${If} $0 = 0
    nsExec::Exec 'taskkill /F /T /IM "${MAINBINARY}"'
    Pop $0
    Sleep 500
  ${EndIf}
FunctionEnd

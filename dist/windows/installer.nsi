; Installer of Tor Control Panel for the current user, no administrator rights needed.
;
;   makensis -DVERSION=<x.y.z> -DAPP=<folder with torcp.exe, tor, data> -DICON=<ico> \
;            -DOUT=<setup.exe> dist/windows/installer.nsi        (see tools/package_windows.sh)
;
; The program updates itself with `/S /UPDATE /PROFILE="<name>" /D=<its folder>`: that waits
; for the program to exit, replaces the files and starts it again. A folder without
; uninstall.exe is a portable copy, which gets the files only.

Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"

!define NAME "Tor Control Panel"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\torcp"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

Name "${NAME}"
OutFile "${OUT}"
RequestExecutionLevel user
SetCompressor /SOLID lzma
InstallDir "$LOCALAPPDATA\Programs\torcp"
InstallDirRegKey HKCU "Software\torcp" "InstallDir"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${NAME} Setup"
VIAddVersionKey "LegalCopyright" "MIT License"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_FINISHPAGE_RUN "$INSTDIR\torcp.exe"
!insertmacro MUI_PAGE_LICENSE "${APP}\LICENSE.txt"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Russian"
!insertmacro MUI_LANGUAGE "German"
!insertmacro MUI_LANGUAGE "Spanish"
!insertmacro MUI_LANGUAGE "SimpChinese"

LangString Running ${LANG_ENGLISH} "Exit ${NAME} first."
LangString Running ${LANG_RUSSIAN} "Сначала закройте ${NAME}."
LangString Running ${LANG_GERMAN} "Bitte zuerst ${NAME} beenden."
LangString Running ${LANG_SPANISH} "Primero cierre ${NAME}."
LangString Running ${LANG_SIMPCHINESE} "请先退出 ${NAME}。"

Var Update
Var ProfileName
Var Portable

Function .onInit
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  ${IfNot} ${Errors}
    StrCpy $Update 1
    ${GetOptions} $0 "/PROFILE=" $ProfileName
    ${IfNot} ${FileExists} "$INSTDIR\uninstall.exe"
      StrCpy $Portable 1
    ${EndIf}
  ${EndIf}
FunctionEnd

; Makes room for the file $R0. Another profile may still run the old one: Windows does not
; delete a running program, but it renames it.
Function FreeFile
  Delete "$R0.old"
  ClearErrors
  Delete "$R0"
  ${If} ${Errors}
    Rename "$R0" "$R0.old"
  ${EndIf}
FunctionEnd

; Frees every program in the folder $R1.
Function FreeFolder
  FindFirst $R2 $R3 "$R1\*.exe"
  ${DoWhile} $R3 != ""
    StrCpy $R0 "$R1\$R3"
    Call FreeFile
    FindNext $R2 $R3
  ${Loop}
  FindClose $R2
FunctionEnd

Section
  ; The program that asked for the update is about to exit.
  ${If} $Update == 1
    ${For} $0 1 60
      ClearErrors
      Delete "$INSTDIR\torcp.exe"
      ${IfNot} ${Errors}
        ${Break}
      ${EndIf}
      Sleep 250
    ${Next}
  ${EndIf}
  StrCpy $R0 "$INSTDIR\torcp.exe"
  Call FreeFile
  StrCpy $R1 "$INSTDIR\tor"
  Call FreeFolder
  StrCpy $R1 "$INSTDIR\tor\pluggable_transports"
  Call FreeFolder

  SetOutPath "$INSTDIR"
  ClearErrors
  File /r "${APP}\*"
  ${If} ${Errors}
    SetErrorLevel 2
  ${EndIf}

  ${If} $Portable != 1
    WriteUninstaller "$INSTDIR\uninstall.exe"
    CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\torcp.exe"
    WriteRegStr HKCU "Software\torcp" "InstallDir" "$INSTDIR"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${NAME}"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "auf-gg"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "https://github.com/auf-gg/torcp"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\torcp.exe"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
    ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
    IntFmt $0 "0x%08X" $0
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" "$0"
  ${EndIf}

  ${If} $Update == 1
    Exec '"$INSTDIR\torcp.exe" "--profile=$ProfileName"'
  ${EndIf}
SectionEnd

Section "Uninstall"
  ${Do}
    ClearErrors
    Delete "$INSTDIR\torcp.exe"
    ${IfNot} ${Errors}
      ${Break}
    ${EndIf}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(Running)" /SD IDCANCEL IDRETRY again
    Abort
    again:
  ${Loop}

  ; Profiles stay: in $APPDATA\TorControlPanel, or in Data if this was a portable copy once.
  Delete "$INSTDIR\torcp.exe.old"
  Delete "$INSTDIR\LICENSE.txt"
  RMDir /r "$INSTDIR\tor"
  RMDir /r "$INSTDIR\docs"
  Delete "$INSTDIR\data\geoip"
  Delete "$INSTDIR\data\geoip6"
  Delete "$INSTDIR\data\torrc-defaults"
  RMDir "$INSTDIR\data"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NAME}.lnk"

  ; "Start with the system" of every profile.
  StrCpy $0 0
  ${Do}
    EnumRegValue $1 HKCU "${RUN_KEY}" $0
    ${If} $1 == ""
      ${Break}
    ${EndIf}
    StrCpy $2 $1 19
    ${If} $2 == "${NAME} ("
      DeleteRegValue HKCU "${RUN_KEY}" $1
    ${Else}
      IntOp $0 $0 + 1
    ${EndIf}
  ${Loop}
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "Software\torcp"
SectionEnd
